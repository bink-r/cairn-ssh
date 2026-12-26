//! The encrypted connection, up to and including the host key decision.

use std::io;
use std::net::Shutdown;
use std::pin::Pin;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use russh::Disconnect;
use russh::client::{self, Handle};
use russh::keys::{Algorithm, PublicKeyOrCertificate};
use tokio::net::{TcpStream, lookup_host};
use tokio::sync::oneshot;
use tokio::task::JoinSet;
use tokio::time::{sleep, timeout};

use super::{ConnectError, HostKey};

/// For finding the host and reaching the port.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
/// How long one address gets before the next one is tried as well.
const NEXT_ADDRESS_DELAY: Duration = Duration::from_millis(250);
/// From the open port to the host key.
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(15);
/// Detects a dead connection after about a minute of silence.
const KEEPALIVE_INTERVAL: Duration = Duration::from_secs(15);
const KEEPALIVE_MAX: usize = 3;
/// For telling the server goodbye.
const DISCONNECT_TIMEOUT: Duration = Duration::from_secs(1);

/// The answer to "is this the right server?": yes, or why not.
pub(crate) type Verdict = Pin<Box<dyn Future<Output = Result<(), ConnectError>> + Send>>;

/// An encrypted connection to a server whose host key was accepted.
pub(crate) struct Connection {
    pub(super) handle: Handle<Client>,
    _socket: SocketGuard,
}

impl Connection {
    /// Connects and asks `verify` about the host key. Nothing about the user
    /// is sent before `verify` has agreed. There is deliberately no way to
    /// connect without it. The server is asked for a key of one of the
    /// `known_types` first.
    pub(crate) async fn open(
        host: &str,
        port: u16,
        known_types: &[Algorithm],
        verify: impl FnOnce(HostKey) -> Verdict + Send + 'static,
    ) -> Result<Self, ConnectError> {
        let (stream, socket) =
            SocketGuard::new(dial(host, port).await?).map_err(russh::Error::from)?;

        let (key_received, received) = oneshot::channel();
        let refusal = Refusal::default();
        let client = Client {
            verify: Some(Box::new(verify)),
            key_received: Some(key_received),
            refusal: Arc::clone(&refusal),
        };
        let handshake = client::connect_stream(Arc::new(config(known_types)), stream, client);
        tokio::pin!(handshake);

        let result = tokio::select! {
            result = &mut handshake => result,
            waited = timeout(HANDSHAKE_TIMEOUT, received) => match waited {
                // The user may take their time from here on.
                Ok(_) => handshake.await,
                Err(_) => return Err(ConnectError::TimedOut),
            },
        };
        match result {
            Ok(handle) => Ok(Self {
                handle,
                _socket: socket,
            }),
            Err(russh::Error::UnknownKey) => Err(refusal
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .take()
                .unwrap_or(ConnectError::HostKeyRejected)),
            Err(error) => Err(error.into()),
        }
    }

    /// Says goodbye to the server, if it still listens, and disconnects.
    pub(crate) async fn close(self) {
        let goodbye = async {
            self.handle
                .disconnect(Disconnect::ByApplication, "", "en")
                .await
                .ok()?;
            self.handle.await.ok()
        };
        // Dropping the socket guard ends the connection in any case.
        let _ = timeout(DISCONNECT_TIMEOUT, goodbye).await;
    }

    /// Why the connection ended. Call this only after the server closed it.
    pub(crate) async fn into_error(self) -> ConnectError {
        match timeout(DISCONNECT_TIMEOUT, self.handle).await {
            Ok(Err(error)) => error.into(),
            Ok(Ok(())) | Err(_) => ConnectError::ClosedByServer,
        }
    }
}

fn config(known_types: &[Algorithm]) -> client::Config {
    let mut config = client::Config::default();
    let types = config.preferred.key.to_mut();
    // The default list ends with ssh-rsa, which signs with SHA-1.
    types.retain(|algorithm| !matches!(algorithm, Algorithm::Rsa { hash: None }));
    // The sort is stable, so both halves stay in the order of preference.
    types.sort_by_key(|algorithm| !known_types.iter().any(|known| same_type(known, algorithm)));
    config.keepalive_interval = Some(KEEPALIVE_INTERVAL);
    config.keepalive_max = KEEPALIVE_MAX;
    config
}

/// Whether both are keys of the same type. RSA keys do not say which hash they
/// sign with.
fn same_type(known: &Algorithm, offered: &Algorithm) -> bool {
    match (known, offered) {
        (Algorithm::Rsa { .. }, Algorithm::Rsa { .. }) => true,
        _ => known == offered,
    }
}

/// Connects to the first address of `host` that answers.
async fn dial(host: &str, port: u16) -> Result<TcpStream, ConnectError> {
    timeout(CONNECT_TIMEOUT, race_addresses(host, port))
        .await
        .unwrap_or(Err(ConnectError::TimedOut))
}

/// Tries the addresses one after the other without waiting for slow ones, so
/// that an unreachable IPv6 address does not hold up a working IPv4 one.
async fn race_addresses(host: &str, port: u16) -> Result<TcpStream, ConnectError> {
    let mut addresses =
        lookup_host((host, port))
            .await
            .map_err(|source| ConnectError::UnknownHost {
                host: host.to_owned(),
                source,
            })?;

    let mut attempts = JoinSet::new();
    let mut failure = io::Error::from(io::ErrorKind::NotFound);
    let mut untried = true;
    loop {
        if untried {
            match addresses.next() {
                Some(address) => {
                    attempts.spawn(TcpStream::connect(address));
                }
                None => untried = false,
            }
        }
        tokio::select! {
            finished = attempts.join_next() => match finished {
                Some(Ok(Ok(stream))) => return Ok(stream),
                Some(Ok(Err(error))) => failure = error,
                Some(Err(_)) => {}
                None if untried => {}
                None => return Err(ConnectError::Unreachable {
                    host: host.to_owned(),
                    port,
                    source: failure,
                }),
            },
            () = sleep(NEXT_ADDRESS_DELAY), if untried => {}
        }
    }
}

