//! The command palette: what it finds, choosing, and where the keys go.

use std::sync::Arc;

use cairn_core::keymap::Platform;
use eframe::egui::{Event, Key, Modifiers, Role};
use egui_kittest::kittest::{NodeT as _, Queryable as _};

use super::hosts::{Setup, attach_saved, many, opened, setup, three};
use super::session::{
    App, attach, key_event, requests_paste, select_first_word, terminal_focused, type_key,
};
use super::{CTRL, WINDOW, config_dir, press, shows_heading, start, write_preset};
use crate::session::Phase;
use crate::session::fake::FakeSession;
use crate::terminal_view::TerminalHost as _;

const LARGE: [f32; 2] = [1100.0, 720.0];

/// Three saved hosts, of which the first has a shell on screen, and the palette.
fn palette(size: [f32; 2]) -> (Setup, Arc<FakeSession>) {
    let mut setup = setup(size, three);
    let alpha = setup.hosts[0].clone();
    let fake = attach_saved(&mut setup.harness, &alpha, Phase::Connected);
    setup.harness.step();
    assert!(terminal_focused(&setup.harness));
    press(&mut setup.harness, CTRL, Key::K);
    (setup, fake)
}

fn is_open(harness: &App) -> bool {
    harness.query_by_label("Command palette").is_some()
}

fn type_query(harness: &mut App, text: &str) {
    harness
        .input_mut()
        .events
        .push(Event::Text(text.to_owned()));
    harness.run();
}

fn rows(harness: &App) -> Vec<String> {
    harness
        .query_all_by_role(Role::ListBoxOption)
        .filter_map(|node| node.accesskit_node().label())
        .collect()
}

/// The row that Enter chooses.
fn selected(harness: &App) -> Option<String> {
    harness
        .query_all_by_role(Role::ListBoxOption)
        .find(|node| node.accesskit_node().is_selected() == Some(true))
        .and_then(|node| node.accesskit_node().label())
}

#[test]
fn it_lists_tabs_hosts_and_what_can_be_done_now() {
    let (mut setup, fake) = palette(LARGE);
    let harness = &mut setup.harness;
    assert!(harness.get_by_label("Command palette").is_focused());
    assert_eq!(
        rows(harness)[..5],
        [
            "Alpha",
            "Beta",
            "Gamma",
            "New host",
            "Connect without saving"
        ]
    );
    type_query(harness, "copy");
    assert!(rows(harness).is_empty(), "nothing is selected");
    harness.get_by_label("Nothing found.");
    // Enter without a choice does nothing.
    press(harness, Modifiers::NONE, Key::Enter);
    assert!(is_open(harness));
    press(harness, Modifiers::NONE, Key::Escape);

    fake.output(b"word");
    select_first_word(&fake);
    attach(harness, Phase::Connected);
    harness.run();
    press(harness, CTRL, Key::K);
    assert_eq!(rows(harness)[0], "Alpha", "the other tab");
    type_query(harness, "tab");
    assert_eq!(
        rows(harness),
        ["New tab", "Close tab", "Next tab", "Previous tab", "Alpha"]
    );
    assert_eq!(fake.take_sent(), b"");
}

#[test]
fn escape_and_a_click_outside_give_the_focus_back() {
    let (mut setup, fake) = palette(LARGE);
    let harness = &mut setup.harness;
    type_query(harness, "beta");
    press(harness, Modifiers::NONE, Key::Escape);
    assert!(!is_open(harness));
    harness.step();
    assert!(terminal_focused(harness));
    type_key(harness, Modifiers::NONE, Key::A, "a");
    assert_eq!(fake.take_sent(), b"a");

    press(harness, CTRL, Key::K);
    assert!(rows(harness).len() > 3, "the old query is gone");
    let corner = eframe::egui::pos2(LARGE[0] - 2.0, LARGE[1] - 2.0);
    harness.hover_at(corner);
    harness.run();
    for pressed in [true, false] {
        harness.input_mut().events.push(Event::PointerButton {
            pos: corner,
            button: eframe::egui::PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        });
        harness.step();
    }
    harness.run();
    assert!(!is_open(harness));
    assert_eq!(opened(harness).as_deref(), Some("Alpha"));
}

