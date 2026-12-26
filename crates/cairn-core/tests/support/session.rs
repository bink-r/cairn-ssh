//! Drives sessions through the public API, the way a front end does.
//!
//! Every wait polls until a deadline and then panics with the session state and
//! the screen. Neither can hold a password or a private key: none is typed into
//! a shell, and errors and states never carry one.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use cairn_core::known_hosts::KnownHosts;
use cairn_core::secrets::{MemoryStore, SecretStore};
use cairn_core::session::{
    CloseReason, HostKeyQuestion, Session, SessionId, SessionManager, SessionState,
    TerminalOptions, Trust, Wake,
};
use cairn_core::ssh::{ConnectError, ConnectRequest, Credentials};
use cairn_core::terminal::{CellWidth, Palette, Snapshot, TerminalSize};
use cairn_core::theme::Theme;
use tokio::time::{Instant, sleep};

use super::{SshServer, TestResult, USER};

/// How long anything may take.
pub const DEADLINE: Duration = Duration::from_secs(10);
/// How often a condition is looked at.
const POLL: Duration = Duration::from_millis(10);

pub const COLUMNS: u16 = 80;
pub const ROWS: u16 = 24;

/// A manager that knows no server and forgets what it learns.
pub fn manager() -> TestResult<SessionManager> {
    manager_with(nothing_known())
}

/// The same, which calls `wake` when there is something to show.
pub fn manager_with_wake(wake: Wake) -> TestResult<SessionManager> {
    let secrets = Arc::new(MemoryStore::default());
    Ok(SessionManager::new(nothing_known(), secrets, wake)?)
}

fn nothing_known() -> KnownHosts {
    // Nothing is saved, so the file is never made.
    let nowhere = std::env::temp_dir().join("cairn-test-known-hosts-that-never-exist");
    KnownHosts::new(nowhere, None)
}

pub fn manager_with(known_hosts: KnownHosts) -> TestResult<SessionManager> {
    manager_with_secrets(known_hosts, Arc::new(MemoryStore::default()))
}

pub fn manager_with_secrets(
    known_hosts: KnownHosts,
    secrets: Arc<dyn SecretStore>,
) -> TestResult<SessionManager> {
    Ok(SessionManager::new(known_hosts, secrets, Arc::new(|| {}))?)
}

/// Starts a session for the test user on `server`.
pub fn open(
    manager: &mut SessionManager,
    server: &SshServer,
    credentials: Credentials,
) -> TestResult<SessionId> {
    let request = ConnectRequest::new(&server.host, server.port, USER, credentials)?;
    open_request(manager, request)
}

/// Starts a session with the terminal that all tests use.
pub fn open_request(
    manager: &mut SessionManager,
    request: ConnectRequest,
) -> TestResult<SessionId> {
    let theme = Theme::dark()?;
    let options = TerminalOptions {
        size: TerminalSize::new(COLUMNS, ROWS),
        scrollback: 1000,
        palette: Palette::from(&theme.color.terminal),
    };
    Ok(manager.open(request, options))
}

pub fn get<'a>(manager: &'a SessionManager, id: &SessionId) -> &'a Session {
    match manager.get(id) {
        Some(session) => session,
        None => panic!("the manager does not know {id}"),
    }
}

/// The right password of `server`.
pub fn password(server: &SshServer) -> Credentials {
    Credentials::Password(server.password.as_str().into())
}

pub fn key(path: &Path, passphrase: Option<&str>) -> Credentials {
    Credentials::PrivateKey {
        path: path.to_owned(),
        passphrase: passphrase.map(Into::into),
    }
}

/// The visible screen as text, without the empty rows at the bottom.
pub fn screen(session: &Session) -> String {
    let mut snapshot = Snapshot::default();
    session.terminal().snapshot(&mut snapshot);
    let rows: Vec<String> = snapshot
        .rows()
        .map(|cells| {
            let mut row = String::new();
            for cell in cells.iter().filter(|cell| cell.width != CellWidth::Spacer) {
                row.push(cell.character);
                row.push_str(cell.combining.as_deref().unwrap_or_default());
            }
            row.trim_end().to_owned()
        })
        .collect();
    rows.join("\n").trim_end().to_owned()
}

/// Sends text as if it was typed. Enter is `\r`.
pub fn type_text(session: &Session, text: &str) {
    session.send(text.as_bytes().to_vec());
}

/// Waits until `ready` says yes.
pub async fn wait_for(session: &Session, what: &str, ready: impl Fn(&Session) -> bool) {
    wait_within(session, DEADLINE, what, ready).await;
}

pub async fn wait_within(
    session: &Session,
    limit: Duration,
    what: &str,
    ready: impl Fn(&Session) -> bool,
) {
    let deadline = Instant::now() + limit;
    while !ready(session) {
        assert!(
            Instant::now() < deadline,
            "no {what} within {limit:?}\nstate: {:?}\nscreen:\n{}",
            session.state(),
            screen(session),
        );
        sleep(POLL).await;
    }
}

