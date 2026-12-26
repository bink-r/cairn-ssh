//! Integration tests for trusted servers against a real OpenSSH server. They need
//! Docker and run with `scripts/check.ps1 -Integration`.
//!
//! Every test uses its own directory for Cairn's file and the one of OpenSSH.

mod support;

use std::fs::{self, File};
use std::net::TcpStream;
use std::path::PathBuf;
use std::process::Command;
use std::sync::Arc;

use cairn_core::known_hosts::{KnownHosts, KnownHostsError};
use cairn_core::session::{
    CloseReason, HostKeyQuestion, Session, SessionManager, SessionState, Trust,
};
use cairn_core::ssh::{ConnectError, HostKey as PublicHostKey};
use support::keys;
use support::session::*;
use support::{HostKey, SshServer, SshServerOptions, TestResult, USER};
use tempfile::TempDir;

/// The two files of one test. Neither exists at first.
struct Files {
    dir: TempDir,
    own: PathBuf,
    openssh: PathBuf,
}

impl Files {
    fn new() -> TestResult<Self> {
        let dir = tempfile::tempdir()?;
        let own = dir.path().join("known_hosts");
        let openssh = dir.path().join("openssh_known_hosts");
        Ok(Self { dir, own, openssh })
    }

    fn manager(&self) -> TestResult<SessionManager> {
        manager_with(KnownHosts::new(&self.own, Some(self.openssh.clone())))
    }

    fn own(&self) -> TestResult<String> {
        Ok(fs::read_to_string(&self.own)?)
    }

    /// Whether neither file, nor anything else, was made.
    fn is_untouched(&self) -> TestResult<bool> {
        Ok(fs::read_dir(self.dir.path())?.next().is_none())
    }
}

/// How the files name `server`, whose port is never 22.
fn name(server: &SshServer) -> String {
    format!("[{}]:{}", server.host, server.port)
}

/// The line that saves `key` for `server`.
fn entry(server: &SshServer, key: &str) -> String {
    format!("{} {key}\n", name(server))
}

/// The key that `server` presents when nothing is known about it.
fn public(server: &SshServer) -> &str {
    &server.host_keys[0].public
}

fn host_key(text: &str) -> PublicHostKey {
    match PublicHostKey::from_openssh(text) {
        Some(key) => key,
        None => panic!("not a public key: {text}"),
    }
}

/// Opens a session with the right password.
fn connect<'a>(manager: &'a mut SessionManager, server: &SshServer) -> TestResult<&'a Session> {
    let id = open(manager, server, password(server))?;
    Ok(get(manager, &id))
}

/// Waits for the question and checks that it shows the key of `server`.
async fn question_about(session: &Session, server: &SshServer) -> Arc<HostKeyQuestion> {
    let question = wait_question(session).await;
    assert_eq!(*question.key(), host_key(public(server)));
    assert_eq!(question.key().fingerprint(), server.fingerprint);
    question
}

/// Waits for the shell. A question, also a repeated one, fails the wait at once.
/// A question stays until it is answered, so polling cannot miss one.
async fn wait_connected(session: &Session) {
    wait_for(session, "connection", |session| {
        let state = session.state();
        assert!(
            !matches!(
                state,
                SessionState::ConfirmHostKey(_) | SessionState::Closed(_)
            ),
            "expected a connection, got {state:?}"
        );
        matches!(state, SessionState::Connected)
    })
    .await;
}

/// Asserts that the question is about a changed key, saved as `old` in that line.
fn assert_changed(question: &HostKeyQuestion, old: &str, path: &PathBuf, line: usize) {
    assert!(question.doubt().is_change(), "{question:?}");
    let [saved] = question.doubt().saved() else {
        panic!("expected one saved key: {question:?}");
    };
    assert_eq!(*saved.key(), host_key(old));
    assert_eq!(saved.path(), path);
    assert_eq!(saved.line(), line);
}

