//! Saved hosts: the grid, the sidebar, the form, deleting, and connecting. The
//! secrets are kept in memory and the hosts file is in a temporary directory.
//! Hosts that are connected to have a key file that does not exist, so that
//! nothing is ever contacted.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Mutex};
use std::thread::sleep;
use std::time::{Duration, Instant};

use cairn_core::hosts::{HostDetails, HostLogin, HostProfile, HostStore};
use cairn_core::keymap::Platform;
use cairn_core::secrets::{MemoryStore, NoStore, SecretError, SecretId, SecretKind, SecretStore};
use cairn_core::ssh::SecretString;
use eframe::egui::{self, Key, Modifiers, PointerButton, Role, vec2};
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT as _, Queryable as _};
use tempfile::TempDir;

use super::session::{App, attach, open_form, type_into};
use super::{CairnApp, WINDOW, press, shows_heading};
use crate::picker::Picked;
use crate::session::Phase;
use crate::session::fake::FakeSession;
use crate::tabs::Tab;

pub(super) const LARGE: [f32; 2] = [1100.0, 720.0];
const SIDEBAR: f32 = 208.0;
const EMPTY: &str = "No saved hosts yet.";

pub(super) struct Setup {
    pub harness: App,
    pub secrets: Arc<MemoryStore>,
    pub hosts: Vec<HostProfile>,
    pub dir: TempDir,
}

/// A host whose key file does not exist: connecting to it fails at once,
/// without contacting anything.
pub(super) fn key_host(dir: &Path, name: &str) -> HostDetails {
    let login = HostLogin::Key {
        path: dir.join("no-such-key"),
    };
    HostDetails::new(name, "server.invalid", 22, "me", login).unwrap()
}

pub(super) fn password_host(name: &str, host: &str) -> HostDetails {
    HostDetails::new(name, host, 22, "me", HostLogin::Password).unwrap()
}

/// The app with the hosts that `make` returns already saved.
pub(super) fn setup(size: [f32; 2], make: impl FnOnce(&Path) -> Vec<HostDetails>) -> Setup {
    let dir = tempfile::tempdir().unwrap();
    let store = HostStore::new(dir.path().join("hosts.toml"));
    let hosts = make(dir.path())
        .into_iter()
        .map(|details| store.add(details).unwrap())
        .collect();
    let secrets = Arc::new(MemoryStore::default());
    let harness = start_with(dir.path(), size, secrets.clone());
    Setup {
        harness,
        secrets,
        hosts,
        dir,
    }
}

fn start_with(dir: &Path, size: [f32; 2], secrets: Arc<dyn SecretStore>) -> App {
    let dir = dir.to_owned();
    Harness::builder()
        .with_size(size)
        // Other threads may ask for a frame at any time, also while `run` waits
        // for the last one. The default leaves room for one such request at most.
        .with_max_steps(16)
        .build_eframe(move |cc| {
            CairnApp::new(&cc.egui_ctx, &dir, None, secrets, Platform::Windows).unwrap()
        })
}

pub(super) fn three(dir: &Path) -> Vec<HostDetails> {
    ["Alpha", "Beta", "Gamma"]
        .map(|name| key_host(dir, name))
        .into()
}

pub(super) fn many(count: usize) -> impl FnOnce(&Path) -> Vec<HostDetails> {
    move |dir| {
        (0..count)
            .map(|index| key_host(dir, &format!("Host {index:03}")))
            .collect()
    }
}

impl Setup {
    fn file(&self) -> String {
        fs::read_to_string(self.dir.path().join("hosts.toml")).unwrap_or_default()
    }

    fn save_secret(&self, index: usize) -> SecretId {
        let id = SecretId::of(&self.hosts[index]);
        self.secrets
            .write(&id, &SecretString::from("sesame".to_owned()))
            .unwrap();
        id
    }

    fn has_secret(&self, id: &SecretId) -> bool {
        self.secrets.read(id).unwrap().is_some()
    }
}

