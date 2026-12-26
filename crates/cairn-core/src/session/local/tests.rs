use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use crate::known_hosts::KnownHosts;
use crate::local::LocalShell;
use crate::secrets::MemoryStore;
use crate::session::{
    CloseReason, Session, SessionId, SessionManager, SessionState, TerminalOptions, Wake,
};
use crate::ssh::{ConnectRequest, Credentials};
use crate::suggest::{LineHint, Take};
use crate::terminal::{Palette, Scroll, Snapshot, TerminalSize};
use crate::theme::Theme;

struct Fixture {
    manager: SessionManager,
    dir: tempfile::TempDir,
}

impl Fixture {
    fn new() -> Self {
        Self::with_wake(Arc::new(|| {}))
    }

    fn with_wake(wake: Wake) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let known_hosts = KnownHosts::new(dir.path().join("known_hosts"), None);
        let secrets = Arc::new(MemoryStore::default());
        let manager = SessionManager::new(known_hosts, secrets, wake)
            .unwrap()
            .remember_commands_in(dir.path().join("commands"));
        Self { manager, dir }
    }

    fn open(&mut self, shell: LocalShell) -> SessionId {
        let options = TerminalOptions {
            size: TerminalSize::new(80, 24),
            scrollback: 1000,
            palette: Palette::from(&Theme::dark().unwrap().color.terminal),
        };
        self.manager.open_local(shell, options)
    }

    fn get(&self, id: &SessionId) -> &Session {
        self.manager.get(id).unwrap()
    }
}

fn plain() -> LocalShell {
    if cfg!(windows) {
        let system = std::env::var("SystemRoot").unwrap();
        LocalShell::running(&format!(r"{system}\System32\cmd.exe"), &["/d"])
    } else {
        LocalShell::running("/bin/sh", &[])
    }
}

fn screen(session: &Session) -> String {
    let mut snapshot = Snapshot::default();
    session.terminal().snapshot(&mut snapshot);
    let rows = snapshot.rows().map(|cells| {
        let row: String = cells.iter().map(|cell| cell.character).collect();
        row.trim_end().to_owned()
    });
    rows.collect::<Vec<_>>().join("\n")
}

fn wait_for(session: &Session, what: &str, ready: impl Fn(&Session) -> bool) {
    let end = Instant::now() + Duration::from_secs(20);
    while !ready(session) {
        assert!(
            Instant::now() < end,
            "no {what}: {:?}\n{}",
            session.state(),
            screen(session)
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn wait_screen(session: &Session, text: &str, count: usize) {
    wait_for(session, text, |session| {
        // The prompt can be so long that a word goes on in the next row.
        let shown = screen(session).replace('\n', "");
        shown.matches(text).count() >= count
    });
}

fn is_running(session: &Session) -> bool {
    matches!(session.state(), SessionState::Connected)
}

fn type_text(session: &Session, text: &str) {
    session.send(text.as_bytes().to_vec());
}

#[test]
fn a_session_with_a_shell_on_this_computer() {
    let mut fixture = Fixture::new();
    let id = fixture.open(plain());
    let session = fixture.get(&id);
    wait_for(session, "shell", is_running);
    assert_eq!(session.shells(), 1);
    type_text(session, "echo first-word\r");
    wait_screen(session, "first-word", 2);
    type_text(session, "exit 5\r");
    wait_for(session, "end", |session| {
        matches!(
            session.state(),
            SessionState::Closed(CloseReason::Exited {
                status: Some(5),
                was_killed: false
            })
        )
    });

    // Another one below the text of the first.
    session.open_again();
    wait_for(session, "second shell", is_running);
    assert_eq!(session.shells(), 2);
    type_text(session, "echo second-word\r");
    wait_screen(session, "second-word", 2);
    // Windows clears the screen for a new shell, which moves the old text up.
    session.terminal().scroll(Scroll::Top);
    wait_screen(session, "first-word", 2);

    session.disconnect();
    wait_for(session, "end", |session| {
        matches!(session.state(), SessionState::Closed(CloseReason::ByUser))
    });
}

#[test]
fn the_shell_knows_a_new_size() {
    let mut fixture = Fixture::new();
    let id = fixture.open(plain());
    let session = fixture.get(&id);
    wait_for(session, "shell", is_running);
    session.resize(TerminalSize::new(67, 20));
    let ask = if cfg!(windows) {
        "mode con\r"
    } else {
        "stty size\r"
    };
    type_text(session, ask);
    wait_screen(session, "67", 1);
}

#[test]
fn nothing_is_suggested_or_remembered() {
    let mut fixture = Fixture::new();
    let id = fixture.open(plain());
    let session = fixture.get(&id);
    wait_for(session, "shell", is_running);
    // Only what is typed at a prompt could be taken for a command.
    let prompt = if cfg!(windows) { ">" } else { "$" };
    let at_prompt = |session: &Session| {
        let shown = screen(session);
        let shown = shown.trim_end();
        shown.ends_with(prompt) || shown.ends_with('#')
    };
    wait_for(session, "prompt", at_prompt);
    // Enter is a key of its own, as when somebody types.
    type_text(session, "echo special-word");
    wait_screen(session, "special-word", 1);
    type_text(session, "\r");
    wait_screen(session, "special-word", 2);
    wait_for(session, "prompt", at_prompt);
    type_text(session, "ec");
    wait_for(session, "echo", |session| {
        screen(session).trim_end().ends_with("ec")
    });
    assert_eq!(session.line_hint(), LineHint::default());
    assert!(!session.take_suggestion(Take::All));
    let dir = fixture.dir.path().join("commands");
    drop(fixture.manager);
    assert!(!dir.exists());
}

#[test]
fn a_shell_at_rest_wakes_nobody() {
    let calls = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&calls);
    let mut fixture = Fixture::with_wake(Arc::new(move || {
        counter.fetch_add(1, Ordering::Relaxed);
    }));
    let id = fixture.open(plain());
    let session = fixture.get(&id);
    wait_for(session, "shell", is_running);
    type_text(session, "echo first-word\r");
    wait_screen(session, "first-word", 2);
    std::thread::sleep(Duration::from_millis(700));
    let before = calls.load(Ordering::Relaxed);
    std::thread::sleep(Duration::from_secs(1));
    assert_eq!(calls.load(Ordering::Relaxed), before);
}

#[test]
fn a_shell_that_does_not_start_says_why() {
    let mut fixture = Fixture::new();
    let nowhere = if cfg!(windows) {
        r"C:\no such folder\shell.exe"
    } else {
        "/no such folder/shell"
    };
    let id = fixture.open(LocalShell::running(nowhere, &[]));
    let session = fixture.get(&id);
    wait_for(session, "failure", |session| {
        matches!(
            session.state(),
            SessionState::Closed(CloseReason::NotStarted(_))
        )
    });
    assert_eq!(session.shells(), 0);
}

#[test]
fn a_local_session_never_becomes_one_with_a_server() {
    let mut fixture = Fixture::new();
    let id = fixture.open(plain());
    let session = fixture.get(&id);
    wait_for(session, "shell", is_running);
    // Not while it runs, and not after the end.
    session.open_again();
    assert_eq!(session.shells(), 1);
    type_text(session, "exit 0\r");
    let is_over = |session: &Session| matches!(session.state(), SessionState::Closed(_));
    wait_for(session, "end", is_over);
    let credentials = Credentials::Password("x".into());
    let request = ConnectRequest::new("192.0.2.1", 22, "me", credentials).unwrap();
    session.connect_again(request);
    assert!(is_over(session));
}
