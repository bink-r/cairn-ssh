//! A tab whose connection was lost or whose shell ended, and the way back.

use std::sync::Arc;
use std::time::{Duration, Instant};

use cairn_core::hosts::{HostDetails, HostLogin};
use cairn_core::keymap::Platform;
use eframe::egui::{Key, Modifiers, Role};
use egui_kittest::kittest::{NodeT as _, Queryable as _};

use super::hosts::{Setup, attach_saved, password_host, setup};
use super::session::{App, attach, paste, terminal_focused, type_into};
use super::{config_dir, press, shows_heading, start};
use crate::app::Screen;
use crate::screens::connect::ConnectForm;
use crate::session::Phase;
use crate::session::fake::FakeSession;

const LARGE: [f32; 2] = [1100.0, 720.0];

fn waiting(seconds: u64) -> Phase {
    Phase::Waiting {
        reason: "Connection lost: the server did not answer in time.".into(),
        until: Instant::now() + Duration::from_secs(seconds),
    }
}

/// A saved host with a shell that has printed something.
fn saved_shell() -> (Setup, Arc<FakeSession>) {
    let mut setup = setup(LARGE, |_| vec![password_host("Alpha", "server.invalid")]);
    let host = setup.hosts[0].clone();
    let fake = attach_saved(&mut setup.harness, &host, Phase::Connected);
    let app = setup.harness.state_mut();
    let id = app.shown_tab().unwrap().id();
    app.tabs.get_mut(id).unwrap().session.host = "server.invalid".into();
    fake.output(b"some text");
    setup.harness.run();
    (setup, fake)
}

fn set(harness: &mut App, fake: &FakeSession, phase: Phase) {
    fake.set_phase(phase);
    // A countdown asks for frames as long as it runs.
    harness.run_steps(4);
}

fn shows_text(harness: &App) -> bool {
    let terminal = harness.query_by_role_and_label(Role::Terminal, "Terminal");
    terminal.is_some_and(|node| node.value().unwrap().contains("some text"))
}

fn has_button(harness: &App, label: &str) -> bool {
    harness
        .query_by_role_and_label(Role::Button, label)
        .is_some()
}

fn click(harness: &mut App, label: &str) {
    harness.get_by_role_and_label(Role::Button, label).click();
    harness.run_steps(4);
}

#[test]
fn a_lost_connection_counts_down_and_keeps_the_text() {
    let (mut setup, fake) = saved_shell();
    let harness = &mut setup.harness;
    set(harness, &fake, waiting(10));
    harness.get_by_label(
        "Connection lost: the server did not answer in time. Connecting again in 10 s.",
    );
    assert!(shows_text(harness));
    assert!(!has_button(harness, "Disconnect") && !has_button(harness, "Close"));
    let tab = harness.get_by_role_and_label(Role::Tab, "Alpha");
    let description = tab.accesskit_node().description();
    assert_eq!(description.as_deref(), Some("connecting"));
    click(harness, "Connect now");
    click(harness, "Stop");
    assert_eq!(fake.take_wishes(), ["now", "stop"]);

    // Never less than a second, also when it is late.
    set(harness, &fake, waiting(0));
    assert!(harness.query_by_label_contains("in 1 s.").is_some());

    for phase in [Phase::Connecting, Phase::LoggingIn] {
        set(harness, &fake, phase);
        harness.get_by_label("Connecting to server.invalid again\u{2026}");
        assert!(shows_text(harness));
        click(harness, "Stop");
        assert_eq!(fake.take_wishes(), ["stop"]);
    }

    set(harness, &fake, Phase::Connected);
    assert!(shows_text(harness) && has_button(harness, "Disconnect"));
    assert!(terminal_focused(harness));
}

