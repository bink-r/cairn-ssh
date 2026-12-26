//! Integration tests for saved hosts and their secrets against a real OpenSSH
//! server. They need Docker and run with `scripts/check.ps1 -Integration`.
//!
//! Secrets are kept in stores of this file, never in the keychain. Hosts files
//! are temporary. No message of an assertion holds a secret.

mod support;

use std::fs;
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use cairn_core::hosts::{HostDetails, HostLogin, HostProfile, HostStore};
use cairn_core::known_hosts::KnownHosts;
use cairn_core::secrets::{
    MemoryStore, SecretError, SecretId, SecretKind, SecretStatus, SecretStore,
};
use cairn_core::session::{
    AskReason, CloseReason, SecretQuestion, Session, SessionManager, SessionState, Trust,
};
use cairn_core::ssh::{ConnectError, ConnectRequest, Credentials, SecretString};
use secrecy::ExposeSecret as _;
use support::keys;
use support::session::*;
use support::{Auth, SshServer, SshServerOptions, TestResult, USER};
use tokio::time::sleep;

/// A password that no server accepts.
const WRONG: &str = "not-the-password";

/// A store in memory that counts what is asked of it, and can be made to fail
/// or to be slow.
#[derive(Default)]
struct TestStore {
    secrets: MemoryStore,
    reads: AtomicUsize,
    writes: AtomicUsize,
    read_failure: Option<SecretError>,
    write_failure: Option<SecretError>,
    read_delay: Duration,
}

impl TestStore {
    fn reads(&self) -> usize {
        self.reads.load(Ordering::SeqCst)
    }

    fn writes(&self) -> usize {
        self.writes.load(Ordering::SeqCst)
    }

    /// Puts a secret in the store without counting it.
    fn put(&self, id: &SecretId, secret: &str) -> TestResult {
        self.secrets.write(id, &secret.into())?;
        Ok(())
    }

    /// Whether exactly this secret is saved. Does not count as a read.
    fn holds(&self, id: &SecretId, secret: &str) -> TestResult<bool> {
        let saved = self.secrets.read(id)?;
        Ok(saved.is_some_and(|saved| saved.expose_secret() == secret))
    }

    /// Whether nothing is saved. Does not count as a read.
    fn lacks(&self, id: &SecretId) -> TestResult<bool> {
        Ok(self.secrets.read(id)?.is_none())
    }
}

impl SecretStore for TestStore {
    fn read(&self, id: &SecretId) -> Result<Option<SecretString>, SecretError> {
        self.reads.fetch_add(1, Ordering::SeqCst);
        thread::sleep(self.read_delay);
        match &self.read_failure {
            Some(failure) => Err(failure.clone()),
            None => self.secrets.read(id),
        }
    }

    fn write(&self, id: &SecretId, secret: &SecretString) -> Result<(), SecretError> {
        self.writes.fetch_add(1, Ordering::SeqCst);
        match &self.write_failure {
            Some(failure) => Err(failure.clone()),
            None => self.secrets.write(id, secret),
        }
    }

    fn delete(&self, id: &SecretId) -> Result<(), SecretError> {
        self.secrets.delete(id)
    }
}

/// A manager that knows no server and keeps secrets in `store`. Host keys are
/// accepted once, so its file is never made.
fn manager_for(store: &Arc<TestStore>) -> TestResult<SessionManager> {
    let nowhere = std::env::temp_dir().join("cairn-test-known-hosts-that-never-exist");
    manager_with_secrets(KnownHosts::new(nowhere, None), store.clone())
}

fn details(server: &SshServer, login: HostLogin) -> TestResult<HostDetails> {
    Ok(HostDetails::new(
        "test",
        &server.host,
        server.port,
        USER,
        login,
    )?)
}

/// A saved host for `server`, from a hosts file that is thrown away.
fn saved_host(server: &SshServer, login: HostLogin) -> TestResult<HostProfile> {
    let dir = tempfile::tempdir()?;
    let hosts = HostStore::new(dir.path().join("hosts.toml"));
    Ok(hosts.add(details(server, login)?)?)
}

fn key_login_with(path: &Path) -> HostLogin {
    HostLogin::Key {
        path: path.to_owned(),
    }
}

