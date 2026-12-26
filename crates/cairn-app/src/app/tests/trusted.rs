//! The "Trusted servers" section of the settings, with files in temporary
//! directories.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Instant;

use cairn_core::keymap::Platform;
use cairn_core::ssh::HostKey;
use eframe::egui::{self, Key, Modifiers, Role};
use egui_kittest::kittest::Queryable as _;
use tempfile::TempDir;

use super::session::App;
use super::{CTRL, WINDOW, click, config_dir, open_settings, press};

const KEY: &str =
    "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIC+S7fdprvVIijN/4LyvHc9+vZ0RbWWaJ73/q7Uk3Lu3";
const HASHED: &str = "|1|AAAAAAAAAAAAAAAAAAAAAAAAAAA=|AAAAAAAAAAAAAAAAAAAAAAAAAAA=";
const EMPTY: &str = "No servers saved yet.";
const OUTDATED: &str = "The list of trusted servers has changed. Please try again.";
const PLAIN: &str = "Cairn asks about the key again the next time you connect.";
const REVOKED: &str = "Cairn no longer refuses this key.";

fn line(names: &str) -> String {
    format!("{names} {KEY}\n")
}

/// The settings with `content` as Cairn's file, in a window of `height`. Rows
/// out of view are not laid out, so most tests want a tall one.
fn settings(content: &str, height: f32) -> (App, PathBuf, TempDir) {
    let dir = config_dir();
    let file = dir.path().join("known_hosts");
    fs::write(&file, content).unwrap();
    let mut harness = open_settings(dir.path(), Platform::Windows);
    harness.set_size(egui::vec2(WINDOW[0], height));
    harness.run();
    (harness, file, dir)
}

fn has(harness: &App, label: &str) -> bool {
    harness.query_by_label(label).is_some()
}

fn dialog_button<'a>(harness: &'a App, label: &'a str) -> egui_kittest::Node<'a> {
    harness.get_by_role_and_label(Role::Button, label)
}

fn read(file: &Path) -> String {
    fs::read_to_string(file).unwrap()
}

fn focused(harness: &App, label: &str) -> bool {
    harness
        .query_by_label(label)
        .is_some_and(|node| node.is_focused())
}

#[test]
fn every_kind_of_entry_is_listed() {
    let content = format!(
        "# comment\n{}@revoked {}@cert-authority {}{}",
        line("[web.example.org]:2222,10.0.0.1"),
        line("old.example.org"),
        line("*.corp.example"),
        line(HASHED),
    );
    let (harness, file, _dir) = settings(&content, 2800.0);

    harness.get_by_label("Trusted servers");
    harness.get_by_label("[web.example.org]:2222,10.0.0.1");
    harness.get_by_label("old.example.org");
    harness.get_by_label("*.corp.example");
    harness.get_by_label("Hidden name");
    let key = HostKey::from_openssh(KEY).unwrap();
    assert_eq!(harness.query_all_by_label(key.fingerprint()).count(), 4);
    assert_eq!(harness.query_all_by_label(key.algorithm()).count(), 4);
    assert_eq!(harness.query_all_by_label("Revoked").count(), 1);
    assert_eq!(
        harness
            .query_all_by_label("Certificate authority, not used")
            .count(),
        1
    );
    harness.get_by_label("Remove old.example.org");
    harness.get_by_label("Remove the entry in line 5");
    harness.get_by_label_contains(&file.display().to_string());
    harness.get_by_label_contains("OpenSSH trusts are used as well");
}

#[test]
fn without_a_file_the_list_is_empty_and_nothing_is_written() {
    let dir = config_dir();
    let harness = open_settings(dir.path(), Platform::Windows);

    harness.get_by_label(EMPTY);
    assert!(!dir.path().join("known_hosts").exists());
}

#[test]
fn an_unreadable_file_is_reported() {
    let dir = config_dir();
    // A directory in the place of the file cannot be read.
    fs::create_dir(dir.path().join("known_hosts")).unwrap();
    let harness = open_settings(dir.path(), Platform::Windows);

    harness.get_by_label_contains("Cannot read the list of trusted servers");
    assert!(!has(&harness, EMPTY));
}

#[test]
fn removal_asks_first_and_changes_the_file_and_the_list() {
    let content = format!("# kept\n{}{}", line("one.example"), line("two.example"));
    let (mut harness, file, _dir) = settings(&content, 2800.0);

    click(&mut harness, "Remove one.example");
    harness.get_by_label("Remove one.example?");
    harness.get_by_label(PLAIN);
    assert_eq!(read(&file), content);

    dialog_button(&harness, "Remove").click();
    harness.run();

    assert_eq!(read(&file), format!("# kept\n{}", line("two.example")));
    assert!(!has(&harness, "one.example"));
    assert!(!has(&harness, "Remove one.example?"));
    harness.get_by_label("two.example");
}

#[test]
fn a_revoked_key_and_a_hidden_name_have_their_own_words() {
    let content = format!("@revoked {}{}", line("bad.example"), line(HASHED));
    let (mut harness, file, _dir) = settings(&content, 2800.0);

    click(&mut harness, "Remove bad.example");
    harness.get_by_label(REVOKED);
    assert!(!has(&harness, PLAIN));
    dialog_button(&harness, "Cancel").click();
    harness.run();

    click(&mut harness, "Remove the entry in line 2");
    harness.get_by_label("Remove the entry in line 2?");
    dialog_button(&harness, "Remove").click();
    harness.run();

    assert_eq!(read(&file), format!("@revoked {}", line("bad.example")));
    assert!(!has(&harness, "Hidden name"));
}

