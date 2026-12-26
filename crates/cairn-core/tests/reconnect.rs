//! Connecting again after the connection was lost. They need Docker and run with
//! `scripts/check.ps1 -Integration`.

// Helpers outside of `#[test]` functions may panic as well.
#![allow(clippy::expect_used)]

mod support;

use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use cairn_core::hosts::{HostDetails, HostLogin, HostProfile, HostStore};
use cairn_core::known_hosts::KnownHosts;
use cairn_core::secrets::{MemoryStore, SecretId, SecretStore};
use cairn_core::session::{AskReason, CloseReason, Session, SessionManager, SessionState, Trust};
use cairn_core::sftp::{FilesState, RemotePath};
use cairn_core::ssh::{ConnectError, ConnectRequest};
use cairn_core::terminal::MouseReporting;
use support::session::*;
use support::{SshServer, SshServerOptions, TestResult, USER};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::JoinHandle;
use tokio::time::{Instant, sleep};

/// A line to a server that can be cut, and lead to another server.
struct Line {
    port: u16,
    ends: Arc<Mutex<Ends>>,
}

#[derive(Default)]
struct Ends {
    /// Nothing means that every connection is closed at once.
    server: Option<u16>,
    connections: Vec<JoinHandle<()>>,
    /// How many connections were asked for.
    count: usize,
}

impl Line {
    async fn to(server: &SshServer) -> TestResult<Self> {
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let port = listener.local_addr()?.port();
        let ends = Arc::new(Mutex::new(Ends {
            server: Some(server.port),
            ..Ends::default()
        }));
        let shared = Arc::clone(&ends);
        tokio::spawn(async move {
            while let Ok((mut near, _)) = listener.accept().await {
                let mut ends = shared.lock().unwrap_or_else(PoisonError::into_inner);
                ends.count += 1;
                let Some(server) = ends.server else {
                    continue;
                };
                ends.connections.push(tokio::spawn(async move {
                    if let Ok(mut far) = TcpStream::connect(("127.0.0.1", server)).await {
                        let _ = tokio::io::copy_bidirectional(&mut near, &mut far).await;
                    }
                }));
            }
        });
        Ok(Self { port, ends })
    }

    fn ends(&self) -> std::sync::MutexGuard<'_, Ends> {
        self.ends.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn cut(&self) {
        let mut ends = self.ends();
        ends.server = None;
        for connection in ends.connections.drain(..) {
            connection.abort();
        }
    }

    fn lead_to(&self, server: &SshServer) {
        self.ends().server = Some(server.port);
    }

    fn count(&self) -> usize {
        self.ends().count
    }
}

/// A saved host at the end of `line`, whose password is in `secrets`.
struct Saved {
    manager: SessionManager,
    request: ConnectRequest,
    id: SecretId,
    secrets: Arc<MemoryStore>,
}

fn saved(dir: &Path, line: &Line, server: &SshServer) -> TestResult<Saved> {
    let hosts = HostStore::new(dir.join("hosts.toml"));
    let details = HostDetails::new("test", "127.0.0.1", line.port, USER, HostLogin::Password)?;
    let profile: HostProfile = hosts.add(details)?;
    let id = SecretId::of(&profile);
    let secrets = Arc::new(MemoryStore::default());
    secrets.write(&id, &server.password.as_str().into())?;
    let known_hosts = KnownHosts::new(dir.join("known_hosts"), None);
    Ok(Saved {
        manager: manager_with_secrets(known_hosts, secrets.clone())?,
        request: ConnectRequest::to_host(&profile),
        id,
        secrets,
    })
}

async fn wait_shell(session: &Session) {
    wait_for(session, "a shell", |session| {
        assert!(
            !matches!(session.state(), SessionState::Closed(_)),
            "{:?}",
            session.state()
        );
        matches!(session.state(), SessionState::Connected) && at_prompt(session)
    })
    .await;
}

/// Waits until Cairn waits for the next attempt. Returns how long that will take.
async fn wait_waiting(session: &Session) -> Duration {
    wait_for(session, "the wait", |session| {
        matches!(session.state(), SessionState::Waiting(_))
    })
    .await;
    match session.state() {
        SessionState::Waiting(waiting) => waiting
            .until
            .saturating_duration_since(std::time::Instant::now()),
        state => panic!("{state:?}"),
    }
}

