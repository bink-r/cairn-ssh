//! The editor for custom presets in Settings.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use cairn_core::keymap::Platform;
use cairn_core::secrets::MemoryStore;
use eframe::egui::{Key, Modifiers, Role};
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT as _, Queryable as _};

use super::session::attach;
use super::{
    CTRL, CairnApp, MINE, NOT_AVAILABLE, WINDOW, choose, click, config_dir, files, notices, press,
    shows_heading, write_preset,
};
use crate::session::Phase;

type App = Harness<'static, CairnApp>;

const BUILT_IN: &str = "Built-in presets cannot be changed. Make a copy to change the keys.";

fn launch(dir: &Path) -> App {
    let dir = dir.to_owned();
    Harness::builder()
        .with_size(WINDOW)
        // Opening a row scrolls to it, which takes a few frames.
        .with_max_steps(32)
        .build_eframe(move |cc| {
            let secrets = Arc::new(MemoryStore::default());
            CairnApp::new(&cc.egui_ctx, &dir, None, secrets, Platform::Windows).unwrap()
        })
}

fn settings(dir: &Path) -> App {
    let mut harness = launch(dir);
    harness
        .get_by_role_and_label(Role::Button, "Settings")
        .click();
    harness.run();
    harness
}

/// Settings with a custom preset "Mine" chosen.
fn mine(dir: &Path, content: &str) -> App {
    write_preset(dir, "mine.toml", content);
    let choice = "schema = 1\nkeymap-preset = \"mine\"\n";
    fs::write(dir.join("settings.toml"), choice).unwrap();
    settings(dir)
}

fn preset_file(dir: &Path, name: &str) -> PathBuf {
    dir.join("keymaps").join(name)
}

fn read(path: &Path) -> String {
    fs::read_to_string(path).unwrap()
}

/// A custom preset holding the bindings of the Windows preset that matter here.
const FULL: &str = "schema = 1\nlabel = \"Mine\"\n\
    [[bindings]]\naction = \"copy\"\nkeys = [\"Ctrl+C\"]\nwhen = \"selection\"\n\
    [[bindings]]\naction = \"paste\"\nkeys = [\"Ctrl+V\"]\n\
    [[bindings]]\naction = \"close-tab\"\nkeys = [\"Ctrl+Shift+W\"]\n\
    [[bindings]]\naction = \"open-settings\"\nkeys = [\"Ctrl+,\"]\n";

fn recorded(harness: &App, action: &str) -> Option<String> {
    harness
        .get_by_label(&format!("New key for {action}"))
        .value()
}

fn record(harness: &mut App, action: &str, held: Modifiers, key: Key) {
    click(harness, &format!("Add a key for {action}"));
    assert!(
        harness
            .get_by_label(&format!("New key for {action}"))
            .is_focused()
    );
    press(harness, held, key);
}

fn is_disabled(harness: &App, label: &str) -> bool {
    harness
        .get_by_role_and_label(Role::Button, label)
        .accesskit_node()
        .is_disabled()
}

fn has(harness: &App, label: &str) -> bool {
    harness.query_all_by_label(label).next().is_some()
}

/// The last button with this name: that of a dialog or of an open row.
fn click_last(harness: &mut App, label: &str) {
    harness
        .query_all_by_role_and_label(Role::Button, label)
        .last()
        .unwrap()
        .click();
    harness.run();
}

#[test]
fn a_copy_is_selected_and_survives_a_restart() {
    let dir = config_dir();
    let mut harness = settings(dir.path());

    click(&mut harness, "Make a copy");
    let name = harness.get_by_role(Role::TextInput);
    assert!(name.is_focused());
    assert_eq!(name.value().as_deref(), Some("Windows copy"));
    press(&mut harness, Modifiers::NONE, Key::Enter);

    assert_eq!(notices(&harness), 0);
    assert!(harness.query_by_role(Role::TextInput).is_none());
    assert!(has(&harness, "Rename"));
    assert!(read(&preset_file(dir.path(), "windows-copy.toml")).contains("Windows copy"));
    assert!(read(&dir.path().join("settings.toml")).contains("windows-copy"));

    let harness = settings(dir.path());
    assert_eq!(
        harness.get_by_role(Role::ComboBox).value().as_deref(),
        Some("Windows copy")
    );
}

