//! The host key dialogs, with questions made by the core from temporary files.

use std::fs;
use std::io;
use std::path::PathBuf;
use std::sync::Arc;

use cairn_core::keymap::Platform;
use cairn_core::known_hosts::{Check, KnownHosts, KnownHostsError};
use cairn_core::secrets::MemoryStore;
use cairn_core::session::{CloseReason, HostKeyQuestion, SessionState, Trust};
use cairn_core::ssh::{ConnectError, HostKey};
use eframe::egui::{self, Key, Modifiers, OutputCommand, PointerButton, Role};
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT as _, Queryable as _};
use tempfile::TempDir;

use super::session::{App, attach, key_event, paste};
use super::{CTRL, CairnApp, WINDOW, press, shows_heading};
use crate::session::fake::FakeSession;
use crate::session::{Answer, Phase};

const UNKNOWN: &str = "Is this the right server?";
const CHANGED: &str = "The key of this server has changed";
const CHECKBOX: &str = "I have checked the new fingerprint";
const ONCE: &str = "Connect once";
const SAVE: &str = "Save and connect";
const REPLACE: &str = "Replace key and connect";
const SAVE_NEW: &str = "Save new key and connect";

const ONCE_ANSWER: Answer = Answer::Trust(Trust::Once);
const SAVE_ANSWER: Answer = Answer::Trust(Trust::Save);

/// The presented key, and after it six that can be saved.
const KEYS: [&str; 7] = [
    "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIC+S7fdprvVIijN/4LyvHc9+vZ0RbWWaJ73/q7Uk3Lu3",
    "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIBb40+H2h1c6wEhIAusWm3+gz248NLcfmHeS2x0NSpdT",
    "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIBlIx2JP5dP1rJAC8RO/GVYeUAOgPgAIPydpzAbEo7+l",
    "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIATbFkMlsKWK1npRRVGqZsXiFpgcAowRMOSbAppV+UiP",
    "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIJ/5S10s4FThd+eNeKvGuKq1nhMWm//pOotOStoVqGGK",
    "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIAjriR1D1zXiySH5gHbp9uXherlCJko1+lazuMthXbac",
    "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAILyWLG7aLTEB9R6XhdkskA4c4hdAzk9QHdtIyLhGSFNQ",
];

fn presented() -> HostKey {
    HostKey::from_openssh(KEYS[0]).unwrap()
}

/// Lines that save the first `count` other keys for `name`.
fn saved(name: &str, count: usize) -> String {
    KEYS[1..=count]
        .iter()
        .map(|key| format!("{name} {key}\n"))
        .collect()
}

/// The app at its smallest, with time passing slowly enough to act within the
/// first half second of a dialog. The files live in its configuration directory.
struct Setup {
    harness: App,
    config: PathBuf,
    _dir: TempDir,
}

impl Setup {
    fn new() -> Self {
        Self::below("config")
    }

    /// With `below` as the configuration directory, for long paths.
    fn below(below: &str) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let config = dir.path().join(below);
        fs::create_dir_all(&config).unwrap();
        let app_config = config.clone();
        let harness = Harness::builder()
            .with_size(WINDOW)
            .with_step_dt(0.02)
            .build_eframe(move |cc| {
                CairnApp::new(
                    &cc.egui_ctx,
                    &app_config,
                    None,
                    Arc::new(MemoryStore::default()),
                    Platform::Windows,
                )
                .unwrap()
            });
        Self {
            harness,
            config,
            _dir: dir,
        }
    }

    /// The question the core asks with these files.
    fn question(
        &self,
        own: &str,
        openssh: &str,
        problem: Option<KnownHostsError>,
    ) -> Arc<HostKeyQuestion> {
        let own_path = self.config.join("known_hosts");
        let openssh_path = self.config.join("openssh_known_hosts");
        fs::write(&own_path, own).unwrap();
        fs::write(&openssh_path, openssh).unwrap();
        let files = KnownHosts::new(own_path, Some(openssh_path));
        let Check::Ask(doubt) = files.check("example.org", 22, &presented()).unwrap() else {
            panic!("not a question");
        };
        Arc::new(HostKeyQuestion::new(
            presented(),
            doubt,
            problem.map(Arc::new),
        ))
    }

    /// Puts the question on screen, in its first frame.
    fn show(&mut self, question: Arc<HostKeyQuestion>) -> Arc<FakeSession> {
        let fake = attach(&mut self.harness, Phase::Confirm(question));
        self.harness.step();
        fake
    }

    fn unknown(&mut self) -> Arc<FakeSession> {
        let question = self.question("", "", None);
        self.show(question)
    }

    fn changed(&mut self) -> Arc<FakeSession> {
        let question = self.question(&saved("example.org", 1), "", None);
        self.show(question)
    }
}

