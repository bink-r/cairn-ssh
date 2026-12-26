use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use cairn_core::keymap::{Action, KeyContext, KeymapCatalog, Platform};
use cairn_core::secrets::MemoryStore;
use eframe::egui::{self, Key, Modifiers, Role};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable as _;
use tempfile::TempDir;

use super::{CairnApp, Focus, Route, route};

/// The smallest window the app allows.
const WINDOW: [f32; 2] = [720.0, 512.0];

fn start(config_dir: &Path, platform: Platform) -> Harness<'static, CairnApp> {
    Harness::builder().with_size(WINDOW).build_eframe(|cc| {
        CairnApp::new(
            &cc.egui_ctx,
            config_dir,
            None,
            Arc::new(MemoryStore::default()),
            platform,
        )
        .unwrap()
    })
}

fn config_dir() -> TempDir {
    tempfile::tempdir().unwrap()
}

/// Every file below `dir`, so that a test notices anything written.
fn files(dir: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            found.extend(files(&path));
        } else {
            found.push(path);
        }
    }
    found.sort();
    found
}

fn write_preset(dir: &Path, name: &str, content: &str) {
    let presets = dir.join("keymaps");
    fs::create_dir_all(&presets).unwrap();
    fs::write(presets.join(name), content).unwrap();
}

fn shows_heading(harness: &Harness<'_, CairnApp>, label: &str) -> bool {
    harness
        .query_by_role_and_label(Role::Heading, label)
        .is_some()
}

#[test]
fn the_first_start_shows_the_hosts_and_writes_nothing() {
    let dir = config_dir();
    let harness = start(dir.path(), Platform::Windows);

    assert!(shows_heading(&harness, "Hosts"));
    harness.get_by_label("No saved hosts yet.");
    assert!(harness.query_by_label("Dismiss").is_none());
    assert!(files(dir.path()).is_empty());
}

#[test]
fn the_bindings_show_the_chord_of_the_platform_preset() {
    for (platform, chord) in [
        (Platform::Windows, "Ctrl+,"),
        (Platform::Linux, "Ctrl+,"),
        (Platform::MacOs, "Cmd+,"),
    ] {
        let dir = config_dir();
        open_settings(dir.path(), platform).get_by_label(chord);
    }
}

#[test]
fn a_chosen_custom_preset_supplies_the_chord() {
    let dir = config_dir();
    write_preset(
        dir.path(),
        "mine.toml",
        "schema = 1\nlabel = \"Mine\"\n[[bindings]]\naction = \"open-settings\"\nkeys = [\"F2\"]\n",
    );
    fs::write(
        dir.path().join("settings.toml"),
        "schema = 1\nkeymap-preset = \"mine\"\n",
    )
    .unwrap();
    let mut harness = start(dir.path(), Platform::Windows);

    harness.key_press(Key::F2);
    harness.run();
    assert!(shows_heading(&harness, "Settings"));
    harness.get_by_label("F2");
}

#[test]
fn the_settings_chord_opens_settings() {
    for (platform, held) in [
        (Platform::Windows, Modifiers::CTRL),
        (Platform::MacOs, Modifiers::MAC_CMD),
    ] {
        let dir = config_dir();
        let mut harness = start(dir.path(), platform);
        assert!(!shows_heading(&harness, "Settings"));

        harness.key_press_modifiers(held, Key::Comma);
        harness.run();

        assert!(shows_heading(&harness, "Settings"), "{platform:?}");
        assert!(shows_heading(&harness, "Keybindings"), "{platform:?}");
    }
}

#[test]
fn buttons_and_the_sidebar_switch_screens() {
    let dir = config_dir();
    let mut harness = start(dir.path(), Platform::Linux);

    harness
        .get_by_role_and_label(Role::Button, "Settings")
        .click();
    harness.run();
    assert!(shows_heading(&harness, "Settings"));

    harness.get_by_role_and_label(Role::Button, "Hosts").click();
    harness.run();
    assert!(shows_heading(&harness, "Hosts"));

    harness
        .get_by_role_and_label(Role::Button, "Settings")
        .click();
    harness.run();
    assert!(shows_heading(&harness, "Settings"));
}

