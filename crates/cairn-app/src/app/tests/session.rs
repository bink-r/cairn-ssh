//! The session screen, the connect form, and the dialogs, without a server.

use std::net::TcpListener;
use std::sync::Arc;
use std::thread::sleep;
use std::time::{Duration, Instant};

use cairn_core::keymap::Platform;
use cairn_core::terminal::{CellPosition, CellSide, SelectionKind, TerminalSize};
use eframe::egui::{self, Event, Key, Modifiers, OutputCommand, Role, ViewportCommand, vec2};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable as _;

use super::{CTRL, CairnApp, choose, click, config_dir, press, shows_heading, start, write_preset};
use crate::session::Phase;
use crate::session::fake::FakeSession;
use crate::terminal_view::{self, TerminalHost as _};

pub(super) type App = Harness<'static, CairnApp>;

/// An app showing a connected stand-in session, with the terminal focused.
fn connected(platform: Platform) -> (App, Arc<FakeSession>, tempfile::TempDir) {
    let dir = config_dir();
    let mut harness = start(dir.path(), platform);
    let fake = attach(&mut harness, Phase::Connected);
    // Focus, and then the lock on the focus.
    harness.run();
    harness.step();
    assert!(terminal_focused(&harness));
    (harness, fake, dir)
}

pub(super) fn attach(harness: &mut App, phase: Phase) -> Arc<FakeSession> {
    let fake = Arc::new(FakeSession::new(phase));
    harness.state_mut().attach(Arc::clone(&fake));
    fake
}

pub(super) fn terminal_focused(harness: &App) -> bool {
    harness
        .ctx
        .memory(|memory| memory.has_focus(terminal_view::id()))
}

pub(super) fn key_event(held: Modifiers, key: Key, pressed: bool) -> Event {
    Event::Key {
        key,
        physical_key: None,
        pressed,
        repeat: false,
        modifiers: held,
    }
}

/// One key press as the window system reports it: the key and the text it
/// types arrive in the same frame.
pub(super) fn type_key(harness: &mut App, held: Modifiers, key: Key, text: &str) {
    let events = &mut harness.input_mut().events;
    events.push(key_event(held, key, true));
    if !text.is_empty() {
        events.push(Event::Text(text.to_owned()));
    }
    events.push(key_event(held, key, false));
    harness.step();
}

fn copied(harness: &App) -> Option<String> {
    harness
        .output()
        .platform_output
        .commands
        .iter()
        .find_map(|command| match command {
            OutputCommand::CopyText(text) => Some(text.clone()),
            _ => None,
        })
}

pub(super) fn requests_paste(harness: &App) -> bool {
    harness
        .output()
        .viewport_output
        .values()
        .flat_map(|viewport| &viewport.commands)
        .any(|command| *command == ViewportCommand::RequestPaste)
}

pub(super) fn select_first_word(fake: &FakeSession) {
    let start = CellPosition { column: 0, row: 0 };
    fake.terminal()
        .start_selection(SelectionKind::Words, start, CellSide::Left);
}

pub(super) fn paste(harness: &mut App, text: &str) {
    harness
        .input_mut()
        .events
        .push(Event::Paste(text.to_owned()));
    harness.run();
}

#[test]
fn keys_and_text_reach_the_shell_once() {
    let (mut harness, fake, _dir) = connected(Platform::Windows);
    let none = Modifiers::NONE;
    for (held, key, text, expected) in [
        (none, Key::A, "a", "a"),
        (Modifiers::SHIFT, Key::A, "A", "A"),
        (none, Key::Enter, "", "\r"),
        (none, Key::Tab, "", "\t"),
        (Modifiers::SHIFT, Key::Tab, "", "\x1b[Z"),
        (none, Key::Space, " ", " "),
        (CTRL, Key::Space, "", "\0"),
        (none, Key::Backspace, "", "\x7f"),
        (none, Key::Escape, "", "\x1b"),
        (none, Key::ArrowUp, "", "\x1b[A"),
        (none, Key::ArrowLeft, "", "\x1b[D"),
        (CTRL, Key::C, "", "\x03"),
        (CTRL, Key::D, "", "\x04"),
        (Modifiers::ALT, Key::X, "x", "\x1bx"),
        (Modifiers::ALT, Key::Enter, "", "\x1b\r"),
        // A dead key types nothing; the next key types the composed letter.
        (none, Key::Quote, "", ""),
        (none, Key::E, "é", "é"),
        // AltGr is reported without modifiers.
        (none, Key::Num5, "€", "€"),
    ] {
        type_key(&mut harness, held, key, text);
        assert_eq!(
            String::from_utf8(fake.take_sent()).unwrap(),
            expected,
            "{held:?} {key:?}"
        );
        assert!(terminal_focused(&harness), "after {held:?} {key:?}");
    }

    let commit = egui::ImeEvent::Commit("日本".to_owned());
    harness.input_mut().events.push(Event::Ime(commit));
    harness.step();
    assert_eq!(fake.take_sent(), "日本".as_bytes());
}