/// Lets more than half a second pass.
fn wait(harness: &mut App) {
    harness.run_steps(30);
}

/// The button of the dialog. The screen behind it has a "Cancel" button too,
/// higher up.
fn button<'a>(harness: &'a App, label: &'a str) -> egui_kittest::Node<'a> {
    harness
        .query_all_by_role_and_label(Role::Button, label)
        .max_by(|a, b| a.rect().bottom().total_cmp(&b.rect().bottom()))
        .unwrap()
}

fn has_button(harness: &App, label: &str) -> bool {
    harness
        .query_by_role_and_label(Role::Button, label)
        .is_some()
}

fn enabled(harness: &App, label: &str) -> bool {
    !button(harness, label).accesskit_node().is_disabled()
}

fn click_on(harness: &mut App, label: &str) {
    button(harness, label).click();
    harness.run();
}

fn tick(harness: &mut App) {
    harness
        .get_by_role_and_label(Role::CheckBox, CHECKBOX)
        .click();
    harness.run();
}

/// Presses Tab until the control has the focus.
fn tab_to(harness: &mut App, label: &str) {
    for _ in 0..8 {
        let focused = harness
            .query_all_by_label(label)
            .any(|node| node.is_focused());
        if focused {
            return;
        }
        press(harness, Modifiers::NONE, Key::Tab);
    }
    panic!("the keyboard does not reach {label}");
}

#[test]
fn both_questions_start_on_cancel() {
    for change in [false, true] {
        let mut setup = Setup::new();
        let fake = if change {
            setup.changed()
        } else {
            setup.unknown()
        };
        let harness = &mut setup.harness;
        harness.run();
        assert!(shows_heading(
            harness,
            if change { CHANGED } else { UNKNOWN }
        ));
        assert!(button(harness, "Cancel").is_focused());

        press(harness, Modifiers::NONE, Key::Enter);

        assert_eq!(fake.decisions(), [Answer::Cancel]);
    }
}

#[test]
fn escape_and_the_cancel_button_say_no() {
    for change in [false, true] {
        for escape in [false, true] {
            let mut setup = Setup::new();
            let fake = if change {
                setup.changed()
            } else {
                setup.unknown()
            };
            let harness = &mut setup.harness;
            harness.run();

            if escape {
                press(harness, Modifiers::NONE, Key::Escape);
            } else {
                // Cancelling needs no delay.
                click_on(harness, "Cancel");
            }

            assert_eq!(fake.decisions(), [Answer::Cancel]);
            assert!(!shows_heading(harness, UNKNOWN));
            assert!(!shows_heading(harness, CHANGED));
        }
    }
}

#[test]
fn clicking_outside_does_nothing() {
    let mut setup = Setup::new();
    let fake = setup.changed();
    let harness = &mut setup.harness;
    wait(harness);

    let corner = egui::pos2(2.0, 2.0);
    harness.hover_at(corner);
    harness.drag_at(corner);
    harness.drop_at(corner);
    harness.run();

    assert_eq!(fake.decisions(), []);
    assert!(shows_heading(harness, CHANGED));
}