/// Steps until `done`, for what happens on other threads.
pub(super) fn wait_for(harness: &mut App, what: &str, done: impl Fn(&App) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(20);
    while !done(harness) {
        assert!(Instant::now() < deadline, "no {what}");
        sleep(Duration::from_millis(10));
        harness.step();
    }
    harness.run();
}

fn nodes<'a>(harness: &'a App, label: &'a str) -> Vec<egui_kittest::Node<'a>> {
    harness
        .query_all_by_role_and_label(Role::Button, label)
        .collect()
}

/// The card of a host, which is right of the sidebar.
fn card<'a>(harness: &'a App, label: &'a str) -> egui_kittest::Node<'a> {
    nodes(harness, label)
        .into_iter()
        .find(|node| node.rect().left() > SIDEBAR)
        .unwrap_or_else(|| panic!("no card {label}"))
}

fn has_card(harness: &App, label: &str) -> bool {
    nodes(harness, label)
        .iter()
        .any(|node| node.rect().left() > SIDEBAR)
}

fn side<'a>(harness: &'a App, label: &'a str) -> egui_kittest::Node<'a> {
    nodes(harness, label)
        .into_iter()
        .find(|node| node.rect().right() < SIDEBAR)
        .unwrap_or_else(|| panic!("no sidebar item {label}"))
}

fn focused(harness: &App, label: &str) -> bool {
    nodes(harness, label)
        .iter()
        .any(|node| node.is_focused() && node.rect().left() > SIDEBAR)
}

/// The lowest button with this label: the one of the dialog, or of the form.
pub(super) fn button<'a>(harness: &'a App, label: &'a str) -> egui_kittest::Node<'a> {
    nodes(harness, label)
        .into_iter()
        .max_by(|a, b| a.rect().bottom().total_cmp(&b.rect().bottom()))
        .unwrap_or_else(|| panic!("no button {label}"))
}

pub(super) fn click_button(harness: &mut App, label: &str) {
    button(harness, label).scroll_to_me();
    harness.run();
    button(harness, label).click();
    harness.run();
}

/// Clicks a button that opens a session, and stops before the answer is in.
fn click_and_step(harness: &mut App, label: &str) {
    button(harness, label).click();
    harness.step();
}

fn choose_key_login(harness: &mut App) {
    harness
        .get_by_role_and_label(Role::RadioButton, "Private key")
        .click();
    harness.run();
}

fn menu(harness: &mut App, host: &str, item: &str) {
    click_button(harness, &format!("More actions for {host}"));
    click_button(harness, item);
}

/// The host whose tab is on screen, whatever became of the connection.
pub(super) fn opened(harness: &App) -> Option<String> {
    let host = harness.state().shown_tab()?.session.saved.as_ref()?;
    Some(host.details().label())
}

/// A stand-in session with a saved host.
pub(super) fn attach_saved(
    harness: &mut App,
    host: &HostProfile,
    phase: Phase,
) -> Arc<FakeSession> {
    let fake = attach(harness, phase);
    let app = harness.state_mut();
    let id = app.shown_tab().unwrap().id();
    app.tabs.get_mut(id).unwrap().session.saved = Some(host.clone());
    harness.run();
    fake
}

#[test]
fn nothing_reaches_past_the_window_with_any_number_of_hosts() {
    for size in [LARGE, WINDOW] {
        for count in [0, 1, 200] {
            let setup = setup(size, many(count));
            let harness = &setup.harness;
            assert_eq!(harness.query_by_label(EMPTY).is_some(), count == 0);

            let mut cards = 0;
            for node in harness.query_all_by_role(Role::Button) {
                let rect = node.rect();
                assert!(rect.right() <= size[0], "{count} hosts: {rect:?}");
                let label = node.accesskit_node().label().unwrap_or_default();
                cards += usize::from(label.starts_with("More actions for "));
            }
            // Only the rows in view are laid out.
            match count {
                200 => assert!((4..60).contains(&cards), "{cards} cards"),
                _ => assert_eq!(cards, count),
            }
            assert!(
                button(harness, "Settings").rect().bottom() <= size[1],
                "Settings stays in reach"
            );
        }
    }
}