#[test]
fn a_built_in_preset_offers_no_way_to_change_it() {
    let dir = config_dir();
    let harness = settings(dir.path());

    harness.get_by_label(BUILT_IN);
    assert!(has(&harness, "Make a copy"));
    for label in ["Rename", "Delete", "Add a key for Copy"] {
        assert!(!has(&harness, label), "{label}");
    }
    assert!(harness.query_by_label_contains("from Paste").is_none());
    assert!(files(dir.path()).is_empty());
}

#[test]
fn renaming_keeps_the_choice() {
    let dir = config_dir();
    let mut harness = mine(dir.path(), MINE);
    let chosen = read(&dir.path().join("settings.toml"));

    click(&mut harness, "Rename");
    harness.get_by_role(Role::TextInput).type_text(" too");
    harness.run();
    click(&mut harness, "Save");

    assert_eq!(
        harness.get_by_role(Role::ComboBox).value().as_deref(),
        Some("Mine too")
    );
    assert!(read(&preset_file(dir.path(), "mine.toml")).contains("Mine too"));
    assert_eq!(read(&dir.path().join("settings.toml")), chosen);
}

#[test]
fn an_unusable_name_is_refused_next_to_the_field() {
    let dir = config_dir();
    let long = "a".repeat(64);
    let content = MINE.replace("\"Mine\"", &format!("\"{long}\""));
    let mut harness = mine(dir.path(), &content);

    click(&mut harness, "Make a copy");
    click(&mut harness, "Create");

    harness.get_by_label_contains("1 to 64 characters");
    assert!(harness.query_by_role(Role::TextInput).is_some());
    assert_eq!(files(&dir.path().join("keymaps")).len(), 1);

    click(&mut harness, "Cancel");
    assert!(harness.query_by_role(Role::TextInput).is_none());
}

#[test]
fn deleting_asks_first() {
    let dir = config_dir();
    let mut harness = mine(dir.path(), MINE);
    let settings_path = dir.path().join("settings.toml");
    let chosen = read(&settings_path);
    let preset = preset_file(dir.path(), "mine.toml");

    click(&mut harness, "Delete");
    assert!(has(&harness, "Delete the preset Mine?"));
    click_last(&mut harness, "Cancel");

    assert!(!has(&harness, "Delete the preset Mine?"));
    assert!(preset.exists());
    assert_eq!(read(&settings_path), chosen);

    click(&mut harness, "Delete");
    click_last(&mut harness, "Delete");

    assert!(!preset.exists());
    assert_eq!(notices(&harness), 0);
    assert!(harness.query_by_label_contains(NOT_AVAILABLE).is_none());
    assert!(!read(&settings_path).contains("mine"));
    assert_eq!(
        harness.get_by_role(Role::ComboBox).value().as_deref(),
        Some("Windows")
    );
    assert_eq!(notices(&settings(dir.path())), 0);
}

#[test]
fn bindings_are_added_and_removed() {
    let dir = config_dir();
    let mut harness = mine(dir.path(), MINE);
    let preset = preset_file(dir.path(), "mine.toml");

    record(&mut harness, "Paste", Modifiers::NONE, Key::F3);
    assert_eq!(recorded(&harness, "Paste").as_deref(), Some("F3"));
    // The next chord replaces it.
    press(&mut harness, Modifiers::NONE, Key::F4);
    assert_eq!(recorded(&harness, "Paste").as_deref(), Some("F4"));
    click(&mut harness, "Save");

    assert!(!has(&harness, "New key for Paste"));
    assert!(read(&preset).contains("F4"));
    assert!(!read(&preset).contains("F3"));

    click(&mut harness, "Remove F4 from Paste");
    assert!(!read(&preset).contains("F4"));
    assert!(read(&preset).contains("F2"));
    click(&mut harness, "Remove F2 from Copy");
    assert!(!read(&preset).contains("F2"));
    assert_eq!(notices(&harness), 0);
}

#[test]
fn a_new_binding_works_at_once() {
    let dir = config_dir();
    let mut harness = mine(dir.path(), MINE);
    record(&mut harness, "Open settings", Modifiers::NONE, Key::F5);
    click(&mut harness, "Save");

    click(&mut harness, "Hosts");
    press(&mut harness, Modifiers::NONE, Key::F5);

    assert!(shows_heading(&harness, "Settings"));
}