#[test]
fn option_composes_characters_on_macos() {
    let (mut harness, fake, _dir) = connected(Platform::MacOs);

    type_key(&mut harness, Modifiers::ALT, Key::E, "€");

    assert_eq!(fake.take_sent(), "€".as_bytes());
}

#[test]
fn a_bound_key_does_not_also_type_its_text() {
    let dir = config_dir();
    write_preset(
        dir.path(),
        "mine.toml",
        "schema = 1\nlabel = \"Mine\"\n[[bindings]]\naction = \"zoom-in\"\nkeys = [\"Alt+Z\"]\n",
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
    let before = fake.terminal().size();

    type_key(&mut harness, Modifiers::ALT, Key::Z, "z");
    harness.run();

    assert_eq!(fake.take_sent(), b"");
    assert!(fake.terminal().size().columns() < before.columns());
}

#[test]
fn typing_jumps_to_the_newest_output() {
    let (mut harness, fake, _dir) = connected(Platform::Windows);
    fake.output("line\r\n".repeat(100).as_bytes());
    fake.terminal().scroll(cairn_core::terminal::Scroll::Top);

    type_key(&mut harness, Modifiers::NONE, Key::A, "a");

    let mut snapshot = cairn_core::terminal::Snapshot::default();
    fake.terminal().snapshot(&mut snapshot);
    assert_eq!(snapshot.scrolled_lines(), 0);
}

#[test]
fn switching_the_preset_changes_copy_and_paste_at_once() {
    let (mut harness, fake, _dir) = connected(Platform::Windows);
    fake.output(b"hello world");

    // Windows: Ctrl+C copies a selection and interrupts without one.
    select_first_word(&fake);
    type_key(&mut harness, CTRL, Key::C, "");
    assert_eq!(copied(&harness).as_deref(), Some("hello"));
    assert!(!fake.terminal().has_selection());
    assert_eq!(fake.take_sent(), b"");
    type_key(&mut harness, CTRL, Key::C, "");
    assert_eq!(fake.take_sent(), b"\x03");
    harness
        .input_mut()
        .events
        .push(key_event(CTRL, Key::V, true));
    harness.step();
    assert!(requests_paste(&harness));
    assert_eq!(fake.take_sent(), b"");

    harness
        .get_by_role_and_label(Role::Button, "Settings")
        .click();
    harness.run();
    choose(&mut harness, "Linux terminal");
    harness
        .get_by_role_and_label(Role::Tab, "me@example.org")
        .click();
    harness.run();
    harness.step();
    assert!(terminal_focused(&harness), "the focus returns");

    // Linux terminal: Ctrl+C and Ctrl+V are the shell's.
    select_first_word(&fake);
    type_key(&mut harness, CTRL, Key::C, "");
    assert_eq!(fake.take_sent(), b"\x03");
    assert_eq!(copied(&harness), None);
    type_key(&mut harness, CTRL, Key::V, "");
    assert_eq!(fake.take_sent(), b"\x16");
    select_first_word(&fake);
    type_key(&mut harness, CTRL | Modifiers::SHIFT, Key::C, "");
    assert_eq!(copied(&harness).as_deref(), Some("hello"));
}

#[test]
fn typing_clears_the_selection_so_ctrl_c_interrupts() {
    let (mut harness, fake, _dir) = connected(Platform::Windows);
    fake.output(b"word");
    select_first_word(&fake);
    assert!(fake.terminal().has_selection());

    type_key(&mut harness, Modifiers::NONE, Key::A, "a");
    assert!(!fake.terminal().has_selection());
    fake.take_sent();

    type_key(
        &mut harness,
        Modifiers::CTRL | Modifiers::COMMAND,
        Key::C,
        "",
    );
    assert_eq!(fake.take_sent(), [0x03]);
}

#[test]
fn copying_without_a_selection_does_nothing() {
    let (mut harness, fake, _dir) = connected(Platform::Windows);
    fake.output(b"hello");

    type_key(&mut harness, CTRL | Modifiers::SHIFT, Key::C, "");

    assert_eq!(copied(&harness), None);
    assert_eq!(fake.take_sent(), b"");
}

#[test]
fn several_lines_are_confirmed_before_pasting() {
    let (mut harness, fake, _dir) = connected(Platform::Windows);

    paste(&mut harness, "one\ntwo\n");
    assert!(shows_heading(&harness, "Paste 2 lines?"));
    assert!(
        harness
            .get_by_role_and_label(Role::Button, "Cancel")
            .is_focused()
    );
    assert_eq!(fake.take_sent(), b"");
    press(&mut harness, Modifiers::NONE, Key::Enter);
    assert!(!shows_heading(&harness, "Paste 2 lines?"));
    assert_eq!(fake.take_sent(), b"");

    paste(&mut harness, "one\ntwo");
    click(&mut harness, "Paste");
    assert_eq!(fake.take_sent(), b"one\rtwo");
    harness.step();
    assert!(terminal_focused(&harness));
}

#[test]
fn bracketed_paste_and_single_lines_need_no_confirmation() {
    let (mut harness, fake, _dir) = connected(Platform::Windows);

    paste(&mut harness, "one");
    assert_eq!(fake.take_sent(), b"one");

    fake.output(b"\x1b[?2004h");
    paste(&mut harness, "one\ntwo");
    assert_eq!(fake.take_sent(), b"\x1b[200~one\rtwo\x1b[201~");
}

#[test]
fn counts_pasted_lines() {
    for (text, lines) in [("a\n", 1), ("a\nb", 2), ("a\r\nb\r\n", 2), ("a\r\rb", 3)] {
        assert_eq!(crate::app::line_count(text), lines, "{text:?}");
    }
}

#[test]
fn the_terminal_is_resized_only_when_the_grid_changes() {
    let (mut harness, fake, _dir) = connected(Platform::Windows);
    let first = fake.resizes();
    assert_eq!(first.len(), 1);
    harness.run_steps(3);
    assert_eq!(fake.resizes(), first);
    assert!(
        !harness.ctx.has_requested_repaint(),
        "idle does not repaint"
    );

    harness.set_size(vec2(1100.0, 720.0));
    harness.run();
    let resizes = fake.resizes();
    assert_eq!(resizes.len(), 2);
    assert!(resizes[1].columns() > first[0].columns());
    assert!(resizes[1].rows() > first[0].rows());

    // An area without room for a cell is not a size.
    harness.set_size(vec2(10.0, 10.0));
    harness.run();
    assert_eq!(fake.resizes(), resizes);
}

#[test]
fn zooming_changes_the_grid() {
    let (mut harness, fake, _dir) = connected(Platform::Windows);
    let normal = fake.terminal().size();

    press(&mut harness, CTRL, Key::Equals);
    let larger = fake.terminal().size();
    assert!(larger.columns() < normal.columns() && larger.rows() < normal.rows());

    press(&mut harness, CTRL, Key::Num0);
    assert_eq!(fake.terminal().size(), normal);

    // The cell width is in whole pixels and need not change in one step.
    press(&mut harness, CTRL, Key::Minus);
    assert!(fake.terminal().size().rows() > normal.rows());

    // Both ends stop.
    for _ in 0..30 {
        press(&mut harness, CTRL, Key::Minus);
    }
    assert_eq!(harness.state().zoom, 0.5);
    for _ in 0..30 {
        press(&mut harness, CTRL, Key::Equals);
    }
    assert_eq!(harness.state().zoom, 3.0);
    assert_eq!(harness.ctx.zoom_factor(), 1.0);
}

#[test]
fn an_ended_session_stays_readable_until_closed() {
    let (mut harness, fake, _dir) = connected(Platform::Windows);
    fake.output(b"goodbye");
    fake.set_phase(Phase::Over("The shell ended with status 3.".to_owned()));
    harness.run();

    harness.get_by_label("The shell ended with status 3.");
    // The keyboard can leave the terminal again.
    press(&mut harness, Modifiers::NONE, Key::Tab);
    assert!(!terminal_focused(&harness));
    assert!(
        harness
            .get_by_role_and_label(Role::Terminal, "Terminal")
            .value()
            .unwrap()
            .contains("goodbye")
    );
    assert!(harness.query_by_label("Disconnect").is_none());

    click(&mut harness, "Close");
    harness.get_by_label("No saved hosts yet.");
}

#[test]
fn disconnecting_returns_to_the_hosts_at_once() {
    let (mut harness, _fake, _dir) = connected(Platform::Windows);
    harness.get_by_role_and_label(Role::Tab, "me@example.org");

    click(&mut harness, "Disconnect");

    harness.get_by_label("No saved hosts yet.");
}

/// The form that connects without saving.
pub(super) fn open_form(harness: &mut App) {
    click(harness, "Connect without saving");
    assert!(shows_heading(harness, "Connect"));
}

pub(super) fn type_into(harness: &mut App, label: &str, text: &str) {
    harness
        .get_by_role_and_label(Role::TextInput, label)
        .click();
    harness.run();
    press(harness, CTRL, Key::A);
    harness
        .get_by_role_and_label(Role::TextInput, label)
        .type_text(text);
    harness.run();
}

fn type_password(harness: &mut App, text: &str) {
    harness.get_by_role(Role::PasswordInput).click();
    harness.run();
    harness.get_by_role(Role::PasswordInput).type_text(text);
    harness.run();
}

fn connect(harness: &mut App) {
    harness
        .get_by_role_and_label(Role::Button, "Connect")
        .scroll_to_me();
    harness.run();
    harness
        .get_by_role_and_label(Role::Button, "Connect")
        .click();
    harness.run();
}

#[test]
fn the_form_says_what_is_missing() {
    let dir = config_dir();
    let mut harness = start(dir.path(), Platform::Windows);
    open_form(&mut harness);
    type_password(&mut harness, "secret");

    connect(&mut harness);
    harness.get_by_label("Enter a host name or IP address.");

    type_into(&mut harness, "Host", "example.org");
    type_into(&mut harness, "Port", "ssh");
    connect(&mut harness);
    harness.get_by_label("The port must be between 1 and 65535.");

    type_into(&mut harness, "Port", "22");
    connect(&mut harness);
    harness.get_by_label("Enter a user name.");
    // Nothing was sent anywhere, so the password is still there.
    assert!(harness.state().form.holds_secrets());

    click(&mut harness, "Private key");
    type_into(&mut harness, "User name", "me");
    connect(&mut harness);
    harness.get_by_label("Enter the path of a private key file.");
}

#[test]
fn a_refused_connection_returns_to_the_form_without_the_secrets() {
    // A port that was free a moment ago, with nothing listening on it.
    let port = TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let dir = config_dir();
    let mut harness = start(dir.path(), Platform::Windows);
    open_form(&mut harness);
    type_into(&mut harness, "Host", "127.0.0.1");
    type_into(&mut harness, "Port", &port.to_string());
    type_into(&mut harness, "User name", "me");
    type_password(&mut harness, "secret");

    // Enter in a field submits.
    harness.key_press(Key::Enter);
    harness.step();
    harness.step();
    assert!(!harness.state().form.holds_secrets());

    let deadline = Instant::now() + Duration::from_secs(30);
    while harness.query_by_label("Back to the form").is_none() {
        assert!(Instant::now() < deadline, "no answer");
        sleep(Duration::from_millis(20));
        harness.step();
    }
    harness.run();

    let reason = format!("Cannot connect to 127.0.0.1 on port {port}: ");
    harness.get_by_label_contains(&reason);
    // Something else has been typed since. It makes way, also the password.
    click(&mut harness, "Hosts");
    open_form(&mut harness);
    type_into(&mut harness, "Host", "other.example");
    type_password(&mut harness, "other");
    press(&mut harness, CTRL, Key::Tab);
    click(&mut harness, "Back to the form");

    assert!(harness.state().tabs.is_empty());
    harness.get_by_label_contains(&reason);
    assert!(shows_heading(&harness, "Connect"));
    let host = harness.get_by_role_and_label(Role::TextInput, "Host");
    assert_eq!(host.value().as_deref(), Some("127.0.0.1"));
    let password = harness.get_by_role(Role::PasswordInput);
    assert_eq!(password.value().unwrap_or_default(), "");
}

#[test]
fn drawing_copes_with_every_kind_of_cell_at_any_size() {
    let (mut harness, fake, _dir) = connected(Platform::Windows);
    // The test fonts have no CJK; the app finds it among the system fonts.
    harness
        .ctx
        .set_missing_glyph_policy(egui::MissingGlyphPolicy::Tofu);
    fake.output(
        "\x1b[31;44mred\x1b[0m \x1b[1;3;4;9mall\x1b[0m \x1b[7minverse\x1b[0m\r\n\
         wide 日本語 e\u{301} ▀▄█▌▐░▒▓▖▗▘▙▚▛▜▝▞▟▁▏▔▕ ┌─┐\r\n\x1b[4 q"
            .as_bytes(),
    );
    select_first_word(&fake);
    for side in [2000.0, 700.0, 250.0, 215.0, 60.0, 1.0] {
        harness.set_size(vec2(side, side));
        harness.run();
    }
    for shape in ["\x1b[2 q", "\x1b[6 q", "\x1b[?25l"] {
        fake.output(shape.as_bytes());
        harness.set_size(vec2(700.0, 500.0));
        harness.run();
    }
    assert_ne!(fake.terminal().size(), TerminalSize::default());
}