#[test]
fn enter_opens_a_host_and_the_arrows_go_round() {
    let (mut setup, _fake) = palette(LARGE);
    let harness = &mut setup.harness;
    for (key, expected) in [
        (Key::ArrowDown, "Beta"),
        (Key::ArrowDown, "Gamma"),
        (Key::ArrowUp, "Beta"),
        (Key::ArrowUp, "Alpha"),
        (Key::ArrowUp, "Open settings"),
        (Key::ArrowDown, "Alpha"),
    ] {
        press(harness, Modifiers::NONE, key);
        assert_eq!(selected(harness).as_deref(), Some(expected), "{key:?}");
    }
    press(harness, Modifiers::NONE, Key::ArrowDown);
    // Typing starts at the best fit again.
    type_query(harness, "gam");
    assert_eq!(selected(harness).as_deref(), Some("Gamma"));

    harness.key_press(Key::Enter);
    harness.step();
    harness.step();

    assert!(!is_open(harness));
    assert_eq!(opened(harness).as_deref(), Some("Gamma"));
}

#[test]
fn a_click_chooses_and_the_forms_open() {
    let (mut setup, _fake) = palette(LARGE);
    let harness = &mut setup.harness;
    for (row, heading) in [
        ("New host", "New host"),
        ("Connect without saving", "Connect"),
    ] {
        if !is_open(harness) {
            press(harness, CTRL, Key::K);
        }
        harness
            .get_by_role_and_label(Role::ListBoxOption, row)
            .click();
        harness.run();
        assert!(!is_open(harness));
        assert!(shows_heading(harness, heading), "{row}");
    }
}

#[test]
fn actions_do_what_their_keys_do() {
    let (mut setup, fake) = palette(LARGE);
    let harness = &mut setup.harness;
    type_query(harness, "paste");
    type_key(harness, Modifiers::NONE, Key::Enter, "");
    assert!(requests_paste(harness));
    harness.run();
    super::session::paste(harness, "text");
    assert_eq!(fake.take_sent(), b"text");

    press(harness, CTRL, Key::K);
    type_query(harness, "settings");
    press(harness, Modifiers::NONE, Key::Enter);
    assert!(shows_heading(harness, "Settings"));

    press(harness, CTRL, Key::K);
    type_query(harness, "close tab");
    assert!(rows(harness).is_empty(), "no tab is shown");
}

/// Presses a key, and reports it a few times more as held.
fn hold(harness: &mut App, key: Key) {
    for _ in 0..4 {
        let press = key_event(Modifiers::NONE, key, true);
        harness.input_mut().events.push(press);
        // A keyboard waits a moment before it repeats.
        harness.run();
    }
}

#[test]
fn a_held_key_does_not_reach_the_shell() {
    for (query, key) in [("reset zoom", Key::Enter), ("", Key::Escape)] {
        let (mut setup, fake) = palette(LARGE);
        let harness = &mut setup.harness;
        type_query(harness, query);

        hold(harness, key);
        assert!(!is_open(harness));
        assert!(terminal_focused(harness));
        assert_eq!(fake.take_sent(), b"", "{key:?}");

        // Pressed again, it is meant for the shell.
        let release = key_event(Modifiers::NONE, key, false);
        harness.input_mut().events.push(release);
        harness.step();
        type_key(harness, Modifiers::NONE, key, "");
        assert_ne!(fake.take_sent(), b"", "{key:?}");
    }
}

#[test]
fn a_question_waits_until_the_palette_is_closed() {
    let mut setup = setup(LARGE, three);
    let harness = &mut setup.harness;
    let fake = attach(harness, Phase::LoggingIn);
    harness.run();
    press(harness, CTRL, Key::K);
    fake.set_phase(super::tabs::question());
    harness.run();
    type_query(harness, "sesame");
    assert!(is_open(harness));
    assert!(harness.query_by_role(Role::PasswordInput).is_none());

    press(harness, Modifiers::NONE, Key::Escape);

    let field = harness.get_by_role(Role::PasswordInput);
    assert!(field.is_focused());
    assert_eq!(field.value().unwrap_or_default(), "");
    assert!(fake.secret_answers().is_empty());
}

