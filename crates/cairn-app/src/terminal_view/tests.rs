//! Geometry and the mouse.

use std::sync::Arc;

use cairn_core::settings::ThemeChoice;
use cairn_core::terminal::{Snapshot, TerminalSize};
use cairn_core::theme::Theme;
use eframe::egui::{self, Modifiers, MouseWheelUnit, PointerButton, Pos2, TouchPhase, pos2, vec2};
use egui_kittest::Harness;

use super::{Grid, TerminalHost as _, TerminalView, ViewState, cell_size, grid_size};
use crate::session::Phase;
use crate::session::fake::FakeSession;
use crate::style;

#[test]
fn the_grid_holds_only_whole_cells() {
    let cell = vec2(8.0, 18.0);
    assert_eq!(
        grid_size(vec2(807.0, 180.0), cell),
        Some(TerminalSize::new(100, 10))
    );
    for area in [vec2(0.0, 100.0), vec2(100.0, 0.0), vec2(-5.0, -5.0)] {
        assert_eq!(grid_size(area, cell), None, "{area:?}");
    }
}

#[test]
fn a_pointer_maps_to_a_cell_and_a_side() {
    let grid = Grid {
        origin: pos2(10.0, 10.0),
        cell: vec2(8.0, 18.0),
        size: TerminalSize::new(10, 3),
    };
    let at = |x, y| {
        let (position, side) = grid.cell_at(pos2(x, y));
        (position.column, position.row, format!("{side:?}"))
    };
    assert_eq!(at(11.0, 11.0), (0, 0, "Left".to_owned()));
    assert_eq!(at(17.0, 29.0), (0, 1, "Right".to_owned()));
    // Outside the grid the nearest cell counts, up to its outer edge.
    assert_eq!(at(0.0, 0.0), (0, 0, "Left".to_owned()));
    assert_eq!(at(500.0, 500.0), (9, 2, "Right".to_owned()));
}

struct State {
    view: TerminalView,
    host: Arc<FakeSession>,
    theme: Theme,
    live: bool,
    in_front: bool,
}

/// The view alone, filling a window.
fn view() -> (Harness<'static, State>, Arc<FakeSession>) {
    let theme = Theme::dark().unwrap();
    let host = Arc::new(FakeSession::new(Phase::Connected));
    let state = State {
        view: TerminalView::default(),
        host: Arc::clone(&host),
        theme: theme.clone(),
        live: true,
        in_front: true,
    };
    let mut installed = false;
    // Short steps, so that two clicks count as a double click.
    let builder = Harness::builder()
        .with_size(vec2(400.0, 200.0))
        .with_step_dt(0.05);
    let mut harness = builder.build_ui_state(
        move |ui, state: &mut State| {
            // The fonts are there from the frame after they were installed.
            if !installed {
                installed = true;
                style::install_fonts(ui.ctx());
                style::install(ui.ctx(), &state.theme, ThemeChoice::Dark, true);
                ui.ctx().request_repaint();
                return;
            }
            let view = ViewState {
                zoom: 1.0,
                take_focus: false,
                live: state.live,
                in_front: state.in_front,
            };
            state.view.show(ui, &state.theme, &*state.host, view);
        },
        state,
    );
    harness.run();
    (harness, host)
}

/// The middle of the left half of a cell.
fn cell(harness: &Harness<'_, State>, column: u16, row: u16) -> Pos2 {
    let theme = &harness.state().theme;
    let cell = cell_size(&harness.ctx, theme, 1.0);
    // The panel of the harness has a margin of its own.
    let origin = 8.0 + theme.spacing.s;
    pos2(
        origin + (f32::from(column) + 0.25) * cell.x,
        origin + (f32::from(row) + 0.5) * cell.y,
    )
}

fn button(pos: Pos2, pressed: bool, modifiers: Modifiers) -> egui::Event {
    egui::Event::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed,
        modifiers,
    }
}

fn click(harness: &mut Harness<'_, State>, at: Pos2) {
    harness.hover_at(at);
    harness.drag_at(at);
    harness.drop_at(at);
    harness.run();
}

fn drag(harness: &mut Harness<'_, State>, from: Pos2, to: Pos2) {
    harness.hover_at(from);
    harness.drag_at(from);
    harness.hover_at(to);
    harness.drop_at(to);
    harness.run();
}

fn selected(host: &FakeSession) -> Option<String> {
    host.terminal().selected_text()
}

#[test]
fn dragging_selects_and_a_click_clears() {
    let (mut harness, host) = view();
    host.output(b"hello world\r\nsecond line");
    harness.run();

    let (from, to) = (cell(&harness, 0, 0), cell(&harness, 5, 0));
    drag(&mut harness, from, to);
    assert_eq!(selected(&host).as_deref(), Some("hello"));

    let elsewhere = cell(&harness, 3, 1);
    click(&mut harness, elsewhere);
    assert_eq!(selected(&host), None);
}

