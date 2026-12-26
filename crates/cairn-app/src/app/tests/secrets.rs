//! The password dialog, with questions for a stand-in session.

use std::sync::Arc;

use cairn_core::keymap::Platform;
use cairn_core::secrets::{SecretError, SecretKind};
use cairn_core::session::{AskReason, CloseReason, SecretQuestion, SessionState};
use cairn_core::ssh::ConnectError;
use eframe::egui::{self, Event, Key, Modifiers, Role, ViewportCommand, text_edit::TextEditState};
use egui_kittest::kittest::{NodeT as _, Queryable as _};

use super::hosts::{Setup, attach_saved, button, click_button, setup};
use super::session::{App, attach, key_event, paste};
use super::{CTRL, WINDOW, config_dir, press, shows_heading, start};
use crate::app::secret_field;
use crate::session::Phase;
use crate::session::fake::FakeSession;

const TITLE: &str = "Password for me@example.org";
const SAVE: &str = "Save in the keychain";
const REJECTED: &str = "That password was not accepted.";

fn question(reason: AskReason, was_saved: bool, unavailable: bool) -> Phase {
    let unavailable = unavailable.then(|| SecretError::Unavailable {
        reason: "locked".to_owned(),
    });
    let question = SecretQuestion::new(SecretKind::Password, None, reason, was_saved, unavailable);
    Phase::AskSecret(Arc::new(question))
}

fn first_question() -> Phase {
    question(AskReason::NotSaved, false, false)
}

/// An app with the dialog for `phase` open.
fn asking(phase: Phase) -> (App, Arc<FakeSession>, tempfile::TempDir) {
    let dir = config_dir();
    let mut harness = start(dir.path(), Platform::Windows);
    let fake = attach(&mut harness, phase);
    harness.run();
    (harness, fake, dir)
}

fn field<'a>(harness: &'a App) -> egui_kittest::Node<'a> {
    harness.get_by_role(Role::PasswordInput)
}

fn type_secret(harness: &mut App) {
    field(harness).type_text("sesame");
    harness.run();
}

fn can_log_in(harness: &App) -> bool {
    !button(harness, "Log in").accesskit_node().is_disabled()
}

fn save_ticked(harness: &App) -> bool {
    harness
        .get_by_role_and_label(Role::CheckBox, SAVE)
        .accesskit_node()
        .toggled()
        == Some(egui::accesskit::Toggled::True)
}

/// Nothing of what was typed is left, in the app or in egui's memory.
fn assert_wiped(harness: &App) {
    let app = harness.state();
    assert!(
        app.dialog
            .as_ref()
            .is_none_or(|dialog| dialog.text.is_empty())
    );
    for number in 1..=app.dialogs_opened {
        let id = secret_field(number);
        if harness.query_by_role(Role::PasswordInput).is_none() {
            assert!(TextEditState::load(&harness.ctx, id).is_none(), "{number}");
        }
    }
}

#[test]
fn the_field_has_the_focus_and_logging_in_needs_text() {
    let (mut harness, fake, _dir) = asking(first_question());
    assert!(shows_heading(&harness, TITLE));
    assert!(field(&harness).is_focused());
    assert!(!can_log_in(&harness));
    assert!(!save_ticked(&harness));
    assert!(harness.query_by_label(REJECTED).is_none());

    // Enter in the empty field does nothing, and the focus stays.
    press(&mut harness, Modifiers::NONE, Key::Enter);
    assert!(fake.secret_answers().is_empty());
    assert!(field(&harness).is_focused());

    type_secret(&mut harness);
    assert!(can_log_in(&harness));
    assert!(harness.query_by_label_contains("sesame").is_none());
    press(&mut harness, Modifiers::NONE, Key::Enter);

    assert_eq!(fake.secret_answers(), [Some(false)]);
    assert!(!shows_heading(&harness, TITLE));
    assert_wiped(&harness);
}

/// After a lost connection the old terminal is still there behind the question.
#[test]
fn a_password_can_be_pasted_with_a_terminal_behind_it() {
    let (mut harness, fake, _dir) = asking(Phase::Connected);
    fake.set_phase(first_question());
    harness.run();
    harness.get_by_role_and_label(Role::Terminal, "Terminal");
    assert!(field(&harness).is_focused());

    press(&mut harness, CTRL, Key::V);
    paste(&mut harness, "sesame");
    assert!(can_log_in(&harness));
    assert_eq!(fake.take_sent(), b"");
    press(&mut harness, Modifiers::NONE, Key::Enter);
    assert_eq!(fake.secret_answers(), [Some(false)]);
    assert_wiped(&harness);
}

/// A paste that was asked for in the shell arrives a frame later.
#[test]
fn a_paste_for_the_shell_does_not_end_up_in_the_question() {
    let (mut harness, fake, _dir) = asking(Phase::Connected);
    harness.step();
    press(&mut harness, CTRL, Key::V);
    assert!(super::session::requests_paste(&harness) || harness.state().paste_target.is_some());
    fake.set_phase(first_question());
    harness.run();
    paste(&mut harness, "for the shell");
    assert!(!can_log_in(&harness));
    assert_eq!(fake.take_sent(), b"");

    // What is pasted next is for the question.
    press(&mut harness, CTRL, Key::V);
    paste(&mut harness, "sesame");
    assert!(can_log_in(&harness));
}

#[test]
fn the_box_decides_whether_it_is_saved() {
    let (mut harness, fake, _dir) = asking(question(AskReason::Rejected, true, false));
    harness.get_by_label(REJECTED);
    assert!(save_ticked(&harness));
    type_secret(&mut harness);
    click_button(&mut harness, "Log in");
    assert_eq!(fake.secret_answers(), [Some(true)]);
    assert_wiped(&harness);

    let (mut harness, fake, _dir) = asking(first_question());
    harness.get_by_role_and_label(Role::CheckBox, SAVE).click();
    harness.run();
    type_secret(&mut harness);
    click_button(&mut harness, "Log in");
    assert_eq!(fake.secret_answers(), [Some(true)]);
}