#[test]
fn a_bound_chord_only_shows_up_in_the_recorder() {
    let dir = config_dir();
    let mut harness = mine(dir.path(), FULL);
    let fake = attach(&mut harness, Phase::Connected);
    harness.run();
    press(&mut harness, CTRL, Key::Comma);
    assert!(shows_heading(&harness, "Settings"));

    for (held, key, chord) in [
        (CTRL, Key::Comma, "Ctrl+,"),
        (CTRL | Modifiers::SHIFT, Key::W, "Ctrl+Shift+W"),
        (CTRL, Key::V, "Ctrl+V"),
    ] {
        record(&mut harness, "Zoom in", held, key);
        assert_eq!(recorded(&harness, "Zoom in").as_deref(), Some(chord));
        assert!(shows_heading(&harness, "Settings"), "{chord}");
        assert!(has(&harness, "Close tab"), "{chord}");
        assert!(fake.take_sent().is_empty(), "{chord}");
        click(&mut harness, "Cancel");
    }
    // Ctrl+Shift+W did not close the tab.
    assert!(!harness.state().tabs.is_empty());
}

#[test]
fn tab_and_escape_leave_the_recorder() {
    let dir = config_dir();
    let mut harness = mine(dir.path(), MINE);
    for (held, key) in [
        (Modifiers::NONE, Key::Tab),
        (Modifiers::SHIFT, Key::Tab),
        (Modifiers::NONE, Key::Escape),
    ] {
        click(&mut harness, "Add a key for Paste");
        press(&mut harness, held, key);

        assert!(!harness.get_by_label("New key for Paste").is_focused());
        assert_eq!(recorded(&harness, "Paste"), None);
        assert!(is_disabled(&harness, "Save"));
        click(&mut harness, "Cancel");
    }
}

#[test]
fn a_taken_chord_is_moved_from_the_other_action() {
    let dir = config_dir();
    let mut harness = mine(dir.path(), FULL);
    let preset = preset_file(dir.path(), "mine.toml");

    // Copy has Ctrl+C only while text is selected.
    record(&mut harness, "New tab", CTRL, Key::C);
    assert!(has(
        &harness,
        "Ctrl+C is used for Copy when text is selected."
    ));
    assert!(!has(&harness, "Save"));
    click(&mut harness, "When nothing is selected");
    assert!(harness.query_by_label_contains("is used for").is_none());
    assert!(has(&harness, "Save"));
    click(&mut harness, "Always");
    click(&mut harness, "Move it here");

    assert!(has(&harness, "Remove Ctrl+C from New tab"));
    assert!(!has(
        &harness,
        "Remove Ctrl+C from Copy when text is selected"
    ));
    assert!(!read(&preset).contains("selection"));

    record(&mut harness, "Zoom in", CTRL, Key::V);
    assert!(has(&harness, "Ctrl+V is used for Paste."));
    click(&mut harness, "Move it here");
    assert!(has(&harness, "Remove Ctrl+V from Zoom in"));
    assert!(!has(&harness, "Remove Ctrl+V from Paste"));
}

#[test]
fn every_action_that_loses_the_chord_is_named() {
    let dir = config_dir();
    let content = "schema = 1\nlabel = \"Mine\"\n\
        [[bindings]]\naction = \"copy\"\nkeys = [\"F2\"]\nwhen = \"selection\"\n\
        [[bindings]]\naction = \"paste\"\nkeys = [\"F2\"]\nwhen = \"no-selection\"\n";
    let mut harness = mine(dir.path(), content);

    record(&mut harness, "New tab", Modifiers::NONE, Key::F2);

    assert!(has(
        &harness,
        "F2 is used for Copy when text is selected and Paste when nothing is selected."
    ));
}

#[test]
fn moving_takes_the_chord_only_from_what_was_shown() {
    let dir = config_dir();
    let mut harness = mine(dir.path(), FULL);
    let preset = preset_file(dir.path(), "mine.toml");
    record(&mut harness, "Zoom in", CTRL, Key::V);
    assert!(has(&harness, "Ctrl+V is used for Paste."));

    // Meanwhile the chord goes to another action outside Cairn.
    let changed = FULL.replace("\"paste\"", "\"zoom-reset\"");
    fs::write(&preset, &changed).unwrap();
    click(&mut harness, "Move it here");

    harness.get_by_label_contains("Cannot change keymap preset");
    assert!(has(&harness, "New key for Zoom in"));
    assert_eq!(read(&preset), changed);
}