#[test]
fn the_number_of_columns_follows_the_width() {
    let columns = |size| {
        let setup = setup(size, many(12));
        let top = card(&setup.harness, "Host 000").rect().top();
        (0..4)
            .filter(|index| {
                let name = format!("Host {index:03}");
                card(&setup.harness, &name).rect().top() == top
            })
            .count()
    };
    assert_eq!(columns(WINDOW), 1);
    assert_eq!(columns(LARGE), 3);
}

#[test]
fn search_filters_by_name_host_and_user() {
    let mut setup = setup(LARGE, |dir| {
        let mut hosts = three(dir);
        hosts.push(password_host("", "mail.example"));
        hosts
    });
    let harness = &mut setup.harness;

    type_into(harness, "Search hosts", "ALPH");
    assert!(has_card(harness, "Alpha"));
    assert!(!has_card(harness, "Beta"));
    // The sidebar is not filtered.
    side(harness, "Beta");

    type_into(harness, "Search hosts", "mail.ex");
    assert!(has_card(harness, "me@mail.example"));
    assert!(!has_card(harness, "Alpha"));

    type_into(harness, "Search hosts", "nothing");
    harness.get_by_label("No saved host matches.");
}

#[test]
fn a_single_click_connects() {
    let mut setup = setup(LARGE, three);

    card(&setup.harness, "Beta").click();
    setup.harness.step();

    assert_eq!(opened(&setup.harness).as_deref(), Some("Beta"));
}

#[test]
fn the_keyboard_reaches_a_card_and_connects() {
    for key in [Key::Enter, Key::Space] {
        let mut setup = setup(WINDOW, three);
        let harness = &mut setup.harness;
        for _ in 0..20 {
            if focused(harness, "Alpha") {
                break;
            }
            press(harness, Modifiers::NONE, Key::Tab);
        }
        assert!(focused(harness, "Alpha"), "Tab reaches the first card");

        harness.key_press(key);
        harness.step();

        assert_eq!(opened(harness).as_deref(), Some("Alpha"));
    }
}

#[test]
fn arrows_home_and_end_move_through_the_grid() {
    // Three columns, and more rows than fit.
    let mut setup = setup(LARGE, many(200));
    let harness = &mut setup.harness;
    card(harness, "Host 000").focus();
    harness.run();

    for (key, expected) in [
        (Key::ArrowRight, "Host 001"),
        (Key::ArrowDown, "Host 004"),
        (Key::ArrowLeft, "Host 003"),
        (Key::ArrowUp, "Host 000"),
        (Key::ArrowUp, "Host 000"),
        (Key::ArrowLeft, "Host 000"),
        (Key::End, "Host 199"),
        // The row above the last one, which has two cards.
        (Key::ArrowUp, "Host 196"),
        (Key::ArrowRight, "Host 197"),
        (Key::ArrowDown, "Host 199"),
        (Key::ArrowDown, "Host 199"),
        (Key::Home, "Host 000"),
    ] {
        press(harness, Modifiers::NONE, key);
        assert!(focused(harness, expected), "{key:?} to {expected}");
        let rect = card(harness, expected).rect();
        assert!(rect.top() >= 0.0 && rect.bottom() <= LARGE[1], "{rect:?}");
    }
}

#[test]
fn tab_walks_past_the_rows_that_were_in_view() {
    let mut setup = setup(WINDOW, many(30));
    let harness = &mut setup.harness;
    card(harness, "Host 000").focus();
    harness.run();

    // Card, then its menu button, then the next card.
    for _ in 0..40 {
        press(harness, Modifiers::NONE, Key::Tab);
    }

    assert!(focused(harness, "Host 020"));
}

#[test]
fn the_menu_of_a_card_connects_edits_and_deletes() {
    let mut setup = setup(LARGE, three);
    let harness = &mut setup.harness;

    menu(harness, "Beta", "Edit");
    assert!(shows_heading(harness, "Edit host"));
    click_button(harness, "Cancel");

    menu(harness, "Gamma", "Delete");
    assert!(shows_heading(harness, "Delete Gamma?"));
    click_button(harness, "Cancel");

    click_button(harness, "More actions for Alpha");
    click_and_step(harness, "Connect");
    assert_eq!(opened(harness).as_deref(), Some("Alpha"));
}