#[test]
fn shift_click_extends_the_selection() {
    let (mut harness, host) = view();
    host.output(b"hello world");
    harness.run();
    let (from, to) = (cell(&harness, 0, 0), cell(&harness, 5, 0));
    drag(&mut harness, from, to);
    harness.run_steps(30);

    let end = cell(&harness, 11, 0);
    harness.hover_at(end);
    harness.event_modifiers(button(end, true, Modifiers::SHIFT), Modifiers::SHIFT);
    harness.event_modifiers(button(end, false, Modifiers::SHIFT), Modifiers::SHIFT);
    harness.run();

    assert_eq!(selected(&host).as_deref(), Some("hello world"));
}

#[test]
fn double_click_takes_a_word_and_triple_click_a_line() {
    let (mut harness, host) = view();
    host.output(b"hello world");
    harness.run();
    let at = cell(&harness, 7, 0);
    harness.hover_at(at);

    for expected in [None, Some("world"), Some("hello world")] {
        harness
            .input_mut()
            .events
            .push(button(at, true, Modifiers::NONE));
        harness.step();
        harness
            .input_mut()
            .events
            .push(button(at, false, Modifiers::NONE));
        harness.step();
        assert_eq!(selected(&host).as_deref(), expected);
    }
}

fn wheel(harness: &mut Harness<'_, State>, unit: MouseWheelUnit, y: f32) {
    harness.event(egui::Event::MouseWheel {
        unit,
        delta: vec2(0.0, y),
        phase: TouchPhase::Move,
        source: egui::MouseWheelSource::Unknown,
        modifiers: Modifiers::NONE,
    });
    // egui keeps painting while it smooths the movement for scroll areas.
    harness.run_steps(8);
}

fn scrolled(host: &FakeSession) -> usize {
    let mut snapshot = Snapshot::default();
    host.terminal().snapshot(&mut snapshot);
    snapshot.scrolled_lines()
}

#[test]
fn the_wheel_scrolls_history_three_lines_per_notch() {
    let (mut harness, host) = view();
    host.output("line\r\n".repeat(100).as_bytes());
    harness.hover_at(cell(&harness, 2, 2));
    harness.run();

    wheel(&mut harness, MouseWheelUnit::Line, 1.0);
    assert_eq!(scrolled(&host), 3);
    wheel(&mut harness, MouseWheelUnit::Line, -1.0);
    assert_eq!(scrolled(&host), 0);

    // Touchpads move by pixels, which add up to lines.
    let row = cell_size(&harness.ctx, &harness.state().theme, 1.0).y;
    for _ in 0..4 {
        wheel(&mut harness, MouseWheelUnit::Point, row / 4.0 + 0.01);
    }
    assert_eq!(scrolled(&host), 1);
}

#[test]
fn the_wheel_sends_arrows_to_full_screen_programs() {
    let (mut harness, host) = view();
    host.output(b"\x1b[?1049h\x1b[?1007h");
    harness.hover_at(cell(&harness, 2, 2));
    harness.run();

    wheel(&mut harness, MouseWheelUnit::Line, 1.0);

    assert_eq!(host.take_sent(), b"\x1b[A\x1b[A\x1b[A");
}

/// Does one thing with the mouse and returns what was sent for it.
fn mouse(
    harness: &mut Harness<'_, State>,
    host: &FakeSession,
    event: egui::Event,
    held: Modifiers,
) -> String {
    let events = &mut harness.input_mut().events;
    events.push(egui::Event::ModifiersChanged(held));
    events.push(event);
    harness.run();
    String::from_utf8(host.take_sent()).unwrap()
}

fn with(button: PointerButton, pos: Pos2, pressed: bool) -> egui::Event {
    egui::Event::PointerButton {
        pos,
        button,
        pressed,
        modifiers: Modifiers::NONE,
    }
}

/// A view of a program that asked for the mouse with `mode`, and the pointer over
/// the cell in column 2, row 1.
fn program(mode: &str) -> (Harness<'static, State>, Arc<FakeSession>) {
    let (mut harness, host) = view();
    host.output(b"hello world");
    host.output(format!("\x1b[?{mode}h\x1b[?1006h").as_bytes());
    harness.hover_at(cell(&harness, 1, 0));
    harness.run();
    host.take_sent();
    (harness, host)
}

const NONE: Modifiers = Modifiers::NONE;

