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

/// All text, from the oldest line to the newest.
#[cfg(windows)]
fn everything(session: &Session) -> Vec<String> {
    let mut lines = Vec::new();
    let mut snapshot = Snapshot::default();
    let mut terminal = session.terminal();
    terminal.scroll(Scroll::Top);
    terminal.snapshot(&mut snapshot);
    for back in (0..=snapshot.scrolled_lines()).rev() {
        terminal.snapshot(&mut snapshot);
        let rows = if back == 0 { usize::MAX } else { 1 };
        for cells in snapshot.rows().take(rows) {
            let row: String = cells.iter().map(|cell| cell.character).collect();
            lines.push(row.trim_end().to_owned());
        }
        terminal.scroll(Scroll::Lines(-1));
    }
    while lines.last().is_some_and(String::is_empty) {
        lines.pop();
    }
    lines
}

/// Waits until the console has drawn everything for the last size.
#[cfg(windows)]
fn settle(session: &Session) {
    std::thread::sleep(Duration::from_millis(500));
    assert!(is_running(session));
}

#[cfg(windows)]
#[test]
fn text_survives_other_sizes_of_the_window() {
    let mut fixture = Fixture::new();
    let system = std::env::var("SystemRoot").unwrap();
    let long = "x".repeat(60);
    let count = format!("prompt $G&for /l %i in (1,1,40) do @echo line-%i-{long}-end");
    let shell = LocalShell::running(
        &format!(r"{system}\System32\cmd.exe"),
        &["/d", "/k", &count],
    );
    let id = fixture.open(shell);
    let session = fixture.get(&id);
    wait_for(session, "prompt", |session| {
        screen(session).trim_end().ends_with('>')
    });
    settle(session);
    let before = everything(session);
    let view = screen(session);
    assert_eq!(
        before.iter().filter(|line| line.ends_with("-end")).count(),
        40
    );

    // Lower and back, in one go and as when dragging the edge.
    for step in [&[9][..], &[20, 15, 11, 8, 6, 9, 14, 19]] {
        for rows in step {
            session.resize(TerminalSize::new(80, *rows));
            std::thread::sleep(Duration::from_millis(16));
        }
        settle(session);
        assert!(screen(session).trim_end().ends_with('>'));
        session.resize(TerminalSize::new(80, 24));
        settle(session);
        assert_eq!(everything(session), before);
        assert_eq!(screen(session), view);
    }

    // Narrower and back. A line that was cut may stay in two parts.
    for (columns, rows) in [(50, 24), (80, 24), (43, 8), (100, 30), (80, 24)] {
        session.resize(TerminalSize::new(columns, rows));
        settle(session);
        let all = everything(session).concat();
        for number in 1..=40 {
            let line = format!("line-{number}-{long}-end");
            assert_eq!(all.matches(&line).count(), 1, "{line} at {columns}x{rows}");
        }
        assert!(screen(session).trim_end().ends_with('>'));
    }

    // The view follows new output, without the empty rows below the text.
    type_text(session, "echo first&echo second\r");
    wait_screen(session, "second", 2);
    settle(session);
    let shown = screen(session);
    let last = shown.lines().last().unwrap();
    assert_eq!(last, ">", "{shown}");
}