#[test]
fn a_held_or_earlier_key_does_not_answer() {
    for change in [false, true] {
        for key in [Key::Enter, Key::Space, Key::Escape] {
            let mut setup = Setup::new();
            let question = if change {
                setup.question(&saved("example.org", 1), "", None)
            } else {
                setup.question("", "", None)
            };
            let fake = attach(&mut setup.harness, Phase::Confirm(question));
            // Pressed in the frame the question appears, then still held: the
            // window system repeats the press.
            for _ in 0..4 {
                let event = key_event(Modifiers::NONE, key, true);
                setup.harness.input_mut().events.push(event);
                setup.harness.step();
            }

            assert_eq!(fake.decisions(), [], "{key:?}");
        }
    }
}

#[test]
fn each_button_sends_its_answer_after_half_a_second() {
    for (change, label, answer) in [
        (false, ONCE, ONCE_ANSWER),
        (false, SAVE, SAVE_ANSWER),
        (true, REPLACE, SAVE_ANSWER),
    ] {
        let mut setup = Setup::new();
        let fake = if change {
            setup.changed()
        } else {
            setup.unknown()
        };
        let harness = &mut setup.harness;
        // Laid out, well within the half second.
        harness.run();
        if change {
            tick(harness);
        }

        // The second click of a double click.
        click_on(harness, label);
        assert_eq!(fake.decisions(), [], "{label}");
        assert!(
            enabled(harness, label),
            "it does not look disabled: {label}"
        );

        wait(harness);
        click_on(harness, label);
        assert_eq!(fake.decisions(), [answer], "{label}");
    }
}

#[test]
fn each_answer_can_be_given_by_keyboard() {
    for (change, label, answer) in [
        (false, ONCE, ONCE_ANSWER),
        (false, SAVE, SAVE_ANSWER),
        (true, REPLACE, SAVE_ANSWER),
    ] {
        let mut setup = Setup::new();
        let fake = if change {
            setup.changed()
        } else {
            setup.unknown()
        };
        let harness = &mut setup.harness;
        harness.run();

        tab_to(harness, "Copy fingerprint");
        if change {
            tab_to(harness, CHECKBOX);
            press(harness, Modifiers::NONE, Key::Space);
        }
        tab_to(harness, label);
        assert_eq!(fake.decisions(), []);
        press(harness, Modifiers::NONE, Key::Enter);

        assert_eq!(fake.decisions(), [answer], "{label}");
    }
}

#[test]
fn a_changed_key_needs_the_box_and_cannot_be_trusted_once() {
    let mut setup = Setup::new();
    let fake = setup.changed();
    let harness = &mut setup.harness;
    wait(harness);

    assert!(!has_button(harness, ONCE));
    assert!(!has_button(harness, SAVE));
    assert!(!enabled(harness, REPLACE));
    click_on(harness, REPLACE);
    assert_eq!(fake.decisions(), []);
    harness.get_by_role_and_label(Role::Heading, "Saved key");
    harness.get_by_role_and_label(Role::Heading, "New key");
    harness.get_by_label_contains("line 1 of ");
    harness.get_by_label(presented().fingerprint());
    harness.get_by_label(HostKey::from_openssh(KEYS[1]).unwrap().fingerprint());

    tick(harness);
    assert!(enabled(harness, REPLACE));
    tick(harness);
    assert!(!enabled(harness, REPLACE));
}

#[test]
fn a_question_asked_again_starts_over() {
    let mut setup = Setup::new();
    let fake = setup.changed();
    wait(&mut setup.harness);
    tick(&mut setup.harness);
    click_on(&mut setup.harness, REPLACE);
    assert_eq!(fake.decisions(), [SAVE_ANSWER]);

    let again = setup.question(
        &saved("example.org", 1),
        "",
        Some(KnownHostsError::Outdated),
    );
    fake.set_phase(Phase::Confirm(again));
    let harness = &mut setup.harness;
    harness.run();

    harness.get_by_label("The list of trusted servers has just changed. Please check again.");
    assert!(button(harness, "Cancel").is_focused());
    assert!(!enabled(harness, REPLACE));
}

