use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use super::{CloseReason, SessionState, Shared, TerminalOptions};
use crate::secrets::{MemoryStore, Vault};
use crate::suggest::{Commands, Guide};
use crate::terminal::{Palette, TerminalSize};
use crate::theme::Theme;

/// What a session shares, and how often it called the front end.
fn shared() -> (Shared, Arc<AtomicUsize>) {
    let calls = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&calls);
    let options = TerminalOptions {
        size: TerminalSize::default(),
        scrollback: 100,
        palette: Palette::from(&Theme::dark().unwrap().color.terminal),
    };
    let wake = Arc::new(move || {
        counter.fetch_add(1, Ordering::Relaxed);
    });
    let vault = Arc::new(Vault::new(Arc::new(MemoryStore::default())));
    let commands = Arc::new(Commands::new(None, vault));
    let guide = Guide::new(commands.of(None).0);
    (Shared::new(options, wake, commands, guide), calls)
}

/// The number of calls since the last time.
fn take(calls: &AtomicUsize) -> usize {
    calls.swap(0, Ordering::Relaxed)
}

#[test]
fn all_output_of_a_shown_session_wakes() {
    let (shared, calls) = shared();
    for _ in 0..3 {
        shared.output_arrived();
    }
    assert_eq!(take(&calls), 3);
    assert!(!shared.status().unseen_output);
}

#[test]
fn output_of_a_hidden_session_wakes_once_until_it_is_shown() {
    let (shared, calls) = shared();
    for _ in 0..2 {
        shared.set_shown(false);
        assert!(!shared.status().unseen_output);
        for _ in 0..3 {
            shared.output_arrived();
            // A front end may say so in every frame.
            shared.set_shown(false);
        }
        assert_eq!(take(&calls), 1);
        assert!(shared.status().unseen_output);

        shared.set_shown(true);
        assert!(!shared.status().unseen_output);
        shared.output_arrived();
        shared.output_arrived();
        assert_eq!(take(&calls), 2);
    }
}

#[test]
fn a_hidden_session_always_wakes_for_a_new_state() {
    let (shared, calls) = shared();
    shared.set_shown(false);
    shared.output_arrived();
    take(&calls);

    shared.set_state(SessionState::LoggingIn);
    shared.set_state(SessionState::Connected);
    shared.set_state(SessionState::Closed(CloseReason::ByUser));
    assert_eq!(take(&calls), 3);
}