#[test]
fn without_a_keychain_there_is_no_box() {
    let (mut harness, fake, _dir) = asking(question(AskReason::NotSaved, false, true));
    assert!(harness.query_by_label(SAVE).is_none());
    harness.get_by_label("It cannot be saved: the keychain is not available: locked.");

    type_secret(&mut harness);
    press(&mut harness, Modifiers::NONE, Key::Enter);

    assert_eq!(fake.secret_answers(), [Some(false)]);
}

#[test]
fn a_passphrase_names_the_key() {
    let question = SecretQuestion::new(
        SecretKind::Passphrase,
        Some("keys/id_ed25519".into()),
        AskReason::Rejected,
        false,
        None,
    );
    let (harness, _fake, _dir) = asking(Phase::AskSecret(Arc::new(question)));

    assert!(shows_heading(&harness, "Passphrase for the key"));
    harness.get_by_label_contains("keys/id_ed25519");
    harness.get_by_label("That passphrase does not fit the key.");
    assert!(field(&harness).is_focused());
}

#[test]
fn escape_and_cancel_refuse() {
    for escape in [false, true] {
        let (mut harness, fake, _dir) = asking(first_question());
        type_secret(&mut harness);

        if escape {
            press(&mut harness, Modifiers::NONE, Key::Escape);
        } else {
            click_button(&mut harness, "Cancel");
        }

        assert_eq!(fake.secret_answers(), [None]);
        assert_wiped(&harness);
    }
}

#[test]
fn the_end_of_the_session_wipes_what_was_typed() {
    for phase in [Phase::Failed("Gone.".to_owned()), Phase::ByUser] {
        let (mut harness, fake, _dir) = asking(first_question());
        type_secret(&mut harness);

        fake.set_phase(phase);
        harness.run();

        assert!(!shows_heading(&harness, TITLE));
        assert!(fake.secret_answers().is_empty());
        assert_wiped(&harness);
    }
}

#[test]
fn a_rejected_secret_is_asked_again_in_an_empty_field() {
    let (mut harness, fake, _dir) = asking(first_question());
    type_secret(&mut harness);
    // The next question replaces the first without a frame in between.
    fake.set_phase(question(AskReason::Rejected, false, false));
    harness.run();

    harness.get_by_label(REJECTED);
    assert!(!can_log_in(&harness));
    assert!(field(&harness).is_focused());
    assert_eq!(field(&harness).value().unwrap_or_default(), "");
    assert_wiped(&harness);
    assert!(TextEditState::load(&harness.ctx, secret_field(1)).is_none());
}

#[test]
fn a_key_from_before_the_dialog_does_not_submit() {
    let dir = config_dir();
    let mut harness = start(dir.path(), Platform::Windows);
    let fake = attach(&mut harness, first_question());
    // In the very frame in which the dialog opens.
    for key in [Key::Enter, Key::Escape] {
        harness
            .input_mut()
            .events
            .push(key_event(Modifiers::NONE, key, true));
    }
    harness.step();
    harness.run();

    assert!(shows_heading(&harness, TITLE));
    assert!(fake.secret_answers().is_empty());

    // Still held: egui sees the further presses as repeats.
    type_secret(&mut harness);
    harness
        .input_mut()
        .events
        .push(key_event(Modifiers::NONE, Key::Enter, true));
    harness.step();
    assert!(fake.secret_answers().is_empty());
}

#[test]
fn keys_of_the_app_do_nothing_and_pasting_works() {
    let (mut harness, fake, _dir) = asking(first_question());

    press(&mut harness, CTRL, Key::Comma);
    assert!(!shows_heading(&harness, "Settings"));

    harness
        .input_mut()
        .events
        .push(key_event(CTRL, Key::V, true));
    harness.step();
    let requested = harness
        .output()
        .viewport_output
        .values()
        .flat_map(|viewport| &viewport.commands)
        .any(|command| *command == ViewportCommand::RequestPaste);
    assert!(requested);

    paste(&mut harness, "sesame");
    assert!(can_log_in(&harness));
    harness.input_mut().events.push(Event::Copy);
    harness.step();
    assert!(
        harness.output().platform_output.commands.is_empty(),
        "a password cannot be copied"
    );
    assert!(fake.secret_answers().is_empty());
}

#[test]
fn a_secret_that_could_not_be_saved_is_reported() {
    let mut setup: Setup = setup(WINDOW, |dir| vec![super::hosts::key_host(dir, "Web")]);
    let host = setup.hosts[0].clone();
    attach_saved(&mut setup.harness, &host, Phase::Connected);
    let harness = &mut setup.harness;
    let fake = Arc::new(FakeSession::new(Phase::Connected));
    fake.fail_to_save(SecretError::TooLong);
    harness.state_mut().attach(fake);
    harness.run();

    harness.get_by_label("The password for me@example.org was not saved: the keychain cannot hold secrets this long.");
    assert!(harness.query_by_label("Disconnect").is_some());
}

#[test]
fn a_canceled_login_is_not_an_error() {
    let canceled = SessionState::Closed(CloseReason::Failed(Arc::new(ConnectError::LoginCanceled)));
    assert_eq!(Phase::from(canceled), Phase::ByUser);

    let (mut harness, fake, _dir) = asking(first_question());
    fake.set_phase(Phase::ByUser);
    harness.run();

    assert!(shows_heading(&harness, "Hosts"));
    harness.get_by_label("No saved hosts yet.");
    assert!(harness.query_by_label("Dismiss").is_none());
}