async fn trust(session: &Session) {
    let question = wait_question(session).await;
    session.accept_host_key(&question, Trust::Save);
}

/// The shell comes back by itself, with the text, and without what was typed.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs Docker"]
async fn a_lost_connection_comes_back() -> TestResult {
    let server = SshServer::start(SshServerOptions::default()).await?;
    let line = Line::to(&server).await?;
    let dir = tempfile::tempdir()?;
    let mut saved = saved(dir.path(), &line, &server)?;
    let id = open_request(&mut saved.manager, saved.request.clone())?;
    let session = get(&saved.manager, &id);
    trust(session).await;
    wait_shell(session).await;
    assert_eq!(session.shells(), 1);

    let files = session.files();
    let tmp = RemotePath::new("/tmp").expect("a path");
    files.open();
    files.go(tmp.clone());
    wait_for(session, "/tmp", |session| {
        let view = session.files().view();
        view.folder.is_some_and(|folder| folder.path == tmp)
    })
    .await;
    type_text(session, "echo first-$((1+1)); printf '\\e[?1003h'\r");
    wait_for(session, "the mouse", |session| {
        session.terminal().input_modes().mouse == MouseReporting::Motion
    })
    .await;

    let count = line.count();
    line.cut();
    let wait = wait_waiting(session).await;
    assert!(wait <= Duration::from_secs(1), "{wait:?}");
    // The first attempt fails as well.
    wait_for(session, "an attempt", |_| line.count() == count + 1).await;
    let wait = wait_waiting(session).await;
    assert!(wait > Duration::from_millis(1200), "{wait:?}");
    type_text(session, "touch ~/typed\r");
    files.make_folder(&RemotePath::new("/home/cairn").expect("a path"), "asked");
    files.upload(vec![dir.path().join("hosts.toml")], &tmp);

    line.lead_to(&server);
    session.connect_now();
    wait_shell(session).await;
    let text = screen(session);
    let (before, after) = text.split_once("Connected again").ok_or(text.clone())?;
    assert!(before.contains("first-2"), "{text}");
    assert!(!after.contains("typed"), "{text}");
    assert_eq!(session.terminal().input_modes().mouse, MouseReporting::Off);
    wait_for(session, "the files", |session| {
        matches!(session.files().view().state, FilesState::Open)
    })
    .await;
    let view = files.view();
    assert_eq!(view.folder.map(|folder| folder.path.clone()), Some(tmp));
    assert_eq!(files.active_transfers(), 0);
    type_text(session, "ls ~ /tmp | grep -c -e typed -e asked -e hosts\r");
    wait_for(session, "nothing", |session| {
        screen(session).lines().any(|line| line == "0")
    })
    .await;

    // The connection did not last, so that the next wait is longer.
    line.cut();
    let wait = wait_waiting(session).await;
    assert!(wait > Duration::from_secs(3), "{wait:?}");
    line.lead_to(&server);
    session.connect_now();
    wait_shell(session).await;

    // The shell ends as it should, and the user wants another one.
    let count = line.count();
    type_text(session, "exit 3\r");
    let reason = wait_closed(session, DEADLINE).await;
    assert!(matches!(
        reason,
        CloseReason::Exited {
            status: Some(3),
            ..
        }
    ));
    sleep(Duration::from_secs(2)).await;
    assert_eq!(line.count(), count);
    session.connect_again(saved.request.clone());
    // Only once.
    session.connect_again(saved.request.clone());
    wait_shell(session).await;
    assert_eq!(line.count(), count + 1);

    assert_eq!(session.shells(), 4);

    // The user disconnects while there is a shell.
    session.disconnect();
    let reason = wait_closed(session, DEADLINE).await;
    assert!(matches!(reason, CloseReason::ByUser), "{reason:?}");
    Ok(())
}