/// Waits until `text` is on the screen. Choose a text that the typed command
/// does not contain, or its echo already matches.
pub async fn wait_screen(session: &Session, text: &str) {
    wait_for(session, &format!("{text:?} on the screen"), |session| {
        screen(session).contains(text)
    })
    .await;
}

/// Whether the last line on the screen is a shell prompt that waits for input.
pub fn at_prompt(session: &Session) -> bool {
    screen(session).ends_with('$')
}

/// Waits for the host key question. Panics if the session ends instead.
pub async fn wait_question(session: &Session) -> Arc<HostKeyQuestion> {
    wait_for(session, "host key question", |session| {
        matches!(
            session.state(),
            SessionState::ConfirmHostKey(_) | SessionState::Closed(_)
        )
    })
    .await;
    match session.state() {
        SessionState::ConfirmHostKey(question) => question,
        state => panic!("expected the host key question, got {state:?}"),
    }
}

/// Waits for the question, checks that it shows the key of `server`, and
/// accepts it.
pub async fn accept_key(session: &Session, server: &SshServer) {
    let question = wait_question(session).await;
    assert_eq!(question.key().algorithm(), server.host_key_type);
    assert_eq!(question.key().fingerprint(), server.fingerprint);
    session.accept_host_key(&question, Trust::Once);
}

/// Accepts the host key and waits for the shell prompt.
pub async fn log_in(session: &Session, server: &SshServer) {
    accept_key(session, server).await;
    wait_for(session, "shell prompt", |session| {
        assert!(
            !matches!(session.state(), SessionState::Closed(_)),
            "the session ended: {:?}",
            session.state()
        );
        matches!(session.state(), SessionState::Connected) && at_prompt(session)
    })
    .await;
}

/// Opens a session with the password and waits for the shell prompt.
pub async fn shell(server: &SshServer) -> TestResult<(SessionManager, SessionId)> {
    let mut manager = manager()?;
    let id = open(&mut manager, server, password(server))?;
    log_in(get(&manager, &id), server).await;
    Ok((manager, id))
}

pub async fn wait_closed(session: &Session, limit: Duration) -> CloseReason {
    wait_within(session, limit, "end of the session", |session| {
        matches!(session.state(), SessionState::Closed(_))
    })
    .await;
    match session.state() {
        SessionState::Closed(reason) => reason,
        state => panic!("a closed session changed to {state:?}"),
    }
}

/// Waits for a session that must fail before it has a shell. A host key
/// question fails the wait at once.
pub async fn wait_failed(session: &Session) -> Arc<ConnectError> {
    wait_for(session, "failure", |session| {
        let state = session.state();
        assert!(
            !matches!(state, SessionState::ConfirmHostKey(_)),
            "unexpected host key question"
        );
        matches!(state, SessionState::Closed(_))
    })
    .await;
    failure(session.state())
}

/// The error of a session that never got a shell.
pub fn failure(state: SessionState) -> Arc<ConnectError> {
    match state {
        SessionState::Closed(CloseReason::Failed(error)) => error,
        state => panic!("expected a failed session, got {state:?}"),
    }
}

/// Waits until the server log satisfies `ready` and returns it.
pub async fn wait_log(
    server: &SshServer,
    what: &str,
    ready: impl Fn(&str) -> bool,
) -> TestResult<String> {
    let deadline = Instant::now() + DEADLINE;
    loop {
        let log = server.log().await?;
        if ready(&log) {
            return Ok(log);
        }
        assert!(
            Instant::now() < deadline,
            "the server log never showed {what}:\n{log}"
        );
        sleep(POLL).await;
    }
}

/// Logged by sshd for every connection it receives.
pub const CONNECTION: &str = "Connection from ";

/// Whether sshd has seen the end of a connection.
pub fn connection_ended(log: &str) -> bool {
    [
        "Connection closed by",
        "Connection reset by",
        "Disconnected from",
    ]
    .iter()
    .any(|line| log.contains(line))
}

/// Whether sshd has seen the end of every connection it has logged.
pub fn all_connections_ended(log: &str) -> bool {
    let ports = log.lines().filter_map(|line| {
        let (_, rest) = line.split_once(CONNECTION)?;
        rest.split_once(" port ")?.1.split(' ').next()
    });
    let mut connections = 0;
    for port in ports {
        connections += 1;
        let port = format!(" port {port}");
        let ended = log.lines().any(|line| {
            connection_ended(line)
                && line
                    .split_once(&port)
                    .is_some_and(|(_, rest)| !rest.starts_with(|c: char| c.is_ascii_digit()))
        });
        if !ended {
            return false;
        }
    }
    connections > 0
}

/// The server saw connections, and nothing about who wanted to log in.
pub async fn assert_no_login(server: &SshServer) -> TestResult {
    let log = wait_log(server, "the end of every connection", all_connections_ended).await?;
    for word in [USER, "Accepted", "Failed", "password", "publickey"] {
        assert!(!log.contains(word), "the log mentions {word:?}:\n{log}");
    }
    Ok(())
}
