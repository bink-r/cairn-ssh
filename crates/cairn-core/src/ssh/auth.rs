//! Logging in.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use russh::client::{AuthResult, KeyboardInteractiveAuthResponse};
use russh::keys::{HashAlg, PrivateKey, PrivateKeyWithHashAlg};
use russh::{MethodKind, MethodSet};
use secrecy::{ExposeSecret as _, SecretString};
use tokio::task::spawn_blocking;
use tokio::time::sleep;

use super::{ConnectError, Connection, key_file};

/// More questions than any sensible server asks.
const MAX_INTERACTIVE_ROUNDS: usize = 10;
/// How often to look whether the connection still exists.
const CLOSED_CHECK: Duration = Duration::from_millis(500);

/// A proof of identity that is ready for use.
pub(crate) enum Login {
    /// Log in with a password.
    Password(SecretString),
    /// Log in with a decrypted private key.
    Key(Arc<PrivateKey>),
}

/// The ways of logging in that a server allows.
pub(crate) struct Offered(MethodSet);

impl Offered {
    /// Fails unless the server lets users log in with a password. Checked before
    /// anyone is asked for one.
    pub(crate) fn password(&self) -> Result<(), ConnectError> {
        let accepted = [MethodKind::Password, MethodKind::KeyboardInteractive];
        self.require(&accepted, "password")
    }

    /// Fails unless the server lets users log in with a key.
    pub(crate) fn key(&self) -> Result<(), ConnectError> {
        self.require(&[MethodKind::PublicKey], "key")
    }

    fn require(&self, accepted: &[MethodKind], wanted: &'static str) -> Result<(), ConnectError> {
        if accepted.iter().any(|method| self.0.contains(method)) {
            return Ok(());
        }
        Err(ConnectError::MethodNotOffered {
            wanted,
            offered: self
                .0
                .iter()
                .map(|method| <&'static str>::from(method).to_owned())
                .collect(),
        })
    }
}

/// Reads and decrypts a key file on a thread where that may take long.
pub(crate) async fn load_key(
    path: PathBuf,
    passphrase: Option<SecretString>,
) -> Result<Arc<PrivateKey>, ConnectError> {
    spawn_blocking(move || key_file::load(&path, passphrase.as_ref()))
        .await
        .map_err(|error| ConnectError::Protocol(Box::new(error)))?
        .map(Arc::new)
}

impl Connection {
    /// Asks how `user` can log in. A password is never sent to a server that
    /// would not accept one. `None` means that the server asks for no proof.
    pub(crate) async fn offered(&mut self, user: &str) -> Result<Option<Offered>, ConnectError> {
        match self.handle.authenticate_none(user).await? {
            AuthResult::Success => Ok(None),
            AuthResult::Failure {
                remaining_methods, ..
            } => Ok(Some(Offered(remaining_methods))),
        }
    }

    /// Logs in. After a rejected password or key, another one can be tried.
    pub(crate) async fn log_in(
        &mut self,
        user: &str,
        offered: &Offered,
        login: &Login,
    ) -> Result<(), ConnectError> {
        match login {
            Login::Password(password) => {
                offered.password()?;
                if offered.0.contains(&MethodKind::Password) {
                    let result = self
                        .handle
                        .authenticate_password(user, password.expose_secret())
                        .await?;
                    finish(result, ConnectError::PasswordRejected)
                } else {
                    self.answer_password_prompt(user, password).await
                }
            }
            Login::Key(key) => {
                offered.key()?;
                let hash = if key.algorithm().is_rsa() {
                    Some(self.rsa_hash().await?)
                } else {
                    None
                };
                let key = PrivateKeyWithHashAlg::new(Arc::clone(key), hash);
                let result = self.handle.authenticate_publickey(user, key).await?;
                finish(result, ConnectError::KeyRejected)
            }
        }
    }

    /// Waits until the server has closed the connection. Servers do not wait
    /// for a login for ever.
    pub(crate) async fn closed(&self) {
        while !self.handle.is_closed() {
            sleep(CLOSED_CHECK).await;
        }
    }

    /// The hash for RSA signatures. SHA-1 is never used.
    async fn rsa_hash(&self) -> Result<HashAlg, ConnectError> {
        match self.handle.best_supported_rsa_hash().await? {
            Some(Some(hash)) => Ok(hash),
            // The server does not say. Every server from the last ten years
            // accepts this one.
            None => Ok(HashAlg::Sha512),
            Some(None) => Err(ConnectError::NoCommonAlgorithm {
                kind: "RSA signature",
                offered: vec!["ssh-rsa".to_owned()],
            }),
        }
    }

    /// Some servers ask for the password as a question. Only a single hidden
    /// question is answered, and only once: the password must not end up as
    /// the answer to something else.
    async fn answer_password_prompt(
        &mut self,
        user: &str,
        password: &SecretString,
    ) -> Result<(), ConnectError> {
        use KeyboardInteractiveAuthResponse as Response;

        let mut answered = false;
        let mut response = self
            .handle
            .authenticate_keyboard_interactive_start(user, None)
            .await?;
        for _ in 0..MAX_INTERACTIVE_ROUNDS {
            let answers = match response {
                Response::Success => return Ok(()),
                Response::Failure {
                    partial_success: true,
                    ..
                } => return Err(ConnectError::AdditionalStepRequired),
                Response::Failure { .. } => return Err(ConnectError::PasswordRejected),
                Response::InfoRequest { prompts, .. } => match prompts.as_slice() {
                    // Only a message, which still needs a reply.
                    [] => Vec::new(),
                    [prompt] if !prompt.echo && !answered => {
                        answered = true;
                        vec![password.expose_secret().to_owned()]
                    }
                    _ => return Err(ConnectError::AdditionalStepRequired),
                },
            };
            response = self
                .handle
                .authenticate_keyboard_interactive_respond(answers)
                .await?;
        }
        Err(ConnectError::AdditionalStepRequired)
    }
}

fn finish(result: AuthResult, rejected: ConnectError) -> Result<(), ConnectError> {
    match result {
        AuthResult::Success => Ok(()),
        AuthResult::Failure {
            partial_success: true,
            ..
        } => Err(ConnectError::AdditionalStepRequired),
        AuthResult::Failure { .. } => Err(rejected),
    }
}
