//! Several tabs: showing, closing, and what must never reach the wrong one.

use std::sync::Arc;
use std::time::{Duration, Instant};

use cairn_core::keymap::Platform;
use cairn_core::secrets::SecretKind;
use cairn_core::session::{AskReason, SecretQuestion};
use eframe::egui::{
    Event, Key, Modifiers, PointerButton, RawInput, Role, ViewportCommand, ViewportEvent,
    ViewportId, pos2, vec2,
};
use egui_kittest::kittest::{NodeT as _, Queryable as _};

use super::hosts::{click_button, setup};
use super::session::{
    App, attach, key_event, open_form, paste, requests_paste, terminal_focused, type_key,
};
use super::{CTRL, CairnApp, WINDOW, config_dir, press, shows_heading, start};
use crate::app::Screen;
use crate::session::Phase;
use crate::session::fake::FakeSession;
use crate::tabs::{Tab, TabId};
use crate::terminal_view::TerminalHost as _;

const CTRL_SHIFT: Modifiers = Modifiers {
    ctrl: true,
    shift: true,
    ..CTRL
};

struct Setup {
    harness: App,
    fakes: Vec<Arc<FakeSession>>,
    ids: Vec<TabId>,
    _dir: tempfile::TempDir,
}

/// An app with a connected tab for each of `count`, of which the last is shown.
fn tabs(count: usize) -> Setup {
    let dir = config_dir();
    let mut harness = start(dir.path(), Platform::Windows);
    let fakes = (0..count)
        .map(|_| attach(&mut harness, Phase::Connected))
        .collect();
    let ids = harness.state().tabs.iter().map(Tab::id).collect();
    harness.run();
    harness.step();
    Setup {
        harness,
        fakes,
        ids,
        _dir: dir,
    }
}

impl Setup {
    fn shown(&self) -> Option<usize> {
        let shown = self.harness.state().shown_tab()?.id();
        self.ids.iter().position(|id| *id == shown)
    }

    fn sent(&self) -> Vec<String> {
        self.fakes
            .iter()
            .map(|fake| String::from_utf8(fake.take_sent()).unwrap())
            .collect()
    }
}

pub(super) fn question() -> Phase {
    let question =
        SecretQuestion::new(SecretKind::Password, None, AskReason::NotSaved, false, None);
    Phase::AskSecret(Arc::new(question))
}

fn node<'a>(harness: &'a App, name: &'a str) -> egui_kittest::Node<'a> {
    harness.get_by_role_and_label(Role::Tab, name)
}

fn description(harness: &App, name: &str) -> Option<String> {
    node(harness, name).accesskit_node().description()
}

fn has_dialog(harness: &App) -> bool {
    harness.state().dialog.is_some()
}

#[test]
fn the_keys_open_walk_and_close() {
    let mut setup = tabs(3);
    assert_eq!(setup.shown(), Some(2));
    for (held, key, shown) in [
        (CTRL, Key::Tab, Some(0)),
        (CTRL, Key::Tab, Some(1)),
        (CTRL_SHIFT, Key::Tab, Some(0)),
        (CTRL_SHIFT, Key::Tab, Some(2)),
        (CTRL, Key::Tab, Some(0)),
        // The tab to the right comes next, and at the end the one to the left.
        (CTRL_SHIFT, Key::W, Some(1)),
        (CTRL, Key::Tab, Some(2)),
        (CTRL_SHIFT, Key::W, Some(1)),
        (CTRL_SHIFT, Key::W, None),
        // Without a tab nothing happens.
        (CTRL_SHIFT, Key::W, None),
        (CTRL, Key::Tab, None),
    ] {
        press(&mut setup.harness, held, key);
        assert_eq!(setup.shown(), shown, "{held:?} {key:?}");
        setup.harness.step();
        assert_eq!(terminal_focused(&setup.harness), shown.is_some());
    }
    assert!(shows_heading(&setup.harness, "Hosts"));
    assert_eq!(setup.sent(), ["", "", ""]);
}

#[test]
fn from_another_screen_the_keys_lead_to_the_first_or_last_tab() {
    let mut setup = tabs(3);
    for (held, shown) in [(CTRL, 0), (CTRL_SHIFT, 2)] {
        press(&mut setup.harness, CTRL, Key::Comma);
        assert_eq!(setup.shown(), None);
        // There is no tab on screen to close.
        press(&mut setup.harness, CTRL_SHIFT, Key::W);
        press(&mut setup.harness, held, Key::Tab);
        assert_eq!(setup.shown(), Some(shown));
    }
}