#[test]
fn a_chord_needed_for_typing_is_refused() {
    let dir = config_dir();
    let mut harness = mine(dir.path(), MINE);

    record(&mut harness, "Paste", Modifiers::NONE, Key::A);

    harness.get_by_label_contains("needed for typing");
    assert!(is_disabled(&harness, "Save"));
}

#[test]
fn a_file_broken_outside_cairn_is_reported_and_left_alone() {
    let dir = config_dir();
    let mut harness = mine(dir.path(), MINE);
    let preset = preset_file(dir.path(), "mine.toml");
    record(&mut harness, "Paste", Modifiers::NONE, Key::F3);
    fs::write(&preset, "schema = [").unwrap();

    click(&mut harness, "Save");

    harness.get_by_label_contains("Invalid keymap preset");
    assert!(has(&harness, "New key for Paste"));
    assert_eq!(read(&preset), "schema = [");

    click(&mut harness, "Cancel");
    click(&mut harness, "Remove F2 from Copy");
    harness.get_by_label_contains("Invalid keymap preset");
    assert_eq!(notices(&harness), 1);

    click(&mut harness, "Rename");
    click_last(&mut harness, "Save");
    // Next to the name field, besides the notice.
    let reports = harness.query_all_by_label_contains("Invalid keymap preset");
    assert_eq!(reports.count(), 2);
    assert_eq!(read(&preset), "schema = [");
}

#[test]
fn a_failed_delete_is_a_notice_and_changes_nothing() {
    let dir = config_dir();
    let mut harness = mine(dir.path(), MINE);
    let chosen = read(&dir.path().join("settings.toml"));
    let preset = preset_file(dir.path(), "mine.toml");
    // A directory in the place of the file cannot be removed as a file.
    fs::remove_file(&preset).unwrap();
    fs::create_dir(&preset).unwrap();

    click(&mut harness, "Delete");
    click_last(&mut harness, "Delete");

    harness.get_by_label_contains("Cannot write keymap preset");
    assert_eq!(read(&dir.path().join("settings.toml")), chosen);
    assert!(has(&harness, "Rename"));
}

#[test]
fn another_preset_or_screen_closes_the_recorder() {
    let dir = config_dir();
    let mut harness = mine(dir.path(), MINE);

    click(&mut harness, "Add a key for Paste");
    click(&mut harness, "Add a key for Copy");
    assert!(!has(&harness, "New key for Paste"));
    assert!(has(&harness, "New key for Copy"));
    click(&mut harness, "Rename");

    choose(&mut harness, "Windows");
    choose(&mut harness, "Mine");
    assert!(!has(&harness, "New key for Copy"));
    assert!(harness.query_by_role(Role::TextInput).is_none());

    click(&mut harness, "Add a key for Copy");
    click(&mut harness, "Hosts");
    click(&mut harness, "Settings");
    assert!(!has(&harness, "New key for Copy"));
}

#[test]
fn the_editor_fits_the_smallest_window() {
    let dir = config_dir();
    let many = "schema = 1\nlabel = \"A preset with a rather long name to show here\"\n\
        [[bindings]]\naction = \"copy\"\nkeys = [\"Ctrl+Alt+Shift+PageDown\", \
        \"Ctrl+Alt+Shift+PageUp\", \"Ctrl+Alt+Shift+Backspace\"]\nwhen = \"no-selection\"\n";
    let mut harness = mine(dir.path(), many);
    click(&mut harness, "Rename");
    record(&mut harness, "Copy", Modifiers::ALT, Key::F12);

    let mut labels = vec![
        "Make a copy".to_owned(),
        "Rename".to_owned(),
        "Delete".to_owned(),
        "Name".to_owned(),
        "New key for Copy".to_owned(),
        "When nothing is selected".to_owned(),
        "Add a key for Copy".to_owned(),
    ];
    for key in ["PageDown", "PageUp", "Backspace"] {
        labels.push(format!(
            "Remove Ctrl+Alt+Shift+{key} from Copy when nothing is selected"
        ));
    }
    for label in labels {
        for node in harness.query_all_by_label(&label) {
            let right = node.rect().right();
            assert!(right <= WINDOW[0], "{label} ends at {right}");
        }
        assert!(has(&harness, &label), "{label}");
    }
    let field = harness.get_by_role(Role::TextInput).rect().right();
    assert!(field <= WINDOW[0], "the name field ends at {field}");
}