#[test]
fn a_broken_settings_file_is_reported_and_left_alone() {
    let dir = config_dir();
    let path = dir.path().join("settings.toml");
    fs::write(&path, "schema = [").unwrap();
    let mut harness = start(dir.path(), Platform::Windows);

    harness.get_by_label_contains("Invalid settings file");
    harness.get_by_label_contains(&path.display().to_string());
    assert_eq!(fs::read_to_string(&path).unwrap(), "schema = [");
    assert_eq!(files(dir.path()), [path]);

    harness.get_by_label("Dismiss").click();
    harness.run();
    assert!(
        harness
            .query_by_label_contains("Invalid settings file")
            .is_none()
    );
    // The platform preset is in use.
    press(&mut harness, CTRL, Key::Comma);
    assert!(shows_heading(&harness, "Settings"));
}

#[test]
fn an_unknown_preset_falls_back_with_a_notice() {
    let dir = config_dir();
    let path = dir.path().join("settings.toml");
    let content = "schema = 1\nkeymap-preset = \"gone\"\n";
    fs::write(&path, content).unwrap();
    let mut harness = start(dir.path(), Platform::MacOs);

    harness.get_by_label_contains("\"gone\"");
    harness.get_by_label_contains("settings.toml");
    press(&mut harness, Modifiers::MAC_CMD, Key::Comma);
    assert!(shows_heading(&harness, "Settings"));
    assert_eq!(fs::read_to_string(&path).unwrap(), content);
}

#[test]
fn a_broken_custom_preset_is_reported() {
    let dir = config_dir();
    write_preset(dir.path(), "bad.toml", "schema = 1\n");
    let harness = start(dir.path(), Platform::Linux);

    harness.get_by_label_contains("bad.toml");
    harness.get_by_label_contains("missing field");
}

#[test]
fn egui_shortcuts_do_not_bypass_the_keymap() {
    let dir = config_dir();
    let mut harness = start(dir.path(), Platform::Windows);
    let ctrl = Modifiers::CTRL | Modifiers::COMMAND;

    harness.key_press_modifiers(ctrl, Key::Equals);
    harness.run();
    assert_eq!(harness.ctx.zoom_factor(), 1.0);

    harness.key_press_modifiers(ctrl, Key::Q);
    harness.step();
    let closes = harness
        .output()
        .viewport_output
        .values()
        .flat_map(|viewport| &viewport.commands)
        .any(|command| *command == egui::ViewportCommand::Close);
    assert!(!closes);
}

const CTRL: Modifiers = Modifiers::CTRL.plus(Modifiers::COMMAND);
const NOT_AVAILABLE: &str = "is not available";

/// A custom preset with a single binding.
const MINE: &str =
    "schema = 1\nlabel = \"Mine\"\n[[bindings]]\naction = \"copy\"\nkeys = [\"F2\"]\n";

fn open_settings(config_dir: &Path, platform: Platform) -> Harness<'static, CairnApp> {
    let mut harness = start(config_dir, platform);
    harness
        .get_by_role_and_label(Role::Button, "Settings")
        .click();
    harness.run();
    harness
}

fn click(harness: &mut Harness<'_, CairnApp>, label: &str) {
    harness.get_by_label(label).scroll_to_me();
    harness.run();
    harness.get_by_label(label).click();
    harness.run();
}

fn choose(harness: &mut Harness<'_, CairnApp>, preset: &str) {
    harness.get_by_role(Role::ComboBox).scroll_to_me();
    harness.run();
    harness.get_by_role(Role::ComboBox).click();
    harness.run();
    harness.get_by_role_and_label(Role::Button, preset).click();
    harness.run();
}

fn press(harness: &mut Harness<'_, CairnApp>, held: Modifiers, key: Key) {
    harness.key_press_modifiers(held, key);
    harness.run();
}

/// What the key tester shows: the chord and what it means.
fn result(harness: &Harness<'_, CairnApp>) -> Option<String> {
    harness.get_by_label("Key tester").value()
}

fn tester_has_focus(harness: &Harness<'_, CairnApp>) -> bool {
    harness.get_by_label("Key tester").is_focused()
}

fn notices(harness: &Harness<'_, CairnApp>) -> usize {
    harness.query_all_by_label("Dismiss").count()
}