#[test]
fn holding_the_keys_closes_one_tab() {
    let mut setup = tabs(3);
    for repeat in [false, true, true] {
        setup.harness.input_mut().events.push(Event::Key {
            key: Key::W,
            physical_key: None,
            pressed: true,
            repeat,
            modifiers: CTRL_SHIFT,
        });
        setup.harness.run();
    }
    assert_eq!(setup.harness.state().tabs.iter().count(), 2);
    assert_eq!(setup.sent(), ["", "", ""]);
}

#[test]
fn a_new_tab_starts_with_the_search_field() {
    let mut setup = setup(WINDOW, |_| {
        vec![super::hosts::password_host("Web", "web.example")]
    });
    let harness = &mut setup.harness;
    let fake = attach(harness, Phase::Connected);
    harness.run();
    harness.step();

    // What is typed right after the keys is already for the search.
    let events = &mut harness.input_mut().events;
    events.push(key_event(CTRL_SHIFT, Key::T, true));
    events.push(key_event(Modifiers::NONE, Key::W, true));
    events.push(Event::Text("w".to_owned()));
    harness.run();
    harness
        .input_mut()
        .events
        .push(Event::Text("eb".to_owned()));
    harness.run();

    assert!(shows_heading(harness, "Hosts"));
    let search = harness.get_by_role_and_label(Role::TextInput, "Search hosts");
    assert!(search.is_focused());
    assert_eq!(search.value().as_deref(), Some("web"));
    assert_eq!(fake.take_sent(), b"");
}

#[test]
fn a_new_tab_forgets_a_typed_password() {
    let mut setup = tabs(1);
    let harness = &mut setup.harness;
    click_button(harness, "Hosts");
    open_form(harness);
    harness.get_by_role(Role::PasswordInput).scroll_to_me();
    harness.run();
    harness.get_by_role(Role::PasswordInput).click();
    harness.run();
    harness.get_by_role(Role::PasswordInput).type_text("sesame");
    harness.run();
    assert!(harness.state().form.holds_secrets());

    press(harness, CTRL_SHIFT, Key::T);

    assert!(!harness.state().form.holds_secrets());
    assert!(!shows_heading(harness, "Connect"));
}

#[test]
fn the_mouse_shows_and_closes_tabs() {
    let mut setup = tabs(3);
    let harness = &mut setup.harness;
    node(harness, "me@example.org").click();
    harness.run();
    assert_eq!(setup.shown(), Some(0));

    // Closing another tab leaves the shown one.
    let harness = &mut setup.harness;
    click_button(harness, "Close me@example.org (2)");
    assert_eq!(setup.shown(), Some(0));
    assert_eq!(setup.harness.state().tabs.iter().count(), 2);

    let harness = &mut setup.harness;
    node(harness, "me@example.org (3)").click_button(PointerButton::Middle);
    harness.run();
    assert_eq!(setup.shown(), Some(0));
    assert_eq!(setup.harness.state().tabs.iter().count(), 1);

    click_button(&mut setup.harness, "Close me@example.org");
    assert_eq!(setup.shown(), None);
    assert!(setup.harness.query_by_role(Role::Tab).is_none());
}

#[test]
fn input_reaches_only_the_shown_tab() {
    let mut setup = tabs(2);
    type_key(&mut setup.harness, Modifiers::NONE, Key::A, "a");
    assert_eq!(setup.sent(), ["", "a"]);

    // Also when it comes in the same frame as the switch.
    let events = &mut setup.harness.input_mut().events;
    events.push(Event::Text("b".to_owned()));
    events.push(key_event(CTRL, Key::Tab, true));
    events.push(key_event(Modifiers::NONE, Key::C, true));
    events.push(Event::Text("c".to_owned()));
    setup.harness.run();
    assert_eq!(setup.sent(), ["c", "b"]);
}

#[test]
fn the_clipboard_goes_to_the_tab_that_asked() {
    let mut setup = tabs(2);
    let events = &mut setup.harness.input_mut().events;
    events.push(key_event(CTRL, Key::V, true));
    setup.harness.step();
    assert!(requests_paste(&setup.harness));

    // The text arrives only after the user has gone to another tab.
    press(&mut setup.harness, CTRL, Key::Tab);
    paste(&mut setup.harness, "secret");
    assert_eq!(setup.sent(), ["", ""]);

    press(&mut setup.harness, CTRL, Key::V);
    paste(&mut setup.harness, "meant");
    assert_eq!(setup.sent(), ["meant", ""]);
}

