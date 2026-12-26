//! Terminals on this computer in the app.
//!
//! Two of these tests start a real shell. Nothing is typed into it, because that would
//! end up in the history of the developer.

use std::time::{Duration, Instant};

use cairn_core::keymap::Platform;
use eframe::egui::{Event, Key, Modifiers, Role};
use egui_kittest::kittest::Queryable as _;

use super::session::{App, attach, type_key};
use super::{CTRL, config_dir, start};
use crate::session::Phase;
use crate::session::fake::FakeSession;
use crate::tabs::Tab;

fn names(harness: &App) -> Vec<String> {
    harness.state().tabs.iter().map(Tab::name).collect()
}

fn has_button(harness: &App, label: &str) -> bool {
    harness
        .query_by_role_and_label(Role::Button, label)
        .is_some()
}

fn local(phase: Phase) -> (App, std::sync::Arc<FakeSession>, tempfile::TempDir) {
    let dir = config_dir();
    let mut harness = start(dir.path(), Platform::Windows);
    let fake = std::sync::Arc::new(FakeSession::new(phase));
    harness
        .state_mut()
        .attach_local(std::sync::Arc::clone(&fake));
    harness.run();
    harness.step();
    (harness, fake, dir)
}

#[test]
fn the_button_opens_a_shell_in_a_new_tab_each_time() {
    let dir = config_dir();
    let mut harness = start(dir.path(), Platform::Windows);
    for expected in [
        &["Local terminal"][..],
        &["Local terminal", "Local terminal (2)"],
    ] {
        harness
            .get_by_role_and_label(Role::Button, "Local terminal")
            .click();
        harness.step();
        harness.step();
        assert_eq!(names(&harness), expected);
        let end = Instant::now() + Duration::from_secs(20);
        loop {
            harness.step();
            let phase = harness.state().shown_tab().unwrap().session.phase.clone();
            if phase == Phase::Connected {
                break;
            }
            assert_eq!(phase, Phase::Connecting);
            assert!(Instant::now() < end, "it never starts");
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

#[test]
fn holding_the_keys_opens_one() {
    for (platform, held) in [
        (Platform::Windows, CTRL | Modifiers::SHIFT),
        (Platform::Linux, CTRL | Modifiers::SHIFT),
        (Platform::MacOs, Modifiers::MAC_CMD | Modifiers::SHIFT),
    ] {
        let dir = config_dir();
        let mut harness = start(dir.path(), platform);
        for repeat in [false, true, true] {
            harness.input_mut().events.push(Event::Key {
                key: Key::N,
                physical_key: None,
                pressed: true,
                repeat,
                modifiers: held,
            });
            harness.step();
        }
        assert_eq!(names(&harness), ["Local terminal"], "{platform:?}");
    }
}

#[test]
fn it_has_no_files_and_closes() {
    let (mut harness, fake, _dir) = local(Phase::Connected);
    assert!(has_button(&harness, "Close"));
    assert!(!has_button(&harness, "Disconnect"));
    assert!(!has_button(&harness, "Files"));
    type_key(&mut harness, CTRL | Modifiers::SHIFT, Key::F, "");
    harness.run();
    assert!(!harness.state().shown_tab().unwrap().files.open);
    assert_eq!(fake.take_sent(), b"");

    harness.get_by_role_and_label(Role::Button, "Close").click();
    harness.run();
    assert!(harness.state().tabs.is_empty());
}

#[test]
fn it_can_be_opened_again() {
    let (mut harness, fake, _dir) = local(Phase::Over("The shell ended.".to_owned()));
    harness.get_by_label("The shell ended.");
    assert!(!has_button(&harness, "Connect again"));
    harness
        .get_by_role_and_label(Role::Button, "Open again")
        .click();
    harness.run();
    assert_eq!(fake.take_wishes(), ["open again"]);
}

#[test]
fn a_shell_that_does_not_start_can_be_tried_again() {
    let (mut harness, fake, _dir) = local(Phase::Failed("No shell.".to_owned()));
    harness.get_by_label("No shell.");
    harness
        .get_by_role_and_label(Role::Button, "Try again")
        .click();
    harness.run();
    assert_eq!(fake.take_wishes(), ["open again"]);
}

#[test]
fn what_is_typed_reaches_only_the_tab_on_screen() {
    let (mut harness, on_this_computer, _dir) = local(Phase::Connected);
    type_key(&mut harness, Modifiers::NONE, Key::A, "a");
    let server = attach(&mut harness, Phase::Connected);
    harness.run();
    harness.step();
    type_key(&mut harness, Modifiers::NONE, Key::B, "b");
    assert_eq!(on_this_computer.take_sent(), b"a");
    assert_eq!(server.take_sent(), b"b");
}