#[test]
fn a_press_does_not_carry_over_to_another_question() {
    let mut setup = Setup::new();
    let fake = setup.unknown();
    wait(&mut setup.harness);
    let at = button(&setup.harness, SAVE).rect().center();
    setup.harness.hover_at(at);
    setup.harness.drag_at(at);
    setup.harness.step();

    let next = setup.question("", "", None);
    fake.set_phase(Phase::Confirm(next));
    wait(&mut setup.harness);
    setup.harness.event(egui::Event::PointerButton {
        pos: at,
        button: PointerButton::Primary,
        pressed: false,
        modifiers: Modifiers::NONE,
    });
    setup.harness.run();

    assert_eq!(fake.decisions(), []);
}

#[test]
fn a_key_for_a_pattern_cannot_be_replaced() {
    let mut setup = Setup::new();
    let question = setup.question(&saved("*.org", 1), "", None);
    let fake = setup.show(question);
    let harness = &mut setup.harness;
    wait(harness);

    let path = setup.config.join("known_hosts");
    harness.get_by_label(&format!(
        "The saved key applies to a pattern of names. Edit line 1 of {} to change it.",
        path.display()
    ));
    assert!(harness.query_by_role(Role::CheckBox).is_none());
    for label in [ONCE, SAVE, REPLACE, SAVE_NEW] {
        assert!(!has_button(harness, label), "{label}");
    }
    tab_to(harness, "Copy fingerprint");
    tab_to(harness, "Cancel");
    press(harness, Modifiers::NONE, Key::Enter);
    assert_eq!(fake.decisions(), [Answer::Cancel]);
}

#[test]
fn a_key_from_openssh_is_saved_and_not_replaced() {
    const NOTE: &str =
        "Cairn keeps the new key in its own list and does not change OpenSSH's file.";
    let mut setup = Setup::new();
    let question = setup.question("", &saved("example.org", 1), None);
    let fake = setup.show(question);
    let harness = &mut setup.harness;
    wait(harness);

    harness.get_by_label(NOTE);
    assert!(!has_button(harness, REPLACE));
    assert!(!enabled(harness, SAVE_NEW));
    tick(harness);
    click_on(harness, SAVE_NEW);
    assert_eq!(fake.decisions(), [SAVE_ANSWER]);

    // Not said about Cairn's own file.
    let mut setup = Setup::new();
    setup.changed();
    setup.harness.run();
    assert!(setup.harness.query_by_label(NOTE).is_none());
}

#[test]
fn what_could_not_be_read_or_saved_is_said() {
    let mut setup = Setup::new();
    let own = setup.config.join("known_hosts");
    let problem = KnownHostsError::Write {
        path: own.clone(),
        source: io::Error::other("the disk is full"),
    };
    let question = setup.question("nonsense\n", "nonsense\nnonsense\n", Some(problem));
    setup.show(question);
    let harness = &mut setup.harness;
    harness.run();

    harness.get_by_label(&format!(
        "The key was not saved: Cannot write the list of trusted servers {}: the disk is full.",
        own.display()
    ));
    harness.get_by_label(&format!("1 line of {} could not be read.", own.display()));
    let openssh = setup.config.join("openssh_known_hosts");
    harness.get_by_label(&format!(
        "2 lines of {} could not be read.",
        openssh.display()
    ));

    // A whole file: a directory cannot be read as one.
    let mut setup = Setup::new();
    let openssh = setup.config.join("directory");
    fs::create_dir(&openssh).unwrap();
    let files = KnownHosts::new(setup.config.join("known_hosts"), Some(openssh.clone()));
    let Check::Ask(doubt) = files.check("example.org", 22, &presented()).unwrap() else {
        panic!("not a question");
    };
    setup.show(Arc::new(HostKeyQuestion::new(presented(), doubt, None)));
    setup.harness.run();
    setup
        .harness
        .get_by_label_contains(&format!("{} could not be read: ", openssh.display()));
}