#[test]
fn lines_that_wait_belong_to_their_tab() {
    let mut setup = tabs(2);
    paste(&mut setup.harness, "one\ntwo");
    assert!(shows_heading(&setup.harness, "Paste 2 lines?"));
    // The dialog keeps the tab: neither keys nor the mouse lead away.
    press(&mut setup.harness, CTRL, Key::Tab);
    press(&mut setup.harness, CTRL_SHIFT, Key::W);
    node(&setup.harness, "me@example.org").click();
    setup.harness.run();
    assert_eq!(setup.shown(), Some(1));

    // Even if the app itself went elsewhere, it would wait there.
    let first = setup.ids[0];
    setup.harness.state_mut().show_screen(Screen::Tab(first));
    setup.harness.run();
    assert!(!has_dialog(&setup.harness));
    let second = setup.ids[1];
    setup.harness.state_mut().show_screen(Screen::Tab(second));
    setup.harness.run();
    click_button(&mut setup.harness, "Paste");
    assert_eq!(setup.sent(), ["", "one\rtwo"]);
}

#[test]
fn a_hidden_tab_asks_only_once_it_is_shown() {
    let mut setup = tabs(2);
    setup.fakes[0].set_phase(question());
    setup.harness.run();

    assert_eq!(setup.shown(), Some(1));
    assert!(!has_dialog(&setup.harness));
    assert!(setup.harness.query_by_role(Role::PasswordInput).is_none());
    assert_eq!(
        description(&setup.harness, "me@example.org").as_deref(),
        Some("needs an answer")
    );
    type_key(&mut setup.harness, Modifiers::NONE, Key::A, "a");
    assert_eq!(setup.sent(), ["", "a"]);

    // What is typed in the frame of the switch does not answer it.
    let events = &mut setup.harness.input_mut().events;
    events.push(key_event(CTRL, Key::Tab, true));
    events.push(key_event(Modifiers::NONE, Key::Enter, true));
    events.push(key_event(Modifiers::NONE, Key::Enter, false));
    setup.harness.run();
    assert!(has_dialog(&setup.harness));
    assert!(setup.fakes[0].secret_answers().is_empty());
    setup
        .harness
        .get_by_role(Role::PasswordInput)
        .type_text("sesame");
    setup.harness.run();
    press(&mut setup.harness, Modifiers::NONE, Key::Enter);
    assert_eq!(setup.fakes[0].secret_answers(), [Some(false)]);
    assert!(setup.fakes[1].secret_answers().is_empty());
    assert_eq!(setup.sent(), ["", ""]);
}

#[test]
fn refusing_to_log_in_closes_the_tab() {
    let mut setup = tabs(1);
    let asking = attach(&mut setup.harness, question());
    setup.harness.run();

    press(&mut setup.harness, Modifiers::NONE, Key::Escape);

    assert_eq!(asking.secret_answers(), [None]);
    assert_eq!(setup.shown(), Some(0));
    assert_eq!(setup.harness.state().tabs.iter().count(), 1);
}

#[test]
fn nothing_but_the_user_changes_the_shown_tab() {
    for phase in [
        Phase::Connecting,
        Phase::LoggingIn,
        question(),
        Phase::Connected,
        Phase::Over("Gone.".to_owned()),
        Phase::Failed("Gone.".to_owned()),
        Phase::ByUser,
    ] {
        // In a hidden tab.
        let mut setup = tabs(3);
        setup.fakes[0].set_phase(phase.clone());
        setup.harness.run();
        assert_eq!(setup.shown(), Some(2), "{phase:?}");

        // In the shown tab. A tab that goes away does not lead to another shell.
        setup.fakes[2].set_phase(phase.clone());
        setup.harness.run();
        let expected = (phase != Phase::ByUser).then_some(2);
        assert_eq!(setup.shown(), expected, "{phase:?}");
    }
}