#[test]
fn a_right_click_opens_the_same_menu() {
    let mut setup = setup(LARGE, three);
    let harness = &mut setup.harness;

    card(harness, "Beta").click_button(PointerButton::Secondary);
    harness.run();
    click_button(harness, "Edit");

    assert!(shows_heading(harness, "Edit host"));
    assert_eq!(opened(harness), None);
}

#[test]
fn the_buttons_of_the_form_stay_in_sight() {
    let mut setup = setup(WINDOW, |_| Vec::new());
    let harness = &mut setup.harness;
    click_button(harness, "New host");
    choose_key_login(harness);
    for label in ["Save", "Save and connect", "Cancel"] {
        let rect = button(harness, label).rect();
        assert!(rect.bottom() <= WINDOW[1], "{label} ends at {rect:?}");
    }
}

/// "Edit host" in a failed tab must not cost what is typed for another host.
#[test]
fn another_form_waits_below() {
    let mut setup = setup(LARGE, three);
    let ids: Vec<_> = setup.hosts.iter().map(|host| host.id().clone()).collect();
    let harness = &mut setup.harness;
    click_button(harness, "New host");
    type_into(harness, "Name (optional)", "Typed");
    let edit = |harness: &mut App, index: usize| {
        let ctx = harness.ctx.clone();
        let request = crate::screens::hosts::Request::Edit(ids[index].clone());
        harness.state_mut().hosts_request(&ctx, request);
        harness.run();
    };
    let name = |harness: &App| {
        let field = harness.get_by_role_and_label(Role::TextInput, "Name (optional)");
        field.value().unwrap_or_default()
    };
    edit(harness, 0);
    assert_eq!(name(harness), "Alpha");
    type_into(harness, "Name (optional)", "Changed");
    // The same host again is the same form.
    edit(harness, 0);
    assert_eq!(name(harness), "Changed");
    click_button(harness, "Cancel");
    assert_eq!(name(harness), "Typed");
    click_button(harness, "Cancel");
    assert!(
        harness.query_by_label("Search hosts").is_some() || !shows_heading(harness, "New host")
    );
}

#[test]
fn a_new_host_is_saved_without_a_secret() {
    let mut setup = setup(WINDOW, |_| Vec::new());
    let harness = &mut setup.harness;
    click_button(harness, "New host");
    assert!(shows_heading(harness, "New host"));
    assert_eq!(harness.query_all_by_role(Role::PasswordInput).count(), 0);
    harness.get_by_label_contains("Cairn asks for the password when you connect");

    click_button(harness, "Save");
    harness.get_by_label("Enter a host name or IP address.");
    type_into(harness, "Name (optional)", "Web server");
    type_into(harness, "Host", "web.example");
    type_into(harness, "Port", "none");
    type_into(harness, "User name", "deploy");
    click_button(harness, "Save");
    harness.get_by_label("The port must be between 1 and 65535.");
    assert_eq!(setup.file(), "");

    type_into(&mut setup.harness, "Port", "2222");
    click_button(&mut setup.harness, "Save");

    card(&setup.harness, "Web server");
    side(&setup.harness, "Web server");
    let file = setup.file();
    for line in [
        "name = \"Web server\"",
        "host = \"web.example\"",
        "port = 2222",
        "login = \"password\"",
    ] {
        assert!(file.contains(line), "{file}");
    }
}

#[test]
fn save_and_connect_opens_the_new_host() {
    let mut setup = setup(LARGE, |_| Vec::new());
    let key = setup.dir.path().join("no-such-key");
    let harness = &mut setup.harness;
    click_button(harness, "New host");
    type_into(harness, "Host", "server.invalid");
    type_into(harness, "User name", "me");
    choose_key_login(harness);
    harness.get_by_label_contains("If the key has a passphrase");
    click_button(harness, "Save");
    harness.get_by_label("Enter the path of a private key file.");
    type_into(harness, "Key file", &format!("\"{}\"", key.display()));

    click_and_step(harness, "Save and connect");

    assert_eq!(opened(harness).as_deref(), Some("me@server.invalid"));
}