async fn assert_rejected(session: &Session) {
    session.reject_host_key();
    let error = failure(SessionState::Closed(wait_closed(session, DEADLINE).await));
    assert!(matches!(*error, ConnectError::HostKeyRejected), "{error:?}");
}

/// A changed key cannot be accepted for one connection only.
fn assert_once_is_ignored(session: &Session, question: &Arc<HostKeyQuestion>) {
    session.accept_host_key(question, Trust::Once);
    let state = session.state();
    assert!(
        matches!(&state, SessionState::ConfirmHostKey(open) if open == question),
        "{state:?}"
    );
}

/// Cases 1, 2, and 3: a new server, asked about once and then saved.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs Docker"]
async fn a_new_server_is_asked_about_until_it_is_saved() -> TestResult {
    let server = SshServer::start(SshServerOptions::default()).await?;
    let files = Files::new()?;
    let mut manager = files.manager()?;

    let session = connect(&mut manager, &server)?;
    let question = question_about(session, &server).await;
    assert!(!question.doubt().is_change(), "{question:?}");
    session.accept_host_key(&question, Trust::Once);
    wait_connected(session).await;
    assert!(files.is_untouched()?);

    let session = connect(&mut manager, &server)?;
    let question = question_about(session, &server).await;
    assert!(!question.doubt().is_change(), "{question:?}");
    session.accept_host_key(&question, Trust::Save);
    wait_connected(session).await;
    assert_eq!(files.own()?, entry(&server, public(&server)));
    assert!(!files.openssh.exists());

    wait_connected(connect(&mut manager, &server)?).await;
    drop(manager);
    wait_connected(connect(&mut files.manager()?, &server)?).await;

    // OpenSSH finds the saved key under the name it would use itself.
    let output = Command::new("ssh-keygen")
        .args(["-F", &name(&server), "-f"])
        .arg(&files.own)
        .output()?;
    let output = String::from_utf8(output.stdout)?;
    let found: Vec<&str> = output
        .lines()
        .filter(|line| !line.starts_with('#'))
        .collect();
    assert_eq!(found, [entry(&server, public(&server)).trim_end()]);
    Ok(())
}

/// Case 4: the file holds another key for this server.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs Docker"]
async fn a_changed_key_is_replaced_only_when_saved() -> TestResult {
    let server = SshServer::start(SshServerOptions::default()).await?;
    let (old, other) = (keys::ed25519()?, keys::ed25519()?);
    let before = format!(
        "# my servers\nother.example {}  a comment\r\n",
        other.public
    );
    let after = "\n# the end\n";
    let content = format!("{before}{}{after}", entry(&server, &old.public));
    let files = Files::new()?;
    fs::write(&files.own, &content)?;
    let mut manager = files.manager()?;

    let session = connect(&mut manager, &server)?;
    let question = question_about(session, &server).await;
    assert_changed(&question, &old.public, &files.own, 3);
    assert_rejected(session).await;
    assert_no_login(&server).await?;
    assert_eq!(files.own()?, content);

    let session = connect(&mut manager, &server)?;
    let question = question_about(session, &server).await;
    assert_once_is_ignored(session, &question);
    session.accept_host_key(&question, Trust::Save);
    wait_connected(session).await;
    assert_eq!(
        files.own()?,
        format!("{before}{after}{}", entry(&server, public(&server)))
    );

    wait_connected(connect(&mut manager, &server)?).await;
    Ok(())
}