#[test]
fn new_output_is_marked_until_the_tab_is_shown() {
    let mut setup = tabs(2);
    setup.fakes[0].output(b"hello");
    setup.fakes[1].output(b"hello");
    setup.harness.run();
    let marks = |harness: &App| {
        ["me@example.org", "me@example.org (2)"].map(|name| description(harness, name))
    };
    assert_eq!(marks(&setup.harness), [Some("new output".to_owned()), None]);

    press(&mut setup.harness, CTRL, Key::Tab);
    assert_eq!(marks(&setup.harness), [None, None]);

    setup.fakes[1].set_phase(Phase::Over("Gone.".to_owned()));
    setup.harness.run();
    assert_eq!(marks(&setup.harness), [None, Some("ended".to_owned())]);
}

#[test]
fn all_shells_get_the_size_of_the_shown_one() {
    let mut setup = tabs(3);
    setup.fakes[0].set_phase(Phase::Over("Gone.".to_owned()));
    setup.harness.run();
    let before = setup.fakes[0].terminal().size();

    setup.harness.set_size(vec2(1100.0, 720.0));
    setup.harness.run();

    let size = setup.fakes[2].terminal().size();
    assert_ne!(size, before);
    assert_eq!(setup.fakes[1].terminal().size(), size);
    assert_eq!(setup.fakes[0].terminal().size(), before, "it is over");

    // Switching needs no other size.
    let count = setup.fakes[1].resizes().len();
    press(&mut setup.harness, CTRL_SHIFT, Key::Tab);
    assert_eq!(setup.shown(), Some(1));
    assert_eq!(setup.fakes[1].resizes().len(), count);
}

#[test]
fn many_tabs_scroll_and_the_shown_one_is_in_view() {
    for size in [WINDOW, [1100.0, 720.0]] {
        let mut setup = tabs(30);
        setup.harness.set_size(size.into());
        setup.harness.run();
        for (key, name) in [
            (None, "me@example.org (30)"),
            (Some(CTRL), "me@example.org"),
            (Some(CTRL_SHIFT), "me@example.org (30)"),
        ] {
            if let Some(held) = key {
                press(&mut setup.harness, held, Key::Tab);
                setup.harness.run();
            }
            let rect = node(&setup.harness, name).rect();
            assert!(
                rect.left() >= 200.0 && rect.right() <= size[0],
                "{name} at {rect:?} in {size:?}"
            );
        }
    }
}

/// Asks the window to close, as its close button does. Returns whether it would.
fn close_window(harness: &mut App) -> bool {
    let input = harness.input_mut();
    let root = input.viewports.entry(ViewportId::ROOT).or_default();
    root.events.push(ViewportEvent::Close);
    harness.step();
    let closes = !commands(harness).contains(&ViewportCommand::CancelClose);
    if let Some(root) = harness.input_mut().viewports.get_mut(&ViewportId::ROOT) {
        root.events.clear();
    }
    harness.run();
    closes
}

fn commands(harness: &App) -> Vec<ViewportCommand> {
    harness.output().viewport_output[&ViewportId::ROOT]
        .commands
        .clone()
}

#[test]
fn closing_the_window_asks_only_while_shells_run() {
    let mut setup = tabs(3);
    setup.fakes[0].set_phase(question());
    assert!(!close_window(&mut setup.harness));
    assert!(shows_heading(&setup.harness, "Close Cairn?"));
    setup
        .harness
        .get_by_label("2 shells are still running. They end if you close the window.");

    // "Cancel" has the focus, and the terminal gets it back.
    press(&mut setup.harness, Modifiers::NONE, Key::Enter);
    assert!(!has_dialog(&setup.harness));
    setup.harness.step();
    assert!(terminal_focused(&setup.harness));
    assert_eq!(setup.sent(), ["", "", ""]);

    // The state is read again: this one has ended since the last frame.
    setup.fakes[2].set_phase(Phase::Over("Gone.".to_owned()));
    assert!(!close_window(&mut setup.harness));
    setup
        .harness
        .get_by_label("1 shell is still running. It ends if you close the window.");
    press(&mut setup.harness, Modifiers::NONE, Key::Escape);

    setup.fakes[1].set_phase(Phase::Over("Gone.".to_owned()));
    assert!(close_window(&mut setup.harness));
    assert!(!has_dialog(&setup.harness));
}

#[test]
fn the_window_closes_once_the_user_agrees() {
    let mut setup = tabs(1);
    assert!(!close_window(&mut setup.harness));
    let button = setup
        .harness
        .get_by_role_and_label(Role::Button, "Close Cairn");
    button.click();
    setup.harness.step();
    assert!(commands(&setup.harness).contains(&ViewportCommand::Close));
    assert!(close_window(&mut setup.harness));
}