/// Opens a session for a saved host.
fn connect<'a>(manager: &'a mut SessionManager, profile: &HostProfile) -> TestResult<&'a Session> {
    let id = open_request(manager, ConnectRequest::to_host(profile))?;
    Ok(get(manager, &id))
}

/// Waits for the question for a secret. The end of the session or of the login
/// fails the wait at once.
async fn wait_secret(session: &Session) -> Arc<SecretQuestion> {
    wait_for(session, "question for a secret", |session| {
        matches!(
            session.state(),
            SessionState::AskSecret(_) | SessionState::Connected | SessionState::Closed(_)
        )
    })
    .await;
    match session.state() {
        SessionState::AskSecret(question) => question,
        state => panic!("expected a question for a secret, got {state:?}"),
    }
}

/// Waits for the shell. A question fails the wait at once. A question stays
/// until it is answered, so polling cannot miss one.
async fn wait_connected(session: &Session) {
    wait_for(session, "connection", |session| {
        let state = session.state();
        assert!(
            !matches!(
                state,
                SessionState::ConfirmHostKey(_)
                    | SessionState::AskSecret(_)
                    | SessionState::Closed(_)
            ),
            "expected a connection, got {state:?}"
        );
        matches!(state, SessionState::Connected)
    })
    .await;
}

fn answer(session: &Session, question: &Arc<SecretQuestion>, secret: &str, save: bool) {
    session.answer_secret(question, secret.into(), save);
}

#[track_caller]
fn assert_question(
    question: &SecretQuestion,
    kind: SecretKind,
    reason: AskReason,
    was_saved: bool,
) {
    assert_eq!(question.kind(), kind, "{question:?}");
    assert_eq!(*question.reason(), reason, "{question:?}");
    assert_eq!(question.was_saved(), was_saved, "{question:?}");
}

/// How often the server was given a password, right or wrong.
fn password_attempts(log: &str) -> usize {
    log.lines()
        .filter(|line| {
            [
                "Accepted password",
                "Failed password",
                "Accepted keyboard-interactive",
                "Failed keyboard-interactive",
            ]
            .iter()
            .any(|attempt| line.contains(attempt))
        })
        .count()
}

/// Waits for the server to log an accepted login and returns the log.
async fn accepted_log(server: &SshServer, method: &str) -> TestResult<String> {
    let line = format!("Accepted {method}");
    wait_log(server, &line, |log| log.contains(&line)).await
}