#[test]
fn editing_keeps_the_id_and_forgets_a_secret_that_moved() {
    let mut setup = setup(LARGE, |_| vec![password_host("Web", "a.example")]);
    let secret = setup.save_secret(0);
    let harness = &mut setup.harness;

    menu(harness, "Web", "Edit");
    wait_for(harness, "status", |harness| {
        harness
            .query_by_label("Password saved in the keychain.")
            .is_some()
    });
    assert!(harness.query_by_label_contains("sesame").is_none());
    assert!(harness.query_by_label_contains("Saving forgets").is_none());

    // Another name keeps the secret.
    type_into(harness, "Name (optional)", "Web 2");
    click_button(harness, "Save");
    card(harness, "Web 2");
    assert!(setup.has_secret(&secret));

    menu(&mut setup.harness, "Web 2", "Edit");
    type_into(&mut setup.harness, "Host", "b.example");
    setup
        .harness
        .get_by_label("Saving forgets the saved password, because it belongs to me@a.example.");
    click_button(&mut setup.harness, "Save");

    let deadline = Instant::now() + Duration::from_secs(20);
    while setup.has_secret(&secret) {
        assert!(Instant::now() < deadline, "the secret is still there");
        sleep(Duration::from_millis(10));
    }
    let file = setup.file();
    assert!(file.contains("b.example"));
    assert!(file.contains(&setup.hosts[0].id().to_string()));
}

#[test]
fn a_saved_secret_can_be_forgotten() {
    let mut setup = setup(LARGE, |_| vec![password_host("Web", "a.example")]);
    let secret = setup.save_secret(0);
    menu(&mut setup.harness, "Web", "Edit");
    wait_for(&mut setup.harness, "status", |harness| {
        harness.query_by_label("Forget").is_some()
    });

    click_button(&mut setup.harness, "Forget");

    wait_for(&mut setup.harness, "removal", |harness| {
        harness.query_by_label("No password saved.").is_some()
    });
    assert!(!setup.has_secret(&secret));
}

#[test]
fn deleting_asks_first_and_takes_the_secrets_along() {
    let mut setup = setup(LARGE, |_| {
        vec![
            password_host("Web", "a.example"),
            password_host("Other", "b.example"),
        ]
    });
    let secret = setup.save_secret(0);
    let passphrase = SecretId::new(&setup.hosts[0], SecretKind::Passphrase);
    let other = setup.save_secret(1);
    setup
        .secrets
        .write(&passphrase, &SecretString::from("x".to_owned()))
        .unwrap();

    menu(&mut setup.harness, "Web", "Delete");
    let harness = &mut setup.harness;
    harness.get_by_label(
        "This also deletes its password from the keychain, and the commands that Cairn remembers for it.",
    );
    assert!(button(harness, "Cancel").is_focused());
    press(harness, Modifiers::NONE, Key::Enter);
    assert!(!shows_heading(harness, "Delete Web?"));
    assert!(has_card(harness, "Web"));

    menu(harness, "Web", "Delete");
    click_button(harness, "Delete");

    assert!(!has_card(&setup.harness, "Web"));
    assert!(!setup.file().contains("a.example"));
    let deadline = Instant::now() + Duration::from_secs(20);
    while setup.has_secret(&secret) || setup.has_secret(&passphrase) {
        assert!(Instant::now() < deadline, "the secrets are still there");
        sleep(Duration::from_millis(10));
    }
    assert!(setup.has_secret(&other));
}

