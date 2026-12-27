//! Suggested, unknown, and remembered commands on screen, without a server.

use cairn_core::keymap::Platform;
use cairn_core::suggest::LineHint;
use cairn_core::terminal::CellPosition;
use eframe::egui::{Key, Modifiers, Role};
use egui_kittest::kittest::{NodeT as _, Queryable as _};

use super::appearance::choose;
use super::hosts::{LARGE, click_button, setup, three};
use super::session::{App, attach, select_first_word, type_key};
use super::{config_dir, shows_heading, start, write_preset};
use crate::session::Phase;
use crate::session::fake::FakeSession;

fn suggest(fake: &FakeSession, rest: &str) {
    *fake.hint.lock().unwrap() = LineHint {
        suggestion: Some(rest.to_owned()),
        unknown: vec![CellPosition { column: 0, row: 0 }],
    };
}

fn sent(harness: &mut App, fake: &FakeSession, held: Modifiers, key: Key) -> String {
    type_key(harness, held, key, "");
    String::from_utf8(fake.take_sent()).unwrap()
}

#[test]
fn the_keys_take_a_suggestion_only_if_there_is_one() {
    for platform in [Platform::Windows, Platform::MacOs, Platform::Linux] {
        let dir = config_dir();
        let mut harness = start(dir.path(), platform);
        let fake = attach(&mut harness, Phase::Connected);
        harness.run();
        harness.step();
        for (held, key, taken, usual) in [
            (Modifiers::NONE, Key::ArrowRight, "All:tatus", "\x1b[C"),
            (Modifiers::NONE, Key::End, "All:tatus", "\x1b[F"),
            (Modifiers::ALT, Key::ArrowRight, "Word:tatus", "\x1b[1;3C"),
        ] {
            suggest(&fake, "tatus");
            assert_eq!(sent(&mut harness, &fake, held, key), taken, "{key:?}");
            assert_eq!(sent(&mut harness, &fake, held, key), usual, "{key:?}");
        }
        // Every other key goes on as always, Enter first of all.
        for (key, usual) in [
            (Key::Enter, "\r"),
            (Key::Tab, "\t"),
            (Key::ArrowLeft, "\x1b[D"),
            (Key::ArrowUp, "\x1b[A"),
        ] {
            suggest(&fake, "tatus");
            assert_eq!(sent(&mut harness, &fake, Modifiers::NONE, key), usual);
        }
    }
}

#[test]
fn another_key_can_be_chosen() {
    let dir = config_dir();
    write_preset(
        dir.path(),
        "mine.toml",
        "schema = 1\nlabel = \"Mine\"\n[[bindings]]\naction = \"take-suggestion\"\n\
         keys = [\"Tab\"]\nwhen = \"suggestion\"\n",
    );
    std::fs::write(
        dir.path().join("settings.toml"),
        "schema = 1\nkeymap-preset = \"mine\"\n",
    )
    .unwrap();
    let mut harness = start(dir.path(), Platform::Windows);
    let fake = attach(&mut harness, Phase::Connected);
    harness.run();
    harness.step();
    suggest(&fake, "tatus");
    assert_eq!(
        sent(&mut harness, &fake, Modifiers::NONE, Key::ArrowRight),
        "\x1b[C"
    );
    assert_eq!(
        sent(&mut harness, &fake, Modifiers::NONE, Key::Tab),
        "All:tatus"
    );
    assert_eq!(sent(&mut harness, &fake, Modifiers::NONE, Key::Tab), "\t");
}

#[test]
fn a_suggestion_is_no_part_of_the_text() {
    let dir = config_dir();
    let mut harness = start(dir.path(), Platform::Windows);
    let fake = attach(&mut harness, Phase::Connected);
    fake.output(b"$ git s");
    suggest(&fake, "tatus");
    harness.run();
    harness.step();
    let terminal = harness.get_by_role_and_label(Role::Terminal, "Terminal");
    let text = terminal.accesskit_node().value().unwrap_or_default();
    assert_eq!(text, "$ git s");
    // Not in what is copied either.
    select_first_word(&fake);
    assert!(!fake_selection(&fake).contains("tatus"));
}

fn fake_selection(fake: &FakeSession) -> String {
    use crate::terminal_view::TerminalHost as _;
    fake.terminal().selected_text().unwrap_or_default()
}

#[test]
fn the_choices_are_saved() {
    let dir = config_dir();
    let mut harness = start(dir.path(), Platform::Windows);
    let labels = [
        "Suggest commands",
        "Show unknown commands in red",
        "Remember commands",
        "Start fish if the server has it",
    ];
    for label in labels {
        choose(&mut harness, Role::CheckBox, label);
    }
    // Everything but fish is on at first.
    let is_other = |harness: &App| {
        let options = harness.state().preferences.commands();
        !(options.suggest || options.mark_unknown || options.remember) && options.start_fish
    };
    assert!(is_other(&harness));
    drop(harness);
    let saved = std::fs::read_to_string(dir.path().join("settings.toml")).unwrap();
    for name in [
        "suggest-commands = false",
        "mark-unknown-commands = false",
        "remember-commands = false",
        "start-fish = true",
    ] {
        assert!(saved.contains(name), "{saved}");
    }
    assert!(is_other(&start(dir.path(), Platform::Windows)));
}

#[test]
fn forgetting_asks_first() {
    let mut setup = setup(LARGE, three);
    let harness = &mut setup.harness;
    click_button(harness, "More actions for Beta");
    click_button(harness, "Forget commands");
    assert!(shows_heading(harness, "Forget the commands of Beta?"));
    click_button(harness, "Cancel");
    assert!(!shows_heading(harness, "Forget the commands of Beta?"));
    click_button(harness, "More actions for Beta");
    click_button(harness, "Forget commands");
    click_button(harness, "Forget");
    assert!(!shows_heading(harness, "Forget the commands of Beta?"));
    assert!(harness.state().saved.forget.is_none());

    choose(harness, Role::Button, "Forget all commands");
    assert!(shows_heading(
        harness,
        "Forget the commands of all servers?"
    ));
    click_button(harness, "Forget");
    assert!(harness.state().saved.forget.is_none());
}