/// Cases 1, 2, 3, and 8: nothing is saved yet. `method` is how the server takes
/// the password.
async fn asked_until_saved(auth: Auth, method: &str) -> TestResult {
    let server = SshServer::start(SshServerOptions {
        auth,
        ..SshServerOptions::default()
    })
    .await?;
    let profile = saved_host(&server, HostLogin::Password)?;
    let id = SecretId::of(&profile);
    let store = Arc::new(TestStore::default());
    let mut manager = manager_for(&store)?;

    // Entered without saving.
    let session = connect(&mut manager, &profile)?;
    wait_question(session).await;
    assert_eq!(store.reads(), 0, "read before the host key was accepted");
    let log = server.log().await?;
    assert!(!log.contains(USER), "a login before the host key:\n{log}");
    accept_key(session, &server).await;
    let question = wait_secret(session).await;
    assert_question(&question, SecretKind::Password, AskReason::NotSaved, false);
    assert_eq!(question.key_file(), None);
    assert!(question.unavailable().is_none(), "{question:?}");
    assert_eq!(store.reads(), 1);
    answer(session, &question, &server.password, false);
    wait_connected(session).await;
    assert_eq!(store.writes(), 0, "saved although not chosen");
    assert!(store.lacks(&id)?, "saved although not chosen");
    accepted_log(&server, method).await?;

    // Asked again. A wrong answer is not saved, and the next one goes over the
    // same connection.
    let connections = server.log().await?.matches(CONNECTION).count();
    let session = connect(&mut manager, &profile)?;
    accept_key(session, &server).await;
    let question = wait_secret(session).await;
    assert_question(&question, SecretKind::Password, AskReason::NotSaved, false);
    answer(session, &question, WRONG, true);
    let again = wait_secret(session).await;
    assert_question(&again, SecretKind::Password, AskReason::Rejected, false);
    assert_eq!(store.writes(), 0, "a wrong password was saved");
    assert!(store.lacks(&id)?, "a wrong password was saved");

    // An answer to the earlier question does nothing.
    answer(session, &question, &server.password, true);
    session.refuse_secret(&question);
    let state = session.state();
    assert!(
        matches!(&state, SessionState::AskSecret(open) if Arc::ptr_eq(open, &again)),
        "{state:?}"
    );

    answer(session, &again, &server.password, true);
    wait_connected(session).await;
    assert!(store.holds(&id, &server.password)?, "not saved");
    assert!(session.take_save_problem().is_none());
    let log = wait_log(&server, "the second login", |log| {
        log.matches(&format!("Accepted {method}")).count() == 2
    })
    .await?;
    assert_eq!(log.matches(CONNECTION).count(), connections + 1, "{log}");

    // No question any more.
    let session = connect(&mut manager, &profile)?;
    accept_key(session, &server).await;
    wait_connected(session).await;
    assert_eq!(store.writes(), 1, "a saved password was written again");
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs Docker"]
async fn a_password_is_asked_until_it_is_saved() -> TestResult {
    asked_until_saved(Auth::Password, "password").await
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs Docker"]
async fn a_keyboard_interactive_password_is_asked_until_it_is_saved() -> TestResult {
    asked_until_saved(Auth::KeyboardInteractive, "keyboard-interactive").await
}

/// Case 4: the saved password is no longer right.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs Docker"]
async fn a_saved_password_is_replaced_only_by_a_right_one_to_save() -> TestResult {
    let server = SshServer::start(SshServerOptions::default()).await?;
    let profile = saved_host(&server, HostLogin::Password)?;
    let id = SecretId::of(&profile);
    let store = Arc::new(TestStore::default());
    let outdated = "the-old-password";
    store.put(&id, outdated)?;
    let mut manager = manager_for(&store)?;

    let session = connect(&mut manager, &profile)?;
    accept_key(session, &server).await;
    let question = wait_secret(session).await;
    assert_question(&question, SecretKind::Password, AskReason::Rejected, true);
    assert!(store.holds(&id, outdated)?);
    answer(session, &question, &server.password, false);
    wait_connected(session).await;
    assert!(store.holds(&id, outdated)?, "replaced although not chosen");

    let session = connect(&mut manager, &profile)?;
    accept_key(session, &server).await;
    let question = wait_secret(session).await;
    assert_question(&question, SecretKind::Password, AskReason::Rejected, true);
    answer(session, &question, WRONG, true);
    let again = wait_secret(session).await;
    assert_question(&again, SecretKind::Password, AskReason::Rejected, true);
    assert!(store.holds(&id, outdated)?, "replaced by a wrong password");
    assert_eq!(store.writes(), 0);
    answer(session, &again, &server.password, true);
    wait_connected(session).await;
    assert!(store.holds(&id, &server.password)?, "not replaced");

    let session = connect(&mut manager, &profile)?;
    accept_key(session, &server).await;
    wait_connected(session).await;
    Ok(())
}

/// Changes one line of the hosts file, as a user with an editor would, and
/// returns the host as it is then.
fn edit(hosts: &HostStore, from: &str, to: &str) -> TestResult<HostProfile> {
    let text = fs::read_to_string(hosts.path())?;
    assert_eq!(text.matches(from).count(), 1, "{from:?} in:\n{text}");
    fs::write(hosts.path(), text.replace(from, to))?;
    let mut profiles = hosts.load()?;
    assert_eq!(profiles.len(), 1);
    Ok(profiles.remove(0))
}

/// Case 5: a changed host, port, or user in hosts.toml does not get the saved
/// password.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs Docker"]
async fn a_changed_login_does_not_get_the_saved_password() -> TestResult {
    let (server, other) = tokio::try_join!(
        SshServer::start(SshServerOptions::default()),
        SshServer::start(SshServerOptions::default()),
    )?;
    let dir = tempfile::tempdir()?;
    let hosts = HostStore::new(dir.path().join("hosts.toml"));
    let original = hosts.add(details(&server, HostLogin::Password)?)?;
    let content = fs::read(hosts.path())?;
    let id = SecretId::of(&original);
    let store = Arc::new(TestStore::default());
    store.put(&id, &server.password)?;
    let mut manager = manager_for(&store)?;

    // The saved password works for the host as it was saved.
    let session = connect(&mut manager, &original)?;
    accept_key(session, &server).await;
    wait_connected(session).await;
    session.disconnect();
    let log = accepted_log(&server, "password").await?;
    assert_eq!(password_attempts(&log), 1, "{log}");

    // Another name for the same server.
    let changed = edit(&hosts, "host = \"127.0.0.1\"", "host = \"localhost\"")?;
    assert_eq!(changed.id(), original.id());
    let session = connect(&mut manager, &changed)?;
    accept_key(session, &server).await;
    let question = wait_secret(session).await;
    assert_question(&question, SecretKind::Password, AskReason::NotSaved, false);
    let log = server.log().await?;
    assert_eq!(password_attempts(&log), 1, "{log}");
    answer(session, &question, &server.password, false);
    wait_connected(session).await;
    session.disconnect();
    let log = wait_log(&server, "the second login", |log| {
        log.matches("Accepted password").count() == 2
    })
    .await?;
    assert_eq!(password_attempts(&log), 2, "{log}");

    // Another user.
    fs::write(hosts.path(), &content)?;
    let changed = edit(&hosts, "user = \"cairn\"", "user = \"somebody\"")?;
    assert_eq!(changed.id(), original.id());
    let session = connect(&mut manager, &changed)?;
    accept_key(session, &server).await;
    let question = wait_secret(session).await;
    assert_question(&question, SecretKind::Password, AskReason::NotSaved, false);
    session.refuse_secret(&question);
    wait_closed(session, DEADLINE).await;
    let log = wait_log(
        &server,
        "the end of every connection",
        all_connections_ended,
    )
    .await?;
    assert_eq!(password_attempts(&log), 2, "{log}");

    // Another port, so another server.
    fs::write(hosts.path(), &content)?;
    let changed = edit(
        &hosts,
        &format!("port = {}", server.port),
        &format!("port = {}", other.port),
    )?;
    assert_eq!(changed.id(), original.id());
    let session = connect(&mut manager, &changed)?;
    accept_key(session, &other).await;
    let question = wait_secret(session).await;
    assert_question(&question, SecretKind::Password, AskReason::NotSaved, false);
    let log = other.log().await?;
    assert_eq!(password_attempts(&log), 0, "{log}");
    answer(session, &question, &other.password, false);
    wait_connected(session).await;
    let log = accepted_log(&other, "password").await?;
    assert_eq!(password_attempts(&log), 1, "{log}");

    assert_eq!(store.writes(), 0);
    assert!(store.holds(&id, &server.password)?);
    Ok(())
}

/// Case 6: keys of saved hosts.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs Docker"]
async fn a_passphrase_is_asked_until_it_is_saved() -> TestResult {
    let passphrase = "open sesame";
    let encrypted = keys::encrypted_ed25519(passphrase)?;
    let plain = keys::ed25519()?;
    let server = SshServer::start(SshServerOptions {
        password_login: false,
        authorized_keys: format!("{}\n{}", encrypted.public, plain.public),
        ..SshServerOptions::default()
    })
    .await?;
    let store = Arc::new(TestStore::default());
    let mut manager = manager_for(&store)?;

    // This comes first: the server must not have been contacted at all.
    let missing = PathBuf::from("cairn-test-key-that-does-not-exist");
    let profile = saved_host(&server, key_login_with(&missing))?;
    let error = wait_failed(connect(&mut manager, &profile)?).await;
    assert!(
        matches!(*error, ConnectError::KeyFileUnreadable { .. }),
        "{error:?}"
    );
    // A connection of our own shows up in the log, so an earlier one would too.
    let probe = TcpStream::connect((server.host.as_str(), server.port))?;
    let log = wait_log(&server, "the probe", |log| log.contains(CONNECTION)).await?;
    assert_eq!(log.matches(CONNECTION).count(), 1, "{log}");
    drop(probe);

    // An unencrypted key needs nothing from the store or the user.
    let profile = saved_host(&server, key_login_with(&plain.path))?;
    let session = connect(&mut manager, &profile)?;
    accept_key(session, &server).await;
    wait_connected(session).await;
    assert_eq!((store.reads(), store.writes()), (0, 0));

    let profile = saved_host(&server, key_login_with(&encrypted.path))?;
    let id = SecretId::of(&profile);
    let session = connect(&mut manager, &profile)?;
    wait_question(session).await;
    assert_eq!(store.reads(), 0, "read before the host key was accepted");
    accept_key(session, &server).await;
    let question = wait_secret(session).await;
    assert_question(
        &question,
        SecretKind::Passphrase,
        AskReason::NotSaved,
        false,
    );
    assert_eq!(question.key_file(), Some(encrypted.path.as_path()));
    answer(session, &question, "wrong", true);
    let again = wait_secret(session).await;
    assert_question(&again, SecretKind::Passphrase, AskReason::Rejected, false);
    assert_eq!(again.key_file(), Some(encrypted.path.as_path()));
    assert_eq!(store.writes(), 0, "a wrong passphrase was saved");
    answer(session, &again, passphrase, true);
    wait_connected(session).await;
    assert!(store.holds(&id, passphrase)?, "not saved");

    let session = connect(&mut manager, &profile)?;
    accept_key(session, &server).await;
    wait_connected(session).await;
    assert_eq!(store.writes(), 1);

    // Three logins with a key, and none that the server refused.
    let log = wait_log(&server, "three logins", |log| {
        log.matches("Accepted publickey").count() == 3
    })
    .await?;
    assert!(!log.contains("Failed publickey"), "{log}");
    Ok(())
}

/// Case 7: a saved password for a server that does not take passwords.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs Docker"]
async fn a_server_without_password_login_is_not_asked_about() -> TestResult {
    let server = SshServer::start(SshServerOptions {
        password_login: false,
        ..SshServerOptions::default()
    })
    .await?;
    let profile = saved_host(&server, HostLogin::Password)?;
    let store = Arc::new(TestStore::default());
    store.put(&SecretId::of(&profile), WRONG)?;
    let mut manager = manager_for(&store)?;

    let session = connect(&mut manager, &profile)?;
    accept_key(session, &server).await;
    let error = failure(SessionState::Closed(wait_closed(session, DEADLINE).await));

    assert!(
        matches!(
            *error,
            ConnectError::MethodNotOffered {
                wanted: "password",
                ..
            }
        ),
        "{error:?}"
    );
    assert_eq!(store.reads(), 0, "read although it cannot be used");
    let log = wait_log(&server, "the end of the connection", all_connections_ended).await?;
    assert_eq!(password_attempts(&log), 0, "{log}");
    Ok(())
}

/// Case 9: a keychain that does not work.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs Docker"]
async fn a_failing_store_does_not_stop_the_login() -> TestResult {
    let server = SshServer::start(SshServerOptions::default()).await?;
    let profile = saved_host(&server, HostLogin::Password)?;
    let id = SecretId::of(&profile);
    let failure = SecretError::Unavailable {
        reason: "locked for this test".to_owned(),
    };

    let store = Arc::new(TestStore {
        read_failure: Some(failure.clone()),
        ..TestStore::default()
    });
    let mut manager = manager_for(&store)?;
    let session = connect(&mut manager, &profile)?;
    accept_key(session, &server).await;
    let question = wait_secret(session).await;
    assert_question(&question, SecretKind::Password, AskReason::NotSaved, false);
    assert_eq!(question.unavailable(), Some(&failure));
    answer(session, &question, &server.password, true);
    wait_connected(session).await;
    assert_eq!(store.writes(), 0, "written to a store that cannot be read");
    assert!(session.take_save_problem().is_none());

    let store = Arc::new(TestStore {
        write_failure: Some(failure.clone()),
        ..TestStore::default()
    });
    let mut manager = manager_for(&store)?;
    let session = connect(&mut manager, &profile)?;
    accept_key(session, &server).await;
    let question = wait_secret(session).await;
    assert!(question.unavailable().is_none(), "{question:?}");
    answer(session, &question, &server.password, true);
    wait_connected(session).await;
    assert_eq!(store.writes(), 1);
    assert!(store.lacks(&id)?);
    assert_eq!(session.take_save_problem(), Some(failure));
    assert_eq!(session.take_save_problem(), None);
    Ok(())
}

/// Case 10: what can end an open question.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs Docker"]
async fn an_open_question_for_a_secret() -> TestResult {
    let server = SshServer::start(SshServerOptions::default()).await?;
    let profile = saved_host(&server, HostLogin::Password)?;
    let store = Arc::new(TestStore::default());
    let mut manager = manager_for(&store)?;

    let session = connect(&mut manager, &profile)?;
    accept_key(session, &server).await;
    let question = wait_secret(session).await;
    session.refuse_secret(&question);
    let error = failure(SessionState::Closed(wait_closed(session, DEADLINE).await));
    assert!(matches!(*error, ConnectError::LoginCanceled), "{error:?}");

    let session = connect(&mut manager, &profile)?;
    accept_key(session, &server).await;
    wait_secret(session).await;
    session.disconnect();
    let reason = wait_closed(session, DEADLINE).await;
    assert!(matches!(reason, CloseReason::ByUser), "{reason:?}");
    let log = wait_log(
        &server,
        "the end of every connection",
        all_connections_ended,
    )
    .await?;
    assert_eq!(password_attempts(&log), 0, "{log}");

    let session = connect(&mut manager, &profile)?;
    accept_key(session, &server).await;
    let question = wait_secret(session).await;
    server.stop().await?;
    let reason = wait_closed(session, Duration::from_secs(5)).await;
    let error = failure(SessionState::Closed(reason));
    assert!(matches!(*error, ConnectError::ClosedByServer), "{error:?}");
    // Too late to matter.
    answer(session, &question, &server.password, true);
    assert!(matches!(session.state(), SessionState::Closed(_)));
    assert_eq!(store.writes(), 0);
    Ok(())
}

/// Case 11: nothing waits for a slow keychain.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs Docker"]
async fn a_slow_store_holds_nothing_up() -> TestResult {
    const DELAY: Duration = Duration::from_secs(1);
    const AT_ONCE: Duration = Duration::from_millis(500);

    let server = SshServer::start(SshServerOptions::default()).await?;
    let profile = saved_host(&server, HostLogin::Password)?;
    let store = Arc::new(TestStore {
        read_delay: DELAY,
        ..TestStore::default()
    });
    store.put(&SecretId::of(&profile), &server.password)?;
    let mut manager = manager_for(&store)?;
    let id = open_request(&mut manager, ConnectRequest::to_host(&profile))?;
    let session = get(&manager, &id);
    accept_key(session, &server).await;
    wait_for(session, "the read of the store", |_| store.reads() == 1).await;

    let started = Instant::now();
    let state = session.state();
    session.send(b"x".to_vec());
    session.resize(cairn_core::terminal::TerminalSize::new(100, 30));
    drop(session.terminal());
    assert!(session.take_save_problem().is_none());
    let status = manager.secret_status(&SecretId::new(&profile, SecretKind::Passphrase));
    session.disconnect();
    let reason = wait_closed(session, DEADLINE).await;
    let took = started.elapsed();

    assert!(matches!(state, SessionState::LoggingIn), "{state:?}");
    assert_eq!(status, SecretStatus::Checking);
    assert!(matches!(reason, CloseReason::ByUser), "{reason:?}");
    assert!(took < AT_ONCE, "waited {took:?} for the store");
    Ok(())
}

/// Waits until the status of a secret is no longer being checked and is
/// `expected`.
async fn wait_status(manager: &SessionManager, id: &SecretId, expected: SecretStatus) {
    let deadline = Instant::now() + DEADLINE;
    loop {
        let status = manager.secret_status(id);
        if status == expected {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "the status stayed {status:?} instead of {expected:?}"
        );
        sleep(Duration::from_millis(10)).await;
    }
}

/// Case 12: what the front end learns about saved secrets, and forgetting them.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs Docker"]
async fn the_status_of_a_secret_follows_saving_and_forgetting() -> TestResult {
    let server = SshServer::start(SshServerOptions::default()).await?;
    let profile = saved_host(&server, HostLogin::Password)?;
    let id = SecretId::of(&profile);
    let store = Arc::new(TestStore::default());
    let mut manager = manager_for(&store)?;

    assert_eq!(manager.secret_status(&id), SecretStatus::Checking);
    wait_status(&manager, &id, SecretStatus::Missing).await;

    let session = connect(&mut manager, &profile)?;
    accept_key(session, &server).await;
    let question = wait_secret(session).await;
    answer(session, &question, &server.password, true);
    wait_connected(session).await;
    wait_status(&manager, &id, SecretStatus::Saved).await;

    manager.forget_secrets(vec![id.clone()]);
    wait_status(&manager, &id, SecretStatus::Missing).await;
    assert!(store.lacks(&id)?, "still in the store");

    // Another manager finds what is saved when it starts.
    store.put(&id, &server.password)?;
    let other = manager_for(&store)?;
    assert_eq!(other.secret_status(&id), SecretStatus::Checking);
    wait_status(&other, &id, SecretStatus::Saved).await;
    Ok(())
}

/// Case 13: after logins with saved secrets, no file holds one, and neither
/// does any debug output.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs Docker"]
async fn no_secret_reaches_a_file_or_debug_output() -> TestResult {
    let password = "cairn-marker-password-5f1c";
    let passphrase = "cairn-marker-passphrase-9a27";
    let wrong = "cairn-marker-wrong-3d84";
    let encrypted = keys::encrypted_ed25519(passphrase)?;
    let server = SshServer::start(SshServerOptions {
        authorized_keys: encrypted.public.clone(),
        password: Some(password.to_owned()),
        ..SshServerOptions::default()
    })
    .await?;

    // Every file that Cairn writes for this goes into one directory.
    let dir = tempfile::tempdir()?;
    let hosts = HostStore::new(dir.path().join("hosts.toml"));
    let known_hosts = KnownHosts::new(dir.path().join("known_hosts"), None);
    let store = Arc::new(TestStore::default());
    let mut manager = manager_with_secrets(known_hosts, store.clone())?;
    let mut shown = Vec::new();
    let mut trusted = false;

    for (login, secret) in [
        (HostLogin::Password, password),
        (key_login_with(&encrypted.path), passphrase),
    ] {
        let profile = hosts.add(details(&server, login)?)?;
        let id = SecretId::of(&profile);
        let request = ConnectRequest::to_host(&profile);
        shown.push(format!("{profile:?} {id:?} {id} {request:?}"));

        let session = connect(&mut manager, &profile)?;
        if !trusted {
            let question = wait_question(session).await;
            shown.push(format!("{:?}", session.state()));
            session.accept_host_key(&question, Trust::Save);
            trusted = true;
        }
        for answered in [wrong, secret] {
            let question = wait_secret(session).await;
            shown.push(format!("{question:?} {:?}", session.state()));
            answer(session, &question, answered, true);
            shown.push(format!("{:?}", session.state()));
        }
        wait_connected(session).await;
        assert!(store.holds(&id, secret)?, "not saved");
        shown.push(format!("{:?}", session.state()));
        session.disconnect();
        wait_closed(session, DEADLINE).await;
        shown.push(format!("{:?}", session.state()));

        // With the saved secret.
        let session = connect(&mut manager, &profile)?;
        wait_connected(session).await;
        shown.push(format!("{:?}", session.state()));
    }

    // A rejected password and a refusal, which end in errors.
    let typed = ConnectRequest::new(
        &server.host,
        server.port,
        USER,
        Credentials::Password(wrong.into()),
    )?;
    shown.push(format!("{typed:?}"));
    let id = open_request(&mut manager, typed)?;
    let reason = wait_closed(get(&manager, &id), DEADLINE).await;
    shown.push(format!("{reason:?}"));

    let markers = [password, passphrase, wrong];
    let mut names = Vec::new();
    for entry in fs::read_dir(dir.path())? {
        let path = entry?.path();
        let content = fs::read(&path)?;
        for (number, marker) in markers.iter().enumerate() {
            assert!(
                !content
                    .windows(marker.len())
                    .any(|part| part == marker.as_bytes()),
                "marker {number} is in {}",
                path.display()
            );
        }
        names.extend(path.file_name().map(|name| name.to_owned()));
    }
    for expected in ["hosts.toml", "known_hosts"] {
        assert!(names.iter().any(|name| name == expected), "{names:?}");
    }
    for (number, marker) in markers.iter().enumerate() {
        assert!(
            !shown.iter().any(|text| text.contains(marker)),
            "marker {number} is in debug output"
        );
    }
    Ok(())
}