#[test]
fn the_question_about_closing_comes_before_any_other() {
    let mut setup = tabs(1);
    let asking = attach(&mut setup.harness, question());
    setup.harness.run();
    setup
        .harness
        .get_by_role(Role::PasswordInput)
        .type_text("sesame");
    setup.harness.run();

    assert!(!close_window(&mut setup.harness));
    assert!(shows_heading(&setup.harness, "Close Cairn?"));
    assert!(setup.harness.query_by_role(Role::PasswordInput).is_none());
    press(&mut setup.harness, Modifiers::NONE, Key::Escape);

    // The first question is back, without what was typed.
    let field = setup.harness.get_by_role(Role::PasswordInput);
    assert_eq!(field.value().unwrap_or_default(), "");
    assert!(asking.secret_answers().is_empty());
}

#[test]
fn a_minimized_window_comes_back_to_ask() {
    let mut setup = tabs(1);
    let ctx = setup.harness.ctx.clone();
    let mut input = RawInput::default();
    let root = input.viewports.entry(ViewportId::ROOT).or_default();
    root.minimized = Some(true);
    root.events.push(ViewportEvent::Close);

    // What eframe does while nothing can be seen: only `logic` runs.
    let app = setup.harness.state_mut();
    let output = ctx.run_logic(&input, |ctx| app.logic_without_frame(ctx));

    let commands = &output.viewport_commands[&ViewportId::ROOT];
    for command in [
        ViewportCommand::CancelClose,
        ViewportCommand::Minimized(false),
        ViewportCommand::Focus,
    ] {
        assert!(commands.contains(&command), "{command:?}");
    }
    setup.harness.run();
    assert!(shows_heading(&setup.harness, "Close Cairn?"));
}

#[test]
fn the_app_knows_its_shown_tab() {
    let setup = tabs(2);
    let app: &CairnApp = setup.harness.state();
    assert_eq!(app.screen, Screen::Tab(setup.ids[1]));
    assert!(!setup.fakes[0].is_shown() && setup.fakes[1].is_shown());
}

#[test]
fn a_mouse_button_does_not_stay_down_in_a_tab_that_is_left() {
    let mut setup = tabs(2);
    for fake in &setup.fakes {
        fake.output(b"\x1b[?1003h\x1b[?1006h");
    }
    let at = pos2(500.0, 300.0);
    setup.harness.hover_at(at);
    setup.harness.run();
    setup.sent();
    let button = |pressed| Event::PointerButton {
        pos: at,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    };
    setup.harness.input_mut().events.push(button(true));
    setup.harness.run();
    let sent = setup.sent();
    assert!(sent[0].is_empty() && sent[1].starts_with("\x1b[<0;"));

    press(&mut setup.harness, CTRL, Key::Tab);
    assert_eq!(setup.shown(), Some(0));
    let sent = setup.sent();
    assert!(sent[1].ends_with('m'), "{sent:?}");
    assert!(!sent[0].contains("\x1b[<0;"), "{sent:?}");

    // The other program never saw the press, so it does not see the release.
    setup.harness.input_mut().events.push(button(false));
    setup.harness.run();
    assert_eq!(setup.sent(), ["", ""]);
}

/// Not part of the normal run, because times depend on the machine:
///
/// ```text
/// cargo test --release -p cairn-app -- --ignored frame_time --nocapture
/// ```
#[test]
#[ignore = "a measurement"]
fn frame_time_with_20_tabs() {
    for count in [1, 20] {
        let mut setup = tabs(count);
        // Room for at least 200 columns and 60 rows.
        setup.harness.set_size(vec2(2000.0, 1300.0));
        setup.harness.run();
        let size = setup.fakes[count - 1].terminal().size();
        assert!(size.columns() >= 200 && size.rows() >= 60, "{size:?}");
        let line: String = (0..size.columns())
            .map(|column| char::from(b'!' + (column % 90) as u8))
            .collect();
        for fake in &setup.fakes {
            for row in 0..size.rows() {
                fake.output(format!("\x1b[{}m{line}", 31 + row % 7).as_bytes());
            }
        }
        setup.harness.run();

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
            "{count} tabs, {size:?}: frame median {:?}, 99th percentile {:?}",
            times[150], times[297]
        );
    }
}