/// Another key on the way back is a question, and never a connection.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs Docker"]
async fn another_host_key_stops_it() -> TestResult {
    let (server, other) = tokio::try_join!(
        SshServer::start(SshServerOptions::default()),
        SshServer::start(SshServerOptions::default()),
    )?;
    let line = Line::to(&server).await?;
    let dir = tempfile::tempdir()?;
    let mut saved = saved(dir.path(), &line, &server)?;
    let id = open_request(&mut saved.manager, saved.request.clone())?;
    let session = get(&saved.manager, &id);
    trust(session).await;
    wait_shell(session).await;

    line.cut();
    wait_waiting(session).await;
    line.lead_to(&other);
    session.connect_now();
    let question = wait_question(session).await;
    assert_eq!(question.key().fingerprint(), other.fingerprint);
    assert!(!question.allows(Trust::Once));
    let count = line.count();
    session.reject_host_key();
    let reason = wait_closed(session, DEADLINE).await;
    let CloseReason::NotRestored(error) = reason else {
        panic!("{reason:?}");
    };
    assert!(matches!(*error, ConnectError::HostKeyRejected), "{error:?}");
    sleep(Duration::from_secs(3)).await;
    assert_eq!(line.count(), count);
    assert_no_login(&other).await?;
    assert!(screen(session).contains('$'));
    Ok(())
}

/// A password that is wrong by now is asked for, and is not tried again.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs Docker"]
async fn a_wrong_password_and_stopping() -> TestResult {
    let server = SshServer::start(SshServerOptions::default()).await?;
    let line = Line::to(&server).await?;
    let dir = tempfile::tempdir()?;
    let mut saved = saved(dir.path(), &line, &server)?;
    let id = open_request(&mut saved.manager, saved.request.clone())?;
    let session = get(&saved.manager, &id);
    trust(session).await;
    wait_shell(session).await;

    // Stopped while waiting, and in the middle of an attempt.
    line.cut();
    wait_waiting(session).await;
    let count = line.count();
    session.disconnect();
    let reason = wait_closed(session, DEADLINE).await;
    assert!(matches!(reason, CloseReason::Lost(_)), "{reason:?}");
    sleep(Duration::from_secs(2)).await;
    assert_eq!(line.count(), count);

    // Another password on the server. The one in the store is tried once.
    line.lead_to(&server);
    session.connect_again(saved.request.clone());
    wait_shell(session).await;
    saved.secrets.write(&saved.id, &"not-the-password".into())?;
    line.cut();
    wait_waiting(session).await;
    line.lead_to(&server);
    session.connect_now();
    wait_for(session, "the question", |session| {
        matches!(session.state(), SessionState::AskSecret(_))
    })
    .await;
    let SessionState::AskSecret(question) = session.state() else {
        panic!("{:?}", session.state());
    };
    assert_eq!(question.reason(), &AskReason::Rejected);
    let count = line.count();
    session.refuse_secret(&question);
    let reason = wait_closed(session, DEADLINE).await;
    assert!(matches!(reason, CloseReason::Lost(_)), "{reason:?}");
    sleep(Duration::from_secs(3)).await;
    assert_eq!(line.count(), count);
    let log = server.log().await?;
    assert_eq!(log.matches("Failed password").count(), 1, "{log}");
    Ok(())
}

/// Without a saved host nothing is kept to log in with, so the user has to ask.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs Docker"]
async fn an_unsaved_host_waits_for_the_user() -> TestResult {
    let server = SshServer::start(SshServerOptions::default()).await?;
    let line = Line::to(&server).await?;
    let mut manager = manager()?;
    let request = ConnectRequest::new("127.0.0.1", line.port, USER, password(&server))?;
    let id = open_request(&mut manager, request.clone())?;
    let session = get(&manager, &id);
    log_in(session, &server).await;

    line.cut();
    let started = Instant::now();
    let reason = wait_closed(session, DEADLINE).await;
    assert!(matches!(reason, CloseReason::Lost(_)), "{reason:?}");
    assert!(started.elapsed() < Duration::from_secs(5));

    // It fails, and the text is still there.
    session.connect_again(request.clone());
    let reason = wait_closed(session, DEADLINE).await;
    assert!(matches!(reason, CloseReason::NotRestored(_)), "{reason:?}");
    assert!(screen(session).contains('$'));

    line.lead_to(&server);
    session.connect_again(request);
    log_in(session, &server).await;
    assert!(screen(session).contains("Connected again"));
    Ok(())
}