/// Cases 5 and 6: what the file of OpenSSH says, which is never changed.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs Docker"]
async fn the_openssh_file_is_read_and_never_written() -> TestResult {
    let server = SshServer::start(SshServerOptions::default()).await?;

    // An old key there: the new one goes into Cairn's file, which then decides.
    let old = keys::ed25519()?;
    let content = format!("# openssh\n{}", entry(&server, &old.public));
    let files = Files::new()?;
    fs::write(&files.openssh, &content)?;
    let mut manager = files.manager()?;
    let session = connect(&mut manager, &server)?;
    let question = question_about(session, &server).await;
    assert_changed(&question, &old.public, &files.openssh, 2);
    assert_once_is_ignored(session, &question);
    session.accept_host_key(&question, Trust::Save);
    wait_connected(session).await;
    assert_eq!(files.own()?, entry(&server, public(&server)));
    wait_connected(connect(&mut manager, &server)?).await;
    assert_eq!(fs::read_to_string(&files.openssh)?, content);

    // The right key there, with the name in plain text and hashed.
    for hash in [false, true] {
        let files = Files::new()?;
        fs::write(&files.openssh, entry(&server, public(&server)))?;
        if hash {
            let done = Command::new("ssh-keygen")
                .args(["-H", "-f"])
                .arg(&files.openssh)
                .output()?;
            assert!(done.status.success(), "ssh-keygen -H failed");
        }
        let content = fs::read(&files.openssh)?;
        assert_eq!(content.starts_with(b"|1|"), hash);

        wait_connected(connect(&mut files.manager()?, &server)?).await;
        assert!(!files.own.exists());
        assert_eq!(fs::read(&files.openssh)?, content);
    }
    Ok(())
}

/// Cases 7 and 8: connections that fail without a question.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs Docker"]
async fn unreadable_and_revoked_keys_stop_the_connection() -> TestResult {
    let server = SshServer::start(SshServerOptions::default()).await?;

    // This comes first: the server must not have been contacted at all.
    let files = Files::new()?;
    fs::create_dir(&files.own)?;
    let mut manager = files.manager()?;
    let error = wait_failed(connect(&mut manager, &server)?).await;
    assert!(
        matches!(
            *error,
            ConnectError::KnownHosts(KnownHostsError::Read { .. })
        ),
        "{error:?}"
    );
    // A connection of our own shows up in the log, so an earlier one would too.
    let probe = TcpStream::connect((server.host.as_str(), server.port))?;
    let log = wait_log(&server, "the probe", |log| log.contains(CONNECTION)).await?;
    assert_eq!(log.matches(CONNECTION).count(), 1, "{log}");
    drop(probe);

    let saved = entry(&server, public(&server));
    let revoked = format!("@revoked {saved}");
    // What each file holds, and where the revocation is: in Cairn's file or not,
    // and in which line.
    for (own, openssh, in_own, line) in [
        (revoked.clone(), String::new(), true, 1),
        (format!("{saved}{revoked}"), String::new(), true, 2),
        (String::new(), revoked.clone(), false, 1),
        (saved.clone(), revoked.clone(), false, 1),
    ] {
        let files = Files::new()?;
        fs::write(&files.own, &own)?;
        fs::write(&files.openssh, &openssh)?;
        let mut manager = files.manager()?;

        let error = wait_failed(connect(&mut manager, &server)?).await;

        let expected = if in_own { &files.own } else { &files.openssh };
        match &*error {
            ConnectError::HostKeyRevoked { path, line: found } => {
                assert_eq!((path, *found), (expected, line));
            }
            error => panic!("expected a revoked key, got {error:?}"),
        }
        assert_eq!(files.own()?, own);
    }
    assert_no_login(&server).await
}