#[test]
fn a_program_that_asks_gets_the_mouse() {
    use PointerButton::{Extra1, Middle, Primary, Secondary};
    let (mut harness, host) = program("1003");
    let at = |column, row| cell(&harness, column, row);
    let (a, b, outside) = (at(1, 0), at(3, 2), pos2(-50.0, -50.0));
    let moved = egui::Event::PointerMoved;
    for (event, expected) in [
        (moved(b), "\x1b[<35;4;3M"),
        // The same cell again.
        (moved(b + vec2(1.0, 1.0)), ""),
        (with(Primary, b, true), "\x1b[<0;4;3M"),
        (moved(a), "\x1b[<32;2;1M"),
        // Further drags stay on the grid.
        (moved(outside), "\x1b[<32;1;1M"),
        (with(Secondary, outside, true), ""),
        (with(Primary, outside, false), "\x1b[<0;1;1m"),
        (moved(a), "\x1b[<35;2;1M"),
        (with(Middle, a, true), "\x1b[<1;2;1M"),
        (with(Secondary, a, true), "\x1b[<2;2;1M"),
        (with(Middle, a, false), "\x1b[<1;2;1m"),
        (with(Secondary, a, false), "\x1b[<2;2;1m"),
        (with(Extra1, a, true), ""),
        (with(Extra1, a, false), ""),
    ] {
        let name = format!("{event:?}");
        assert_eq!(mouse(&mut harness, &host, event, NONE), expected, "{name}");
    }
    assert_eq!(selected(&host), None);
    assert!(harness.ctx.memory(|memory| memory.has_focus(super::id())));
}

#[test]
fn a_whole_click_in_one_frame_is_reported_in_order() {
    let (mut harness, host) = program("1000");
    let at = cell(&harness, 1, 0);
    let events = &mut harness.input_mut().events;
    for pressed in [true, false, true, false] {
        events.push(with(PointerButton::Primary, at, pressed));
    }
    harness.run();
    let click = "\x1b[<0;2;1M\x1b[<0;2;1m";
    assert_eq!(host.take_sent(), click.repeat(2).as_bytes());
}

#[test]
fn shift_keeps_the_mouse_for_the_selection() {
    let (mut harness, host) = program("1003");
    let (from, to) = (cell(&harness, 0, 0), cell(&harness, 5, 0));
    let shift = Modifiers::SHIFT;
    let moved = egui::Event::PointerMoved;
    for (event, held) in [
        (moved(from), shift),
        (button(from, true, shift), shift),
        // The selection goes on without Shift.
        (moved(to), NONE),
        (button(to, false, NONE), NONE),
    ] {
        assert_eq!(mouse(&mut harness, &host, event, held), "");
    }
    assert_eq!(selected(&host).as_deref(), Some("hello"));

    // A click for the program clears it.
    let click = with(PointerButton::Primary, to, true);
    assert_eq!(mouse(&mut harness, &host, click, NONE), "\x1b[<0;6;1M");
    assert_eq!(selected(&host), None);
    // Its release belongs to the program, whatever is held by then.
    let release = button(to, false, shift);
    let sent = mouse(&mut harness, &host, release, shift);
    assert_eq!(sent, "\x1b[<4;6;1m");
}

#[test]
fn the_wheel_is_reported_once_per_notch() {
    let (mut harness, host) = program("1000");
    wheel(&mut harness, MouseWheelUnit::Line, 1.0);
    assert_eq!(host.take_sent(), b"\x1b[<64;2;1M");
    wheel(&mut harness, MouseWheelUnit::Line, -2.0);
    assert_eq!(host.take_sent(), b"\x1b[<65;2;1M\x1b[<65;2;1M");

    host.output("line\r\n".repeat(100).as_bytes());
    harness.event(egui::Event::ModifiersChanged(Modifiers::SHIFT));
    wheel(&mut harness, MouseWheelUnit::Line, 1.0);
    assert_eq!(host.take_sent(), b"");
    assert_eq!(scrolled(&host), 3);
}

#[test]
fn a_held_button_is_released_when_the_mouse_is_no_longer_its_own() {
    for reason in ["a dialog", "the end", "out of view"] {
        let (mut harness, host) = program("1002");
        let at = cell(&harness, 1, 0);
        let press = with(PointerButton::Primary, at, true);
        assert_eq!(mouse(&mut harness, &host, press, NONE), "\x1b[<0;2;1M");

        match reason {
            "a dialog" => harness.state_mut().in_front = false,
            "the end" => harness.state_mut().live = false,
            _ => harness.state_mut().view.release_buttons(&*host),
        }
        harness.step();
        assert_eq!(host.take_sent(), b"\x1b[<0;2;1m", "{reason}");

        // The real release is no news any more.
        let release = with(PointerButton::Primary, at, false);
        assert_eq!(mouse(&mut harness, &host, release, NONE), "", "{reason}");
    }
}

#[test]
fn nothing_is_reported_behind_a_dialog_or_after_the_end() {
    for (live, in_front) in [(false, true), (true, false)] {
        let (mut harness, host) = program("1003");
        harness.state_mut().live = live;
        harness.state_mut().in_front = in_front;
        let at = cell(&harness, 3, 2);
        for event in [
            egui::Event::PointerMoved(at),
            with(PointerButton::Primary, at, true),
            with(PointerButton::Primary, at, false),
        ] {
            assert_eq!(mouse(&mut harness, &host, event, NONE), "");
        }
        wheel(&mut harness, MouseWheelUnit::Line, 1.0);
        assert_eq!(host.take_sent(), b"");
    }
}