/// Closes the connection when dropped. russh runs it in a task of its own,
/// which would otherwise outlive a canceled login.
struct SocketGuard(std::net::TcpStream);

impl SocketGuard {
    fn new(stream: TcpStream) -> io::Result<(TcpStream, Self)> {
        // Send each key press at once instead of collecting them.
        stream.set_nodelay(true)?;
        let stream = stream.into_std()?;
        let guard = Self(stream.try_clone()?);
        Ok((TcpStream::from_std(stream)?, guard))
    }
}

impl Drop for SocketGuard {
    fn drop(&mut self) {
        // Fails only if the connection is closed already.
        let _ = self.0.shutdown(Shutdown::Both);
    }
}

/// Why the host key was refused. russh only passes on that it was.
type Refusal = Arc<Mutex<Option<ConnectError>>>;

/// Receives the events of a connection. Later key exchanges keep russh's
/// default rule: the host key must stay the same.
pub(super) struct Client {
    verify: Option<Box<dyn FnOnce(HostKey) -> Verdict + Send>>,
    key_received: Option<oneshot::Sender<()>>,
    refusal: Refusal,
}

impl client::Handler for Client {
    type Error = russh::Error;

    async fn check_server_key(
        &mut self,
        presented: &PublicKeyOrCertificate,
    ) -> Result<bool, Self::Error> {
        // Certificates are not requested, and nothing here could check one.
        let PublicKeyOrCertificate::PublicKey { key, .. } = presented else {
            return Ok(false);
        };
        let Some(verify) = self.verify.take() else {
            return Ok(false);
        };
        if let Some(key_received) = self.key_received.take() {
            // The receiver is gone only if the login was canceled.
            let _ = key_received.send(());
        }
        match verify(HostKey::from(key)).await {
            Ok(()) => Ok(true),
            Err(reason) => {
                *self.refusal.lock().unwrap_or_else(PoisonError::into_inner) = Some(reason);
                Ok(false)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use russh::keys::EcdsaCurve;
    use tokio::net::TcpListener;

    const LOCAL: &str = "127.0.0.1";

    fn never(_: HostKey) -> Verdict {
        Box::pin(async { panic!("no host key was sent") })
    }

    #[test]
    fn does_not_offer_sha1() {
        let config = config(&[]);
        let names: Vec<String> = config
            .preferred
            .key
            .iter()
            .map(ToString::to_string)
            .chain(
                config
                    .preferred
                    .kex
                    .iter()
                    .map(|name| name.as_ref().to_owned()),
            )
            .chain(
                config
                    .preferred
                    .mac
                    .iter()
                    .map(|name| name.as_ref().to_owned()),
            )
            .collect();
        assert!(names.contains(&"rsa-sha2-512".to_owned()), "{names:?}");
        for name in &names {
            assert!(!name.contains("sha1") && name != "ssh-rsa", "{names:?}");
        }
    }

    #[test]
    fn asks_for_the_known_key_types_first() {
        let order = |known: &[Algorithm]| -> Vec<String> {
            let config = config(known);
            config
                .preferred
                .key
                .iter()
                .map(ToString::to_string)
                .collect()
        };
        let usual = order(&[]);
        assert_eq!(usual[0], "ssh-ed25519");

        // A saved RSA key does not say with which hash the server signs.
        let rsa = order(&[Algorithm::Rsa { hash: None }]);
        assert_eq!(rsa[..3], ["rsa-sha2-512", "rsa-sha2-256", "ssh-ed25519"]);
        assert_eq!(rsa.len(), usual.len());

        let ecdsa = order(&[Algorithm::Ecdsa {
            curve: EcdsaCurve::NistP384,
        }]);
        assert_eq!(ecdsa[..2], ["ecdsa-sha2-nistp384", "ssh-ed25519"]);
    }

    #[tokio::test]
    async fn a_closed_port_is_unreachable() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        drop(listener);
        let result = Connection::open(LOCAL, port, &[], never).await;
        assert!(matches!(result, Err(ConnectError::Unreachable { .. })));
    }

    #[tokio::test]
    async fn an_unknown_host_is_reported() {
        let result = Connection::open("host.invalid", 22, &[], never).await;
        assert!(matches!(result, Err(ConnectError::UnknownHost { .. })));
    }

    #[tokio::test]
    async fn a_server_that_hangs_up_is_reported() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move { drop(listener.accept().await) });
        let result = Connection::open(LOCAL, port, &[], never).await;
        assert!(matches!(result, Err(ConnectError::ClosedByServer)));
    }

    #[tokio::test]
    async fn a_silent_server_times_out() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            let _stream = listener.accept().await.unwrap();
            // The connection exists, so only the handshake is left to wait
            // for. A paused clock skips the wait.
            tokio::time::pause();
            std::future::pending::<()>().await;
        });
        let result = Connection::open(LOCAL, port, &[], never).await;
        assert!(matches!(result, Err(ConnectError::TimedOut)));
    }
}