#[test]
fn a_secret_that_could_not_be_deleted_is_reported_once() {
    let setup = setup(LARGE, three);
    let locked = SecretError::Unavailable {
        reason: "locked".to_owned(),
    };
    let secrets = Arc::new(NoStore::new(locked));
    let mut harness = start_with(setup.dir.path(), LARGE, secrets);

    menu(&mut harness, "Beta", "Delete");
    click_button(&mut harness, "Delete");

    let told = "may still be in the keychain: the keychain is not available: locked.";
    wait_for(&mut harness, "notice", |harness| {
        harness.query_by_label_contains(told).is_some()
    });
    assert!(!has_card(&harness, "Beta"));
    // Both kinds of secret failed for the same reason, which is one notice.
    assert_eq!(harness.query_all_by_label("Dismiss").count(), 1);
    click_button(&mut harness, "Dismiss");
    assert!(harness.query_by_label_contains(told).is_none());
}

#[test]
fn deleting_leaves_the_running_session_alone() {
    let mut setup = setup(LARGE, three);
    let host = setup.hosts[0].clone();
    attach_saved(&mut setup.harness, &host, Phase::Connected);

    setup.harness.state_mut().delete_host(host.id());
    setup.harness.run();

    assert_eq!(opened(&setup.harness).as_deref(), Some("Alpha"));
    assert!(nodes(&setup.harness, "Alpha").is_empty());
}

#[test]
fn a_broken_hosts_file_is_reported_and_never_written() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("hosts.toml");
    let broken = "schema = 1\n[[hosts]]\npassword = \"sesame\"\n";
    fs::write(&path, broken).unwrap();
    let mut harness = start_with(dir.path(), WINDOW, Arc::new(MemoryStore::default()));

    harness.get_by_label_contains("do not belong in this file");
    assert!(harness.query_by_label_contains("sesame").is_none());
    assert!(harness.query_by_label(EMPTY).is_none());
    assert!(button(&harness, "New host").accesskit_node().is_disabled());
    click_button(&mut harness, "Try again");
    harness.get_by_label_contains("do not belong in this file");
    open_form(&mut harness);
    click_button(&mut harness, "Back");
    assert_eq!(fs::read_to_string(&path).unwrap(), broken);

    fs::write(&path, "schema = 1\n").unwrap();
    click_button(&mut harness, "Try again");

    harness.get_by_label(EMPTY);
    assert!(!button(&harness, "New host").accesskit_node().is_disabled());
}

#[test]
fn a_file_that_breaks_later_stops_the_form() {
    let mut setup = setup(LARGE, three);
    menu(&mut setup.harness, "Alpha", "Edit");
    let path = setup.dir.path().join("hosts.toml");
    fs::write(&path, "schema = [").unwrap();

    click_button(&mut setup.harness, "Save");

    setup.harness.get_by_label_contains("Invalid hosts file");
    assert!(shows_heading(&setup.harness, "Edit host"));
    assert_eq!(fs::read_to_string(&path).unwrap(), "schema = [");
}

#[test]
fn back_from_the_unsaved_form_wipes_the_password() {
    let mut setup = setup(WINDOW, three);
    let harness = &mut setup.harness;
    open_form(harness);
    harness.get_by_role(Role::PasswordInput).click();
    harness.run();
    harness.get_by_role(Role::PasswordInput).type_text("sesame");
    harness.run();
    assert!(harness.state().form.holds_secrets());

    click_button(harness, "Back");

    assert!(!harness.state().form.holds_secrets());
    assert!(has_card(harness, "Alpha"));
}