#[test]
fn every_preset_opens_it_and_vim_keeps_its_key() {
    let dir = config_dir();
    write_preset(
        dir.path(),
        "mine.toml",
        "schema = 1\nlabel = \"Mine\"\n[[bindings]]\naction = \"command-palette\"\nkeys = [\"F1\"]\n",
    );
    for (preset, held, key) in [
        ("windows", CTRL, Key::K),
        ("windows", CTRL | Modifiers::SHIFT, Key::P),
        ("linux-terminal", CTRL | Modifiers::SHIFT, Key::P),
        ("macos", Modifiers::MAC_CMD, Key::K),
        ("macos", Modifiers::MAC_CMD | Modifiers::SHIFT, Key::P),
        ("vim-friendly", CTRL | Modifiers::SHIFT, Key::K),
        ("vim-friendly", CTRL | Modifiers::SHIFT, Key::P),
        ("mine", Modifiers::NONE, Key::F1),
    ] {
        let settings = format!("schema = 1\nkeymap-preset = \"{preset}\"\n");
        std::fs::write(dir.path().join("settings.toml"), settings).unwrap();
        let mut harness = start(dir.path(), Platform::Windows);
        let fake = attach(&mut harness, Phase::Connected);
        harness.run();
        harness.step();
        if matches!(preset, "vim-friendly" | "linux-terminal") {
            type_key(&mut harness, CTRL, Key::K, "");
            assert_eq!(fake.take_sent(), b"\x0b");
        }
        press(&mut harness, held, key);
        assert!(is_open(&harness), "{preset}");
        assert_eq!(fake.take_sent(), b"", "{preset}");
    }
}

#[test]
fn an_editor_gets_ctrl_k_and_the_other_key_still_opens_it() {
    let dir = config_dir();
    let mut harness = start(dir.path(), Platform::Windows);
    let fake = attach(&mut harness, Phase::Connected);
    harness.run();
    harness.step();
    fake.terminal().advance(b"\x1b[?1049h");
    type_key(&mut harness, CTRL, Key::K, "");
    assert_eq!(fake.take_sent(), b"\x0b");
    assert!(!is_open(&harness));
    press(&mut harness, CTRL | Modifiers::SHIFT, Key::P);
    assert!(is_open(&harness));
    assert_eq!(fake.take_sent(), b"");
    press(&mut harness, Modifiers::NONE, Key::Escape);

    // Back at the prompt.
    fake.terminal().advance(b"\x1b[?1049l");
    press(&mut harness, CTRL, Key::K);
    assert!(is_open(&harness));
}

#[test]
fn it_fits_and_scrolls_with_many_hosts() {
    for size in [WINDOW, LARGE] {
        let mut setup = setup(size, many(200));
        let harness = &mut setup.harness;
        press(harness, CTRL, Key::K);
        let shown = rows(harness).len();
        assert!(shown < 20, "only what is in view is drawn: {shown}");

        for (key, times) in [(Key::ArrowUp, 1), (Key::ArrowDown, 1), (Key::ArrowDown, 25)] {
            for _ in 0..times {
                press(harness, Modifiers::NONE, key);
            }
            let row = harness
                .query_all_by_role(Role::ListBoxOption)
                .find(|node| node.accesskit_node().is_selected() == Some(true))
                .unwrap_or_else(|| panic!("{key:?} {times} in {size:?}"));
            let rect = row.rect();
            let field = harness.get_by_label("Command palette").rect();
            assert!(
                rect.top() >= field.bottom() && rect.bottom() <= size[1],
                "{rect:?} in {size:?}"
            );
            assert!(rect.left() >= 0.0 && rect.right() <= size[0]);
        }
        type_query(harness, "host 199");
        assert_eq!(rows(harness), ["Host 199"]);
    }
}