#[test]
fn a_saved_host_connects_again_in_the_same_tab() {
    let (mut setup, fake) = saved_shell();
    let harness = &mut setup.harness;
    set(harness, &fake, Phase::Over("The shell ended.".into()));
    click(harness, "Connect again");
    assert_eq!(fake.take_wishes(), ["again me@server.invalid"]);
    assert!(shows_text(harness));
    assert_eq!(harness.state().tabs.iter().count(), 1);

    // Another address does not go below the text of this one.
    set(harness, &fake, Phase::Over("The shell ended.".into()));
    let id = setup.hosts[0].id().clone();
    let key_file = setup.dir.path().join("no-such-key");
    let login = HostLogin::Key { path: key_file };
    let details = HostDetails::new("Alpha", "other.invalid", 22, "me", login).unwrap();
    let harness = &mut setup.harness;
    harness
        .state_mut()
        .saved
        .hosts
        .update(&id, details)
        .unwrap();
    click(harness, "Connect again");
    assert_eq!(fake.take_wishes(), [""; 0]);
    let tab = harness.state().shown_tab().unwrap();
    assert_eq!(tab.session.host, "other.invalid");
    assert_eq!(harness.state().tabs.iter().count(), 1);
}

#[test]
fn a_deleted_host_cannot_connect_again() {
    let (mut setup, fake) = saved_shell();
    let id = setup.hosts[0].id().clone();
    let harness = &mut setup.harness;
    harness.state_mut().saved.hosts.remove(&id).unwrap();
    set(harness, &fake, Phase::Over("The shell ended.".into()));
    assert!(has_button(harness, "Close") && !has_button(harness, "Connect again"));
}

#[test]
fn an_unsaved_host_needs_its_password_again() {
    let dir = config_dir();
    let mut harness = start(dir.path(), Platform::Windows);
    harness.set_size(LARGE.into());
    let fake = attach(&mut harness, Phase::Connected);
    let tab = harness.state().shown_tab().unwrap().id();
    fake.output(b"some text");
    set(&mut harness, &fake, Phase::Over("The shell ended.".into()));
    // Without what was typed there is nothing to start from.
    assert!(!has_button(&harness, "Connect again"));
    let app = harness.state_mut();
    app.tabs.get_mut(tab).unwrap().form = Some(ConnectForm::default());
    harness.run();

    for (host, is_same) in [("example.org", true), ("other.invalid", false)] {
        set(&mut harness, &fake, Phase::Over("The shell ended.".into()));
        click(&mut harness, "Connect again");
        assert!(shows_heading(&harness, "Connect"));
        assert!(!harness.state().form.holds_secrets());
        if is_same {
            type_into(&mut harness, "User name", "me");
        }
        type_into(&mut harness, "Host", host);
        harness.get_by_role(Role::PasswordInput).click();
        harness.run();
        harness.get_by_role(Role::PasswordInput).type_text("secret");
        harness.run();
        harness
            .get_by_role_and_label(Role::Button, "Connect")
            .click();
        harness.step();
        assert!(!harness.state().form.holds_secrets());
        let shown = harness.state().screen;
        assert_eq!(shown == Screen::Tab(tab), is_same);
        let wishes = fake.take_wishes();
        assert_eq!(wishes.len(), usize::from(is_same), "{wishes:?}");
    }
    assert_eq!(harness.state().tabs.iter().count(), 2);
}

/// What was meant for one shell never reaches the next.
#[test]
fn a_paste_and_a_deletion_do_not_survive_the_shell() {
    let (mut setup, fake) = saved_shell();
    let harness = &mut setup.harness;
    paste(harness, "one\ntwo\n");
    assert!(harness.state().dialog.is_some());
    let tab = harness.state().shown_tab().unwrap();
    let token = Arc::clone(&tab.files.token);

    // So short that no frame sees it.
    fake.set_phase(Phase::Connecting);
    fake.set_phase(Phase::Connected);
    harness.run_steps(4);
    assert!(harness.state().dialog.is_none());
    let tab = harness.state().shown_tab().unwrap();
    assert!(tab.pending_paste.is_none());
    assert!(!Arc::ptr_eq(&token, &tab.files.token));
    press(harness, Modifiers::NONE, Key::Enter);
    assert_eq!(fake.take_sent(), b"\r");

    paste(harness, "one\ntwo\n");
    set(harness, &fake, waiting(10));
    assert!(harness.state().dialog.is_none());
}