/// Cases 13, 10, and 14: what can happen while the question is open.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs Docker"]
async fn an_open_question() -> TestResult {
    let server = SshServer::start(SshServerOptions::default()).await?;

    // Disconnecting is not a yes.
    let files = Files::new()?;
    let mut manager = files.manager()?;
    let session = connect(&mut manager, &server)?;
    question_about(session, &server).await;
    session.disconnect();
    let reason = wait_closed(session, DEADLINE).await;
    assert!(matches!(reason, CloseReason::ByUser), "{reason:?}");
    assert!(files.is_untouched()?);

    // Another key is saved for the server before the user answers.
    let session = connect(&mut manager, &server)?;
    let question = question_about(session, &server).await;
    assert!(!question.doubt().is_change(), "{question:?}");
    let other = keys::ed25519()?;
    fs::write(&files.own, entry(&server, &other.public))?;
    session.accept_host_key(&question, Trust::Save);
    let question = question_about(session, &server).await;
    assert_changed(&question, &other.public, &files.own, 1);
    assert!(
        matches!(question.problem(), Some(KnownHostsError::Outdated)),
        "{question:?}"
    );
    assert_eq!(files.own()?, entry(&server, &other.public));
    assert_rejected(session).await;
    assert_no_login(&server).await?;

    // Two sessions ask about the same new server.
    let files = Files::new()?;
    let mut manager = files.manager()?;
    let first = open(&mut manager, &server, password(&server))?;
    let second = open(&mut manager, &server, password(&server))?;
    let (first, second) = (get(&manager, &first), get(&manager, &second));
    let first_question = question_about(first, &server).await;
    let second_question = question_about(second, &server).await;
    first.accept_host_key(&first_question, Trust::Save);
    wait_connected(first).await;
    second.accept_host_key(&second_question, Trust::Save);
    wait_connected(second).await;
    assert_eq!(files.own()?, entry(&server, public(&server)));
    Ok(())
}

/// Case 9: another copy of Cairn holds the lock of the file for too long.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs Docker"]
async fn a_failed_save_asks_again() -> TestResult {
    let server = SshServer::start(SshServerOptions::default()).await?;
    let files = Files::new()?;
    let lock = File::create(files.dir.path().join("known_hosts.lock"))?;
    lock.lock()?;
    let mut manager = files.manager()?;
    let session = connect(&mut manager, &server)?;
    let question = question_about(session, &server).await;
    assert!(question.problem().is_none(), "{question:?}");

    session.accept_host_key(&question, Trust::Save);
    // Saving gives up after a few seconds.
    let again = question_about(session, &server).await;
    assert!(
        matches!(again.problem(), Some(KnownHostsError::Busy { .. })),
        "{again:?}"
    );
    assert!(!files.own.exists());
    let log = server.log().await?;
    assert!(!log.contains(USER), "a login while asking:\n{log}");

    lock.unlock()?;
    session.accept_host_key(&again, Trust::Save);
    wait_connected(session).await;
    assert_eq!(files.own()?, entry(&server, public(&server)));
    // All of this was one connection.
    let log = wait_log(&server, "the login", |log| {
        log.contains("Accepted password")
    })
    .await?;
    assert_eq!(log.matches(CONNECTION).count(), 1, "{log}");
    Ok(())
}

/// Cases 11 and 12: servers with keys of several types.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs Docker"]
async fn the_saved_key_type_is_asked_for() -> TestResult {
    let (several, single) = tokio::try_join!(
        SshServer::start(SshServerOptions {
            host_key: HostKey::All,
            ..SshServerOptions::default()
        }),
        SshServer::start(SshServerOptions::default()),
    )?;
    let algorithms: Vec<&str> = several
        .host_keys
        .iter()
        .map(|key| key.algorithm.as_str())
        .collect();
    assert_eq!(
        algorithms,
        ["ssh-ed25519", "ssh-rsa", "ecdsa-sha2-nistp256"]
    );

    // Without a saved key the server shows its ed25519 key, so the two below
    // are only presented because they are asked for.
    let files = Files::new()?;
    let mut manager = files.manager()?;
    let session = connect(&mut manager, &several)?;
    question_about(session, &several).await;
    session.disconnect();

    for key in &several.host_keys[1..] {
        let files = Files::new()?;
        let content = entry(&several, &key.public);
        fs::write(&files.own, &content)?;
        wait_connected(connect(&mut files.manager()?, &several)?).await;
        assert_eq!(files.own()?, content);
    }

    // The saved type is not offered at all.
    let rsa = &several.host_keys[1].public;
    let files = Files::new()?;
    fs::write(&files.own, entry(&single, rsa))?;
    let mut manager = files.manager()?;
    let session = connect(&mut manager, &single)?;
    let question = question_about(session, &single).await;
    assert_changed(&question, rsa, &files.own, 1);
    assert_rejected(session).await;
    assert_no_login(&single).await
}