#[test]
fn a_failed_connection_stays_in_its_tab() {
    let mut setup = setup(WINDOW, three);
    card(&setup.harness, "Beta").click();
    setup.harness.step();
    assert_eq!(opened(&setup.harness).as_deref(), Some("Beta"));
    let failed = |harness: &App| {
        let tab = harness.state().shown_tab();
        tab.is_some_and(|tab| matches!(tab.session.phase, Phase::Failed(_)))
    };
    wait_for(&mut setup.harness, "failure", failed);
    let harness = &mut setup.harness;
    harness.get_by_label_contains("Cannot read");
    assert!(shows_heading(harness, "Beta"));

    // The same tab tries again, from the button and the sidebar, also
    // after the host was changed.
    click_and_step(harness, "Try again");
    assert!(!failed(harness));
    wait_for(harness, "failure", failed);
    side(harness, "Beta").click();
    harness.step();
    assert!(!failed(harness));
    wait_for(harness, "failure", failed);

    click_button(harness, "Edit host");
    assert!(shows_heading(harness, "Edit host"));
    type_into(harness, "Name (optional)", "Delta");
    click_button(harness, "Save");
    side(harness, "Delta").click();
    harness.step();
    assert_eq!(opened(harness).as_deref(), Some("Delta"));
    wait_for(harness, "failure", failed);
    assert_eq!(harness.state().tabs.iter().count(), 1);

    // There is nothing to try once the host is deleted.
    let id = setup.hosts[1].id().clone();
    harness.state_mut().delete_host(&id);
    harness.run();
    assert!(nodes(harness, "Try again").is_empty());
    click_button(harness, "Close");
    assert!(harness.state().tabs.is_empty());
    assert!(has_card(harness, "Alpha"));
}

fn connected_mark(node: egui_kittest::Node<'_>) -> bool {
    node.accesskit_node().description().as_deref() == Some("connected")
}

#[test]
fn a_host_that_is_open_is_shown_and_another_gets_its_own_tab() {
    let mut setup = setup(LARGE, three);
    let alpha = setup.hosts[0].clone();
    let fake = attach_saved(&mut setup.harness, &alpha, Phase::Connected);
    let harness = &mut setup.harness;
    assert!(connected_mark(side(harness, "Alpha")));
    assert!(!connected_mark(side(harness, "Beta")));

    click_button(harness, "Settings");
    assert!(!fake.is_shown());
    side(harness, "Alpha").click();
    harness.run();
    assert!(harness.query_by_label("Disconnect").is_some());
    assert!(fake.is_shown());
    assert_eq!(harness.state().tabs.iter().count(), 1);

    side(harness, "Beta").click();
    harness.step();
    assert_eq!(opened(harness).as_deref(), Some("Beta"));
    assert!(!fake.is_shown());
    assert_eq!(harness.state().tabs.iter().count(), 2);
    assert!(connected_mark(side(harness, "Alpha")), "it goes on");
}

#[test]
fn a_second_session_with_a_host_is_in_the_menu() {
    let mut setup = setup(LARGE, three);
    let alpha = setup.hosts[0].clone();
    attach_saved(&mut setup.harness, &alpha, Phase::Connected);
    let harness = &mut setup.harness;
    click_button(harness, "Hosts");

    click_button(harness, "More actions for Alpha");
    click_and_step(harness, "Connect in new tab");

    let names: Vec<String> = harness.state().tabs.iter().map(Tab::name).collect();
    assert_eq!(names, ["Alpha", "Alpha (2)"]);
}

#[test]
fn a_host_whose_shell_ended_is_opened_again_in_a_new_tab() {
    let mut setup = setup(LARGE, three);
    let alpha = setup.hosts[0].clone();
    let over = Phase::Over("The shell ended.".to_owned());
    attach_saved(&mut setup.harness, &alpha, over);
    assert!(!connected_mark(side(&setup.harness, "Alpha")));

    side(&setup.harness, "Alpha").click();
    setup.harness.step();

    assert_eq!(opened(&setup.harness).as_deref(), Some("Alpha"));
    assert_eq!(setup.harness.state().tabs.iter().count(), 2);
}

type Choices = Arc<Mutex<Vec<(String, Sender<Option<PathBuf>>)>>>;

/// Replaces the file picker by one that the test answers.
fn fake_picker(harness: &mut App) -> Choices {
    let opened: Choices = Arc::default();
    let record = Arc::clone(&opened);
    harness.state_mut().saved.picker = Box::new(move |current, _| {
        let (sender, receiver) = channel();
        record.lock().unwrap().push((current.to_owned(), sender));
        Box::pin(async move { receiver.recv().unwrap_or(None) }) as Picked
    });
    opened
}