#[test]
fn the_fingerprint_can_be_copied() {
    let mut setup = Setup::new();
    setup.changed();
    let harness = &mut setup.harness;
    harness.run();
    tab_to(harness, "Copy fingerprint");

    let event = key_event(Modifiers::NONE, Key::Enter, true);
    harness.input_mut().events.push(event);
    harness.step();

    let copied = harness.output().platform_output.commands.iter().any(
        |command| matches!(command, OutputCommand::CopyText(text) if text == presented().fingerprint()),
    );
    assert!(copied);
}

#[test]
fn the_dialog_fits_the_smallest_window_with_long_paths_and_many_keys() {
    let long = "a-directory-with-a-rather-long-name".repeat(3);
    for openssh in [false, true] {
        let mut setup = Setup::below(&long);
        let lines = saved("example.org", 6);
        let question = if openssh {
            setup.question("nonsense\n", &lines, Some(KnownHostsError::Outdated))
        } else {
            setup.question(&lines, "nonsense\n", None)
        };
        setup.show(question);
        let harness = &mut setup.harness;
        harness.run();

        let agree = if openssh { SAVE_NEW } else { REPLACE };
        let [width, height] = WINDOW;
        let inside = |rect: egui::Rect| {
            rect.left() >= 0.0
                && rect.top() >= 0.0
                && rect.right() <= width
                && rect.bottom() <= height
        };
        assert!(inside(
            harness.get_by_role_and_label(Role::Heading, CHANGED).rect()
        ));
        assert!(inside(button(harness, "Cancel").rect()));
        assert!(inside(button(harness, agree).rect()));
        assert!(inside(
            harness
                .get_by_role_and_label(Role::CheckBox, CHECKBOX)
                .rect()
        ));
        // What the box is about cannot be out of sight when it is ticked.
        assert!(inside(
            harness.get_by_label(presented().fingerprint()).rect()
        ));
        assert!(inside(button(harness, "Copy fingerprint").rect()));
        for label in harness.query_all_by_role(Role::Label) {
            assert!(label.rect().right() <= width, "{label:?}");
        }

        // The text can be read without a mouse.
        let top = |harness: &App| {
            harness
                .get_by_role_and_label(Role::Heading, "Saved keys")
                .rect()
                .top()
        };
        let before = top(harness);
        press(harness, Modifiers::NONE, Key::PageDown);
        assert!(top(harness) < before);
        press(harness, Modifiers::NONE, Key::PageUp);
        assert_eq!(top(harness), before);
    }
}

#[test]
fn no_action_runs_while_the_question_is_open() {
    let mut setup = Setup::new();
    let fake = setup.unknown();
    let harness = &mut setup.harness;
    harness.run();

    press(harness, CTRL, Key::Comma);
    paste(harness, "x");

    assert!(!shows_heading(harness, "Settings"));
    assert_eq!(fake.take_sent(), b"");
    assert_eq!(fake.decisions(), []);
}

#[test]
fn refusals_and_errors_about_the_list_show_in_the_tab() {
    let path = PathBuf::from("known_hosts");
    for (error, text) in [
        (
            ConnectError::HostKeyRejected,
            "The host key was not accepted.",
        ),
        (
            ConnectError::HostKeyRevoked {
                path: path.clone(),
                line: 3,
            },
            "The host key of this server was revoked in line 3 of known_hosts. \
             Do not connect before the administrator of the server has explained it.",
        ),
        (
            ConnectError::KnownHosts(KnownHostsError::Busy { path }),
            "The list of trusted servers known_hosts is in use.",
        ),
    ] {
        let mut setup = Setup::new();
        let state = SessionState::Closed(CloseReason::Failed(Arc::new(error)));
        attach(&mut setup.harness, state.into());
        setup.harness.run();

        assert!(shows_heading(&setup.harness, "me@example.org"));
        setup.harness.get_by_label(text);
    }
}