#[test]
fn switching_the_preset_changes_what_the_same_keys_do() {
    let dir = config_dir();
    let mut harness = open_settings(dir.path(), Platform::Windows);
    choose(&mut harness, "Linux terminal");
    click(&mut harness, "Text is selected");
    click(&mut harness, "Key tester");

    press(&mut harness, CTRL, Key::C);
    assert_eq!(
        result(&harness).as_deref(),
        Some("Ctrl+C: Sent to the shell")
    );

    // The last chord is evaluated again without pressing it.
    choose(&mut harness, "Windows");
    assert_eq!(result(&harness).as_deref(), Some("Ctrl+C: Copy"));

    click(&mut harness, "Text is selected");
    assert_eq!(
        result(&harness).as_deref(),
        Some("Ctrl+C: Sent to the shell")
    );
}

#[test]
fn the_choice_is_saved_and_used_by_the_next_start() {
    let dir = config_dir();
    let mut harness = open_settings(dir.path(), Platform::Linux);
    assert!(files(dir.path()).is_empty());

    choose(&mut harness, "macOS");

    assert_eq!(notices(&harness), 0);
    assert_eq!(files(dir.path()), [dir.path().join("settings.toml")]);
    open_settings(dir.path(), Platform::Linux).get_by_label("Cmd+,");
}

#[test]
fn the_tester_takes_chords_instead_of_the_app() {
    let dir = config_dir();
    let mut harness = open_settings(dir.path(), Platform::Windows);
    click(&mut harness, "Key tester");

    for (held, key, expected) in [
        (CTRL, Key::Comma, "Ctrl+,: Open settings"),
        (CTRL, Key::Tab, "Ctrl+Tab: Next tab"),
        (
            CTRL | Modifiers::SHIFT,
            Key::Tab,
            "Ctrl+Shift+Tab: Previous tab",
        ),
        (Modifiers::NONE, Key::Enter, "Enter: Sent to the shell"),
        (Modifiers::NONE, Key::Space, "Space: Sent to the shell"),
        (
            Modifiers::NONE,
            Key::ArrowDown,
            "ArrowDown: Sent to the shell",
        ),
        (Modifiers::NONE, Key::A, "A: Sent to the shell"),
    ] {
        press(&mut harness, held, key);
        assert_eq!(result(&harness).as_deref(), Some(expected));
        assert!(tester_has_focus(&harness), "after {expected}");
    }
}

#[test]
fn the_keyboard_can_leave_the_tester() {
    let dir = config_dir();
    let mut harness = open_settings(dir.path(), Platform::Windows);

    for (held, key) in [
        (Modifiers::NONE, Key::Tab),
        (Modifiers::SHIFT, Key::Tab),
        (Modifiers::NONE, Key::Escape),
    ] {
        click(&mut harness, "Key tester");
        assert!(tester_has_focus(&harness));

        press(&mut harness, held, key);

        assert!(!tester_has_focus(&harness), "{held:?} {key:?}");
        assert_eq!(result(&harness), None, "{held:?} {key:?}");
    }
}

#[test]
fn the_cmd_warning_shows_for_cmd_presets_outside_macos() {
    let warning = "This preset uses the Cmd key, which only works on a Mac.";
    for (platform, preset, warns) in [
        (Platform::Windows, "macOS", true),
        (Platform::Linux, "macOS", true),
        (Platform::MacOs, "macOS", false),
        (Platform::Windows, "Windows", false),
        (Platform::Linux, "Vim-friendly", false),
        (Platform::MacOs, "Linux terminal", false),
    ] {
        let dir = config_dir();
        let mut harness = open_settings(dir.path(), platform);
        choose(&mut harness, preset);
        assert_eq!(
            harness.query_by_label(warning).is_some(),
            warns,
            "{preset} on {platform:?}"
        );
    }
}

#[test]
fn reloading_falls_back_without_forgetting_the_choice() {
    let dir = config_dir();
    let mut harness = open_settings(dir.path(), Platform::Windows);
    write_preset(dir.path(), "mine.toml", MINE);
    click(&mut harness, "Reload custom presets");
    choose(&mut harness, "Mine");
    let settings = dir.path().join("settings.toml");
    let saved = fs::read(&settings).unwrap();
    harness.get_by_label("F2");

    let preset = dir.path().join("keymaps").join("mine.toml");
    fs::remove_file(&preset).unwrap();
    click(&mut harness, "Reload custom presets");
    click(&mut harness, "Reload custom presets");

    harness.get_by_label_contains(NOT_AVAILABLE);
    assert_eq!(notices(&harness), 1);
    assert!(harness.query_by_label("F2").is_none());
    assert_eq!(fs::read(&settings).unwrap(), saved);

    fs::write(&preset, MINE).unwrap();
    click(&mut harness, "Reload custom presets");
    harness.get_by_label("F2");
    assert_eq!(fs::read(&settings).unwrap(), saved);
}