fn key_file(harness: &App) -> String {
    harness
        .get_by_role_and_label(Role::TextInput, "Key file")
        .value()
        .unwrap_or_default()
}

fn answer(opened: &Choices, index: usize, choice: Option<&str>) {
    let sender = opened.lock().unwrap()[index].1.clone();
    sender.send(choice.map(PathBuf::from)).unwrap();
}

fn picker_closed(harness: &App) -> bool {
    !button(harness, "Choose file")
        .accesskit_node()
        .is_disabled()
}

#[test]
fn the_picker_fills_the_key_file_without_blocking() {
    let mut setup = setup(LARGE, |_| Vec::new());
    let opened = fake_picker(&mut setup.harness);
    let harness = &mut setup.harness;
    click_button(harness, "New host");
    choose_key_login(harness);

    click_button(harness, "Choose file");
    assert!(!picker_closed(harness), "one picker at a time");
    // The form goes on working.
    type_into(harness, "Key file", "typed");
    answer(&opened, 0, Some("chosen"));
    wait_for(harness, "choice", picker_closed);
    assert_eq!(key_file(harness), "chosen");

    // Choosing nothing changes nothing.
    click_button(harness, "Choose file");
    assert_eq!(opened.lock().unwrap()[1].0, "chosen");
    answer(&opened, 1, None);
    wait_for(harness, "choice", picker_closed);
    assert_eq!(key_file(harness), "chosen");
}

#[test]
fn a_choice_for_a_form_that_is_gone_is_dropped() {
    let mut setup = setup(LARGE, |_| Vec::new());
    let opened = fake_picker(&mut setup.harness);
    let harness = &mut setup.harness;
    click_button(harness, "New host");
    choose_key_login(harness);
    click_button(harness, "Choose file");
    click_button(harness, "Cancel");

    click_button(harness, "New host");
    choose_key_login(harness);
    answer(&opened, 0, Some("late"));
    wait_for(harness, "choice", picker_closed);

    assert_eq!(key_file(harness), "");
}

#[test]
fn the_sidebar_scrolls_and_keeps_settings() {
    let mut setup = setup(WINDOW, many(200));
    let harness = &mut setup.harness;
    let settings = button(harness, "Settings").rect();
    assert!(settings.bottom() <= WINDOW[1]);
    assert!(nodes(harness, "Host 199").is_empty());

    harness.hover_at(side(harness, "Host 001").rect().center());
    harness.event(egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        delta: vec2(0.0, -100_000.0),
        phase: egui::TouchPhase::Move,
        source: egui::MouseWheelSource::Unknown,
        modifiers: Modifiers::NONE,
    });
    // Scrolling is animated.
    harness.run_steps(30);

    side(harness, "Host 199");
    assert_eq!(button(harness, "Settings").rect(), settings);
}

/// Not part of the normal run, because times depend on the machine:
///
/// ```text
/// cargo test --release -p cairn-app -- --ignored frame_time --nocapture
/// ```
#[test]
#[ignore = "a measurement"]
fn frame_time_with_200_hosts() {
    for size in [WINDOW, LARGE] {
        let started = Instant::now();
        let mut setup = setup(size, many(200));
        println!(
            "{size:?}: saving 200 hosts and starting: {:?}",
            started.elapsed()
        );
        let dir = setup.dir.path().to_owned();
        let started = Instant::now();
        drop(start_with(&dir, size, Arc::new(MemoryStore::default())));
        println!("{size:?}: starting with 200 hosts: {:?}", started.elapsed());

        let mut times: Vec<Duration> = (0..300)
            .map(|_| {
                let started = Instant::now();
                setup.harness.step();
                let shapes = setup.harness.output().shapes.clone();
                let ppp = setup.harness.ctx.pixels_per_point();
                std::hint::black_box(setup.harness.ctx.tessellate(shapes, ppp));
                started.elapsed()
            })
            .collect();
        times.sort();
        println!(
            "{size:?}: frame median {:?}, 99th percentile {:?}",
            times[150], times[297]
        );
    }
}