#[test]
fn cancel_and_escape_change_nothing() {
    let content = line("one.example");
    let (mut harness, file, _dir) = settings(&content, 2800.0);

    click(&mut harness, "Remove one.example");
    dialog_button(&harness, "Cancel").click();
    harness.run();
    assert!(!has(&harness, PLAIN));

    click(&mut harness, "Remove one.example");
    press(&mut harness, Modifiers::NONE, Key::Escape);
    assert!(!has(&harness, PLAIN));

    assert_eq!(read(&file), content);
    harness.get_by_label("one.example");
}

#[test]
fn the_dialog_starts_on_cancel_and_runs_no_action() {
    let content = line("one.example");
    let (mut harness, file, _dir) = settings(&content, 2800.0);
    click(&mut harness, "Remove one.example");

    assert!(dialog_button(&harness, "Cancel").is_focused());
    press(&mut harness, CTRL, Key::Plus);
    press(&mut harness, CTRL, Key::Comma);
    assert_eq!(harness.state().zoom, 1.0);

    press(&mut harness, Modifiers::NONE, Key::Enter);
    assert!(!has(&harness, PLAIN));
    assert_eq!(read(&file), content);
}

#[test]
fn a_list_that_changed_is_read_again() {
    let (mut harness, file, _dir) = settings(&line("one.example"), 2800.0);
    click(&mut harness, "Remove one.example");
    let changed = format!("{}{}", line("new.example"), line("one.example"));
    fs::write(&file, &changed).unwrap();

    dialog_button(&harness, "Remove").click();
    harness.run();

    harness.get_by_label(OUTDATED);
    harness.get_by_label("new.example");
    assert_eq!(read(&file), changed);
}

#[test]
fn the_list_is_read_when_the_screen_opens_and_on_reload() {
    let (mut harness, file, _dir) = settings(&line("one.example"), 2800.0);

    fs::write(&file, line("two.example")).unwrap();
    harness.run();
    harness.get_by_label("one.example");

    click(&mut harness, "Reload");
    harness.get_by_label("two.example");

    fs::write(&file, line("three.example")).unwrap();
    click(&mut harness, "Hosts");
    click(&mut harness, "Settings");
    harness.get_by_label("three.example");
}

#[test]
fn nothing_reaches_past_the_smallest_window() {
    let name = "a-very-long-host-name.".repeat(12);
    let dir = config_dir();
    let config = dir.path().join("a-long-directory-name-".repeat(5));
    fs::create_dir(&config).unwrap();
    fs::write(config.join("known_hosts"), line(&name)).unwrap();
    let mut harness = open_settings(&config, Platform::Windows);
    let button = format!("Remove {name}");

    let inside = |harness: &App, label: &str| {
        let right = harness.get_by_label_contains(label).rect().right();
        assert!(right <= WINDOW[0], "{label} ends at {right}");
    };
    harness.get_by_label(&button).scroll_to_me();
    harness.run();
    inside(&harness, &button);
    inside(&harness, "SHA256:");
    inside(&harness, "Cairn's list is");
    inside(&harness, "without asking about their key");

    click(&mut harness, &button);
    let title = format!("Remove {name}?");
    for label in [title.as_str(), PLAIN] {
        inside(&harness, label);
    }
    for label in ["Cancel", "Remove"] {
        let rect = dialog_button(&harness, label).rect();
        assert!(rect.right() <= WINDOW[0] && rect.bottom() <= WINDOW[1]);
    }
}

#[test]
fn the_keyboard_reaches_every_row_of_a_long_list() {
    let content: String = (0..40).map(|n| line(&format!("host{n}.example"))).collect();
    let (mut harness, _file, _dir) = settings(&content, WINDOW[1]);
    let label = |n: usize| format!("Remove host{n}.example");
    harness.get_by_label(&label(0)).focus();
    harness.run();

    for n in 1..40 {
        press(&mut harness, Modifiers::NONE, Key::Tab);
        assert!(focused(&harness, &label(n)), "Tab to {n}");
        let rect = harness.get_by_label(&label(n)).rect();
        assert!(
            rect.bottom() <= WINDOW[1] && rect.top() >= 0.0,
            "{n}: {rect:?}"
        );
    }
    for n in (0..39).rev() {
        press(&mut harness, Modifiers::SHIFT, Key::Tab);
        assert!(focused(&harness, &label(n)), "Shift+Tab to {n}");
    }

    press(&mut harness, Modifiers::NONE, Key::Enter);
    harness.get_by_label("Remove host0.example?");
}

#[test]
fn five_hundred_entries_lay_out_only_what_is_in_view() {
    let content: String = (0..500)
        .map(|n| line(&format!("host{n}.example")))
        .collect();
    let (mut harness, _file, _dir) = settings(&content, WINDOW[1]);

    let started = Instant::now();
    for _ in 0..20 {
        harness.step();
    }
    println!("20 frames with 500 entries: {:?}", started.elapsed());
    // A new width makes the next frame measure every row again.
    harness.set_size(egui::vec2(WINDOW[0] + 100.0, WINDOW[1]));
    let started = Instant::now();
    harness.step();
    println!("one frame that lays out all rows: {:?}", started.elapsed());
    harness.run();
    let rows = harness.query_all_by_label_contains("Remove host").count();
    assert!(rows < 20, "{rows} rows laid out");
}