#[test]
fn reloading_lists_what_could_not_be_loaded() {
    let dir = config_dir();
    let mut harness = open_settings(dir.path(), Platform::Windows);
    write_preset(dir.path(), "bad.toml", "schema = 1\n");
    assert!(harness.query_by_label_contains("bad.toml").is_none());

    click(&mut harness, "Reload custom presets");

    harness.get_by_label_contains("bad.toml: ");
    assert_eq!(files(dir.path()).len(), 1);
}

#[test]
fn choosing_a_preset_backs_up_a_broken_settings_file() {
    let dir = config_dir();
    let path = dir.path().join("settings.toml");
    fs::write(&path, "schema = [").unwrap();
    let mut harness = open_settings(dir.path(), Platform::Windows);
    click(&mut harness, "Reload custom presets");
    assert_eq!(files(dir.path()), std::slice::from_ref(&path));

    choose(&mut harness, "Linux terminal");

    let backup = dir.path().join("settings.toml.bak");
    assert_eq!(fs::read_to_string(&backup).unwrap(), "schema = [");
    harness.get_by_label_contains(&backup.display().to_string());
    assert!(
        fs::read_to_string(&path)
            .unwrap()
            .contains("linux-terminal")
    );
}

#[test]
fn a_failed_save_keeps_the_preset_and_says_why_once() {
    let dir = config_dir();
    // A directory in the place of the file makes reading and writing fail.
    fs::create_dir(dir.path().join("settings.toml")).unwrap();
    let mut harness = open_settings(dir.path(), Platform::Windows);
    assert_eq!(notices(&harness), 1);

    choose(&mut harness, "macOS");
    choose(&mut harness, "macOS");

    harness.get_by_label_contains("Cannot write settings file");
    assert_eq!(notices(&harness), 2);
    harness.get_by_label_contains("only works on a Mac");
}

#[test]
fn every_action_is_listed_with_its_bindings_or_as_not_set() {
    let dir = config_dir();
    write_preset(dir.path(), "mine.toml", MINE);
    let mut harness = open_settings(dir.path(), Platform::Windows);

    // Windows copies with Ctrl+C only when text is selected.
    harness.get_by_label("when text is selected");
    for &action in Action::ALL {
        assert!(
            harness.query_all_by_label(action.label()).next().is_some(),
            "{}",
            action.label()
        );
    }
    assert!(harness.query_by_label("Not set").is_none());

    choose(&mut harness, "Mine");
    assert_eq!(
        harness.query_all_by_label("Not set").count(),
        Action::ALL.len() - 1
    );
}

#[test]
fn the_tester_takes_a_bound_chord_instead_of_dispatching_it() {
    let catalog = KeymapCatalog::builtin().unwrap();
    let keymap = catalog.iter().next().unwrap();
    let go = |key, focus| {
        let context = KeyContext::default();
        let held = egui::Modifiers::CTRL;
        route(key, held, focus, keymap, Platform::Linux, context)
    };

    assert_eq!(
        go(egui::Key::Comma, Focus::Elsewhere),
        Route::Dispatch(Action::OpenSettings)
    );
    assert_eq!(
        go(egui::Key::Comma, Focus::KeyTester),
        Route::Test("Ctrl+,".parse().unwrap())
    );
}

#[test]
fn nothing_reaches_past_the_smallest_window() {
    let dir = config_dir();
    write_preset(dir.path(), "bad.toml", "schema = 1\n");
    let harness = open_settings(dir.path(), Platform::Windows);

    for label in ["Key tester", "Dismiss", "Ctrl+Shift+Plus"] {
        let right = harness.get_by_label(label).rect().right();
        assert!(right <= WINDOW[0], "{label} ends at {right}");
    }
    let path = harness.get_by_label_contains("Custom presets are read from");
    assert!(path.rect().right() <= WINDOW[0]);
}

mod appearance;
mod commands;
mod files;
mod host_key;
mod hosts;
mod local;
mod palette;
mod presets;
mod reconnect;
mod secrets;
mod session;
mod tabs;
mod trusted;
