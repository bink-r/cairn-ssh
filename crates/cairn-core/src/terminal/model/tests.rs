use std::time::Instant;

use super::*;
use crate::terminal::{
    Cell, CellStyle, CellWidth, Cursor, CursorShape as Shape, MouseEncoding, MouseReporting,
};
use crate::theme::{Color, TerminalColors, Theme};

fn theme() -> TerminalColors {
    Theme::dark().unwrap().color.terminal
}

fn terminal(columns: u16, rows: u16) -> Terminal {
    Terminal::new(
        TerminalSize::new(columns, rows),
        100,
        Palette::from(&theme()),
    )
}

/// A terminal that has read `output`.
fn with(columns: u16, rows: u16, output: &str) -> Terminal {
    let mut terminal = terminal(columns, rows);
    terminal.advance(output.as_bytes());
    terminal
}

fn snapshot(terminal: &Terminal) -> Snapshot {
    let mut snapshot = Snapshot::default();
    terminal.snapshot(&mut snapshot);
    snapshot
}

fn text(row: &[Cell]) -> String {
    let text: String = row
        .iter()
        .filter(|cell| cell.width != CellWidth::Spacer)
        .map(|cell| cell.character)
        .collect();
    text.trim_end().to_owned()
}

fn lines(terminal: &Terminal) -> Vec<String> {
    snapshot(terminal).rows().map(text).collect()
}

fn first_cell(output: &str) -> Cell {
    snapshot(&with(10, 2, output)).row(0)[0].clone()
}

#[test]
fn starting_over_keeps_the_text_and_nothing_else() {
    // Colors, a scroll region, the mouse, the other character set, a title, a
    // hidden cursor, and an unfinished sequence.
    let odd =
        "\x1b[31;1m\x1b[2;3r\x1b[?1003h\x1b[?2004h\x1b[?1h\x1b(0\x1b]0;old\x07\x1b[?25l\x1b]0;unf";
    for (before, expected) in [
        ("one\r\ntwo$ ", &["one", "two$", "note", "new"][..]),
        ("one\r\n\r\n", &["one", "note", "new"]),
        ("", &["note", "new"]),
        ("one\x1b[?1049hfull screen", &["one", "note", "new"]),
        // The cursor is above the last text.
        ("one\r\ntwo\x1b[H", &["one", "two", "note", "new"]),
        // A held back update is shown.
        ("one\x1b[?2026h\r\ntwo", &["one", "two", "note", "new"]),
    ] {
        let mut terminal = with(20, 8, &format!("{before}{odd}"));
        terminal.start_over("note");
        terminal.advance(b"new");
        let lines = lines(&terminal);
        assert_eq!(&lines[..expected.len()], expected, "{before:?}");
        assert!(lines[expected.len()..].iter().all(String::is_empty));
        assert_eq!(terminal.title(), None);
        assert_eq!(terminal.input_modes(), with(20, 8, "").input_modes());

        let shown = snapshot(&terminal);
        let last = expected.len() as u16 - 1;
        assert_eq!(shown.row(last)[0].style, first_cell("n").style);
        assert_eq!(shown.row(last)[0].foreground, first_cell("n").foreground);
        assert!(shown.cursor().is_some());
    }
}

#[test]
fn starting_over_keeps_the_history() {
    let mut terminal = with(10, 3, "1\r\n2\r\n3\r\n4\r\n5");
    terminal.start_over("note");
    assert_eq!(lines(&terminal), ["5", "note", ""]);
    terminal.scroll(Scroll::Top);
    assert_eq!(lines(&terminal), ["1", "2", "3"]);
}

fn at(column: u16, row: u16) -> CellPosition {
    CellPosition { column, row }
}

fn rgb(r: u8, g: u8, b: u8) -> Color {
    Color { r, g, b, a: 255 }
}

fn select(terminal: &mut Terminal, kind: SelectionKind, from: (u16, u16), to: (u16, u16)) {
    terminal.start_selection(kind, at(from.0, from.1), CellSide::Left);
    terminal.extend_selection(at(to.0, to.1), CellSide::Right);
}

fn numbered(range: std::ops::Range<u32>) -> String {
    range.map(|number| format!("\r\n{number}")).collect()
}

#[test]
fn size_is_clamped() {
    let size = TerminalSize::new(0, 0);
    assert_eq!((size.columns(), size.rows()), (2, 1));
    let size = TerminalSize::default();
    assert_eq!((size.columns(), size.rows()), (80, 24));
}

#[test]
fn a_default_snapshot_has_no_rows() {
    let snapshot = Snapshot::default();
    assert_eq!(snapshot.rows().count(), 0);
    assert!(snapshot.row(0).is_empty());
    assert_eq!(snapshot.cursor(), None);
}

#[test]
fn palette_has_theme_colors_cube_and_grays() {
    let theme = theme();
    let palette = Palette::from(&theme);
    let none = alacritty_terminal::term::color::Colors::default();
    let color = |index| palette.lookup(&none, index);
    assert_eq!(color(1), theme.normal.red);
    assert_eq!(color(15), theme.bright.white);
    assert_eq!(color(16), rgb(0, 0, 0));
    assert_eq!(color(67), rgb(95, 135, 175));
    assert_eq!(color(231), rgb(255, 255, 255));
    assert_eq!(color(232), rgb(8, 8, 8));
    assert_eq!(color(255), rgb(238, 238, 238));
    assert_eq!(color(256), theme.foreground);
    assert_eq!(color(257), theme.background);
    assert_eq!(color(258), theme.cursor);
}

#[test]
fn plain_text_wraps_and_the_snapshot_is_reused() {
    let mut terminal = with(5, 3, "hello world");
    assert_eq!(lines(&terminal), ["hello", " worl", "d"]);

    let mut frame = snapshot(&terminal);
    assert_eq!(frame.size(), TerminalSize::new(5, 3));
    assert_eq!(frame.row(0).len(), 5);
    assert!(frame.row(3).is_empty());
    assert_eq!(frame.background(), theme().background);
    assert_eq!(frame.row(0)[0].foreground, theme().foreground);
    assert_eq!(frame.row(0)[0].background, None);

    terminal.advance(b"\x1b[2J\x1b[He\xcc\x81");
    terminal.snapshot(&mut frame);
    assert_eq!(frame, snapshot(&terminal));
}

#[test]
fn attributes() {
    let plain = CellStyle::default();
    let cases = [
        (
            "1",
            CellStyle {
                bold: true,
                ..plain
            },
        ),
        (
            "3",
            CellStyle {
                italic: true,
                ..plain
            },
        ),
        (
            "4",
            CellStyle {
                underline: true,
                ..plain
            },
        ),
        (
            "4:2",
            CellStyle {
                underline: true,
                ..plain
            },
        ),
        (
            "4:3",
            CellStyle {
                underline: true,
                ..plain
            },
        ),
        (
            "4:4",
            CellStyle {
                underline: true,
                ..plain
            },
        ),
        (
            "4:5",
            CellStyle {
                underline: true,
                ..plain
            },
        ),
        (
            "9",
            CellStyle {
                strikethrough: true,
                ..plain
            },
        ),
    ];
    for (code, style) in cases {
        let cell = first_cell(&format!("\x1b[{code}mx"));
        assert_eq!(cell.style, style, "SGR {code}");
    }
}

#[test]
fn ansi_indexed_and_true_colors() {
    let theme = theme();
    assert_eq!(first_cell("\x1b[31mx").foreground, theme.normal.red);
    assert_eq!(first_cell("\x1b[94mx").foreground, theme.bright.blue);
    assert_eq!(first_cell("\x1b[42mx").background, Some(theme.normal.green));
    assert_eq!(first_cell("\x1b[38;5;67mx").foreground, rgb(95, 135, 175));
    assert_eq!(first_cell("\x1b[38;2;1;2;3mx").foreground, rgb(1, 2, 3));
    assert_eq!(
        first_cell("\x1b[48;2;4;5;6mx").background,
        Some(rgb(4, 5, 6))
    );
    // Bold does not brighten.
    assert_eq!(first_cell("\x1b[1;31mx").foreground, theme.normal.red);
}

#[test]
fn inverse_dim_and_hidden() {
    let theme = theme();
    let inverse = first_cell("\x1b[7mx");
    assert_eq!(inverse.foreground, theme.background);
    assert_eq!(inverse.background, Some(theme.foreground));

    let dim = first_cell("\x1b[2;38;2;200;100;50;48;2;0;0;0mx");
    assert_eq!(dim.foreground, rgb(100, 50, 25));

    let hidden = first_cell("\x1b[8mx");
    assert_eq!(hidden.foreground, theme.background);
    assert_eq!(hidden.background, None);
    assert_eq!(hidden.character, 'x');
}

#[test]
fn programs_can_override_and_reset_colors() {
    let mut terminal = with(10, 2, "\x1b[31mx\x1b[0my");
    terminal.advance(b"\x1b]4;1;#010203\x07\x1b]11;#040506\x07\x1b]10;#070809\x07");
    terminal.advance(b"\x1b]12;#0a0b0c\x07");
    let frame = snapshot(&terminal);
    assert_eq!(frame.row(0)[0].foreground, rgb(1, 2, 3));
    assert_eq!(frame.row(0)[1].foreground, rgb(7, 8, 9));
    assert_eq!(frame.row(0)[1].background, None);
    assert_eq!(frame.background(), rgb(4, 5, 6));
    assert_eq!(frame.cursor().unwrap().color, rgb(10, 11, 12));

    terminal.advance(b"\x1b]104;1\x07\x1b]110\x07\x1b]111\x07\x1b]112\x07");
    let frame = snapshot(&terminal);
    assert_eq!(frame.row(0)[0].foreground, theme().normal.red);
    assert_eq!(frame.row(0)[1].foreground, theme().foreground);
    assert_eq!(frame.background(), theme().background);
    assert_eq!(frame.cursor().unwrap().color, theme().cursor);
}

#[test]
fn a_new_palette_applies_to_existing_text() {
    let mut terminal = with(10, 2, "x");
    let mut colors = theme();
    colors.foreground = rgb(9, 9, 9);
    terminal.set_palette(Palette::from(&colors));
    assert_eq!(snapshot(&terminal).row(0)[0].foreground, rgb(9, 9, 9));
}

#[test]
fn color_queries_are_answered_in_order() {
    let mut terminal = terminal(10, 2);
    let background = theme().background;
    let expected = format!(
        "\x1b]11;rgb:{0:02x}{0:02x}/{1:02x}{1:02x}/{2:02x}{2:02x}\x07",
        background.r, background.g, background.b
    );
    assert_eq!(terminal.advance(b"\x1b]11;?\x07"), expected.as_bytes());

    // A later change in the same chunk does not change the earlier answer.
    let reply = terminal.advance(b"\x1b]11;?\x07\x1b]11;#010101\x07\x1b[5n");
    assert_eq!(reply, format!("{expected}\x1b[0n").as_bytes());
}

#[test]
fn device_status_is_answered() {
    let mut terminal = terminal(10, 3);
    assert_eq!(terminal.advance(b"ab\x1b[6n"), b"\x1b[1;3R");
    assert_eq!(terminal.advance(b"\x1b[c"), b"\x1b[?6c");
    assert!(terminal.advance(b"text").is_empty());
}

#[test]
fn wide_and_combining_characters() {
    let frame = snapshot(&with(10, 2, "a\u{4e16}e\u{301}"));
    let row = frame.row(0);
    assert_eq!(row[1].character, '\u{4e16}');
    assert_eq!(row[1].width, CellWidth::Wide);
    assert_eq!(row[2].width, CellWidth::Spacer);
    assert_eq!(row[3].character, 'e');
    assert_eq!(row[3].combining.as_deref(), Some("\u{301}"));
    assert_eq!(row[4].combining, None);
}

#[test]
fn a_wide_character_at_the_last_column_wraps() {
    let mut terminal = with(4, 2, "abc\u{4e16}");
    let frame = snapshot(&terminal);
    assert_eq!(frame.row(0)[3].width, CellWidth::Spacer);
    assert_eq!(frame.row(1)[0].character, '\u{4e16}');

    select(&mut terminal, SelectionKind::Characters, (0, 0), (3, 0));
    assert_eq!(terminal.selected_text().as_deref(), Some("abc\u{4e16}"));
    select(&mut terminal, SelectionKind::Characters, (0, 0), (1, 1));
    assert_eq!(terminal.selected_text().as_deref(), Some("abc\u{4e16}"));
}

#[test]
fn combining_characters_per_cell_are_limited() {
    let marks = "\u{301}".repeat(1000);
    for output in [format!("e{marks}"), "e\u{301}\x1b[65535b".to_owned()] {
        let cell = first_cell(&output);
        assert_eq!(cell.character, 'e');
        assert_eq!(cell.combining.unwrap().chars().count(), MAX_COMBINING);
    }
}

#[test]
fn cursor_position_and_shape() {
    let mut terminal = with(10, 3, "ab\r\nc");
    let cursor = Cursor {
        position: at(1, 1),
        shape: Shape::Block,
        color: theme().cursor,
    };
    assert_eq!(snapshot(&terminal).cursor(), Some(cursor));

    for (code, shape) in [(4, Shape::Underline), (6, Shape::Beam), (2, Shape::Block)] {
        terminal.advance(format!("\x1b[{code} q").as_bytes());
        assert_eq!(snapshot(&terminal).cursor().unwrap().shape, shape);
    }

    terminal.advance("\r\u{4e16}\x1b[D".as_bytes());
    assert_eq!(snapshot(&terminal).cursor().unwrap().position, at(0, 1));
}

#[test]
fn cursor_is_absent_when_hidden_or_scrolled_out() {
    let mut terminal = with(10, 3, "\x1b[?25l");
    assert_eq!(snapshot(&terminal).cursor(), None);
    terminal.advance(b"\x1b[?25h");
    assert!(snapshot(&terminal).cursor().is_some());

    terminal.advance(numbered(0..10).as_bytes());
    terminal.scroll(Scroll::Lines(1));
    assert_eq!(snapshot(&terminal).cursor(), None);
    terminal.scroll(Scroll::Bottom);
    assert!(snapshot(&terminal).cursor().is_some());
}

#[test]
fn the_alternate_screen_restores_the_old_one() {
    let mut terminal = with(10, 3, "shell");
    terminal.advance(b"\x1b[?1049h\x1b[Heditor");
    assert!(terminal.input_modes().alternate_screen);
    assert_eq!(lines(&terminal), ["editor", "", ""]);
    terminal.advance(b"\x1b[?1049l");
    assert_eq!(lines(&terminal), ["shell", "", ""]);
}

#[test]
fn scrolling_moves_through_history() {
    let mut terminal = with(10, 3, &numbered(1..11));
    assert_eq!(lines(&terminal), ["8", "9", "10"]);
    assert_eq!(snapshot(&terminal).history_lines(), 8);

    terminal.scroll(Scroll::Lines(2));
    assert_eq!(lines(&terminal), ["6", "7", "8"]);
    assert_eq!(snapshot(&terminal).scrolled_lines(), 2);
    terminal.scroll(Scroll::PageUp);
    assert_eq!(lines(&terminal), ["3", "4", "5"]);
    terminal.scroll(Scroll::PageDown);
    assert_eq!(lines(&terminal), ["6", "7", "8"]);
    terminal.scroll(Scroll::Top);
    assert_eq!(snapshot(&terminal).scrolled_lines(), 8);
    terminal.scroll(Scroll::Lines(i32::MAX));
    terminal.scroll(Scroll::Lines(i32::MIN));
    assert_eq!(snapshot(&terminal).scrolled_lines(), 0);
    terminal.scroll(Scroll::Lines(-1));
    assert_eq!(lines(&terminal), ["8", "9", "10"]);
}

#[test]
fn output_does_not_move_a_scrolled_view() {
    let mut terminal = with(10, 3, &numbered(1..11));
    terminal.scroll(Scroll::Lines(4));
    let before = lines(&terminal);

    terminal.advance(numbered(11..20).as_bytes());
    assert_eq!(lines(&terminal), before);

    // A scroll region below the top row adds nothing to the history.
    terminal.advance(b"\x1b[2;3r\x1b[3H\n\n\n");
    assert_eq!(lines(&terminal), before);
}

#[test]
fn history_is_limited() {
    let mut terminal = with(10, 3, &numbered(1..201));
    assert_eq!(snapshot(&terminal).history_lines(), 100);
    terminal.scroll(Scroll::Top);
    assert_eq!(lines(&terminal)[0], "98");

    // Once the history is full, the oldest visible lines have to go.
    terminal.advance(numbered(201..203).as_bytes());
    assert_eq!(snapshot(&terminal).scrolled_lines(), 100);
    assert_eq!(lines(&terminal)[0], "100");
}

#[test]
fn a_huge_scrollback_is_accepted() {
    let size = TerminalSize::new(10, 3);
    let mut terminal = Terminal::new(size, usize::MAX, Palette::from(&theme()));
    terminal.advance(numbered(0..20).as_bytes());
    terminal.scroll(Scroll::Lines(i32::MAX));
    terminal.resize(TerminalSize::new(3, 2));
}

#[test]
fn resizing_reflows_wrapped_lines() {
    let mut terminal = with(10, 4, "abcdefghij\r\n1\r\n2\r\n3");
    terminal.resize(TerminalSize::new(5, 4));
    assert_eq!(terminal.size(), TerminalSize::new(5, 4));
    assert_eq!(lines(&terminal), ["fghij", "1", "2", "3"]);
    terminal.scroll(Scroll::Top);
    assert_eq!(lines(&terminal)[0], "abcde");

    terminal.scroll(Scroll::Bottom);
    terminal.resize(TerminalSize::new(20, 4));
    assert_eq!(lines(&terminal), ["abcdefghij", "1", "2", "3"]);

    terminal.resize(TerminalSize::new(1, 1));
    assert_eq!(terminal.size(), TerminalSize::new(2, 1));
    assert_eq!(lines(&terminal), ["3"]);
    terminal.resize(TerminalSize::new(10, 5));
    terminal.scroll(Scroll::Top);
    assert_eq!(lines(&terminal)[0], "abcdefghij");
}

#[test]
fn character_selection() {
    let mut terminal = with(10, 3, "one two\r\nthree");
    assert!(!terminal.has_selection());
    assert_eq!(terminal.selected_text(), None);

    terminal.start_selection(SelectionKind::Characters, at(4, 0), CellSide::Left);
    assert!(!terminal.has_selection());
    assert_eq!(terminal.selected_text(), None);

    terminal.extend_selection(at(2, 1), CellSide::Right);
    assert!(terminal.has_selection());
    assert_eq!(terminal.selected_text().as_deref(), Some("two\nthr"));

    let frame = snapshot(&terminal);
    assert!(!frame.row(0)[3].selected);
    assert!(frame.row(0)[4].selected);
    assert!(frame.row(1)[2].selected);
    assert!(!frame.row(1)[3].selected);

    terminal.clear_selection();
    assert!(!terminal.has_selection());
    assert!(
        snapshot(&terminal)
            .rows()
            .flatten()
            .all(|cell| !cell.selected)
    );
}

#[test]
fn word_and_line_selection() {
    let mut terminal = with(20, 3, "ls /var/log now   ");
    select(&mut terminal, SelectionKind::Words, (5, 0), (5, 0));
    assert_eq!(terminal.selected_text().as_deref(), Some("/var/log"));
    select(&mut terminal, SelectionKind::Lines, (5, 0), (5, 0));
    assert_eq!(terminal.selected_text().as_deref(), Some("ls /var/log now"));
    select(&mut terminal, SelectionKind::Lines, (0, 1), (0, 1));
    assert_eq!(terminal.selected_text(), None);
}

#[test]
fn selection_joins_wrapped_lines_and_clamps_positions() {
    let mut terminal = with(5, 3, "abcdefgh\r\nij");
    select(&mut terminal, SelectionKind::Characters, (0, 0), (999, 999));
    assert_eq!(terminal.selected_text().as_deref(), Some("abcdefgh\nij"));
    select(&mut terminal, SelectionKind::Lines, (0, 1), (0, 1));
    assert_eq!(terminal.selected_text().as_deref(), Some("abcdefgh"));
}

#[test]
fn selected_tabs_and_marks_stay_text() {
    let mut terminal = with(20, 2, "a\tbe\u{301}");
    select(&mut terminal, SelectionKind::Lines, (0, 0), (0, 0));
    assert_eq!(terminal.selected_text().as_deref(), Some("a\tbe\u{301}"));
    assert_eq!(snapshot(&terminal).row(0)[1].character, ' ');
}

#[test]
fn selecting_half_of_a_wide_character_selects_both_cells() {
    let mut terminal = with(10, 2, "\u{4e16}x");
    select(&mut terminal, SelectionKind::Characters, (1, 0), (2, 0));
    let frame = snapshot(&terminal);
    assert!(frame.row(0)[0].selected && frame.row(0)[1].selected);
    assert_eq!(terminal.selected_text().as_deref(), Some("\u{4e16}x"));
}

#[test]
fn selection_while_scrolled_back_follows_the_text() {
    let mut terminal = with(10, 3, &numbered(1..11));
    terminal.scroll(Scroll::Lines(5));
    select(&mut terminal, SelectionKind::Lines, (0, 0), (0, 0));
    assert_eq!(terminal.selected_text().as_deref(), Some("3"));
    assert!(snapshot(&terminal).row(0)[0].selected);

    terminal.advance(numbered(11..14).as_bytes());
    assert_eq!(terminal.selected_text().as_deref(), Some("3"));
    terminal.scroll(Scroll::Bottom);
    assert!(
        snapshot(&terminal)
            .rows()
            .flatten()
            .all(|cell| !cell.selected)
    );
}

#[test]
fn titles_are_cleaned() {
    let mut terminal = terminal(10, 2);
    assert_eq!(terminal.title(), None);
    terminal.advance("\x1b]0;a\u{9b}b\x07".as_bytes());
    assert_eq!(terminal.title(), Some("ab"));

    let long = format!("\x1b]2;{}\x07after", "t".repeat(100_000));
    terminal.advance(long.as_bytes());
    assert_eq!(terminal.title().map(str::len), Some(MAX_TITLE_CHARS));
    assert_eq!(lines(&terminal)[0], "after");

    terminal.advance(b"\x1b[22t\x1b]2;other\x07\x1b[23t");
    assert_eq!(terminal.title().map(str::len), Some(MAX_TITLE_CHARS));
    terminal.advance(b"\x1bc");
    assert_eq!(terminal.title(), None);
}

#[test]
fn over_long_commands_are_cut_before_the_parser() {
    let mut limiter = OscLimiter::default();
    let mut passed = 0;
    limiter.feed(b"\x1b]2;", |part| passed += part.len());
    for _ in 0..100 {
        limiter.feed(&[b'x'; 1000], |part| passed += part.len());
    }
    assert_eq!(passed, MAX_OSC_BYTES + 2);

    let mut after = Vec::new();
    limiter.feed(b"yy\x07text", |part| after.extend_from_slice(part));
    assert_eq!(after, b"\x07text");
}

#[test]
fn the_clipboard_is_not_reachable() {
    let mut terminal = with(10, 2, "x");
    let before = snapshot(&terminal);
    assert!(terminal.advance(b"\x1b]52;c;aGVsbG8=\x07").is_empty());
    assert!(terminal.advance(b"\x1b]52;c;?\x07").is_empty());
    assert_eq!(snapshot(&terminal), before);
    assert_eq!(terminal.title(), None);
}

#[test]
fn a_synchronized_update_is_held_until_it_ends() {
    let mut terminal = terminal(10, 2);
    assert_eq!(terminal.sync_deadline(), None);
    assert!(terminal.end_sync().is_empty());

    let start = Instant::now();
    assert!(terminal.advance(b"\x1b[?2026hheld\x1b[5n").is_empty());
    assert!(terminal.sync_deadline().is_some_and(|end| end > start));
    assert_eq!(lines(&terminal)[0], "");

    assert_eq!(terminal.end_sync(), b"\x1b[0n");
    assert_eq!(terminal.sync_deadline(), None);
    assert_eq!(lines(&terminal)[0], "held");

    terminal.advance(b"\x1b[?2026h more\x1b[?2026l");
    assert_eq!(terminal.sync_deadline(), None);
    assert_eq!(lines(&terminal)[0], "held more");
}

#[test]
fn input_modes_follow_the_program() {
    let mut terminal = terminal(10, 2);
    let initial = InputModes {
        alternate_scroll: true,
        ..InputModes::default()
    };
    assert_eq!(terminal.input_modes(), initial);

    terminal.advance(b"\x1b[?1h\x1b[?2004h\x1b[?1049h\x1b[20h\x1b[?1007l");
    let changed = InputModes {
        application_cursor: true,
        bracketed_paste: true,
        alternate_screen: true,
        alternate_scroll: false,
        newline: true,
        mouse: MouseReporting::Off,
        mouse_encoding: MouseEncoding::Classic,
    };
    assert_eq!(terminal.input_modes(), changed);
}

#[test]
fn mouse_modes_follow_the_program() {
    use MouseEncoding::{Classic, Sgr, Utf8};
    use MouseReporting::{Clicks, Drags, Motion, Off};
    let mut terminal = terminal(10, 2);
    let rows: &[(&str, MouseReporting, MouseEncoding)] = &[
        ("\x1b[?1000h", Clicks, Classic),
        ("\x1b[?1000l", Off, Classic),
        ("\x1b[?1002h", Drags, Classic),
        ("\x1b[?1002l", Off, Classic),
        ("\x1b[?1003h", Motion, Classic),
        ("\x1b[?1003l", Off, Classic),
        ("\x1b[?1005h", Off, Utf8),
        ("\x1b[?1005l", Off, Classic),
        ("\x1b[?1006h", Off, Sgr),
        ("\x1b[?1006l", Off, Classic),
        // The last one asked for counts.
        ("\x1b[?1000h\x1b[?1002h", Drags, Classic),
        ("\x1b[?1003h", Motion, Classic),
        ("\x1b[?1000h", Clicks, Classic),
        ("\x1b[?1005h\x1b[?1006h", Clicks, Sgr),
        ("\x1b[?1005h", Clicks, Utf8),
        // A full reset.
        ("\x1bc", Off, Classic),
        ("\x1b[?1003h\x1b[?1006h", Motion, Sgr),
        ("\x1bc", Off, Classic),
    ];
    for (step, &(output, mouse, encoding)) in rows.iter().enumerate() {
        terminal.advance(output.as_bytes());
        let modes = terminal.input_modes();
        assert_eq!(
            (modes.mouse, modes.mouse_encoding),
            (mouse, encoding),
            "step {step}: {output:?}"
        );
    }
}

/// A repeatable pseudo-random generator (xorshift).
struct Random(u64);

impl Random {
    fn below(&mut self, limit: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % limit as u64) as usize
    }
}

/// Random bytes, weighted towards escape sequences.
fn noise(random: &mut Random) -> Vec<u8> {
    const PIECES: &[&[u8]] = &[
        b"\x1b[",
        b"\x1b]",
        b"\x1bP",
        b"\x1b",
        b"\x07",
        b";",
        b"?",
        b" ",
        b"$",
        b"0",
        b"1",
        b"2",
        b"5",
        b"9",
        b"999",
        b"65535",
        b"h",
        b"l",
        b"m",
        b"r",
        b"H",
        b"J",
        b"K",
        b"L",
        b"M",
        b"P",
        b"S",
        b"T",
        b"X",
        b"@",
        b"b",
        b"q",
        b"t",
        b"n",
        b"c",
        b"A",
        b"B",
        b"C",
        b"D",
        b"E",
        b"F",
        b"G",
        b"I",
        b"Z",
        b"d",
        b"g",
        b"s",
        b"u",
        b"7",
        b"8",
        b"#",
        b"(",
        b"1049",
        b"2004",
        b"\r",
        b"\n",
        b"\t",
        b"\x08",
        b"\x0e",
        b"\x0f",
        b"text",
        "\u{4e16}".as_bytes(),
        "\u{301}".as_bytes(),
        b"\xe4",
        b"\xb8",
        b"\xff",
    ];
    let mut bytes = Vec::new();
    for _ in 0..600 {
        if random.below(20) == 0 {
            bytes.push(random.below(256) as u8);
        } else {
            bytes.extend_from_slice(PIECES[random.below(PIECES.len())]);
        }
    }
    bytes
}

#[test]
fn chunking_does_not_change_the_result() {
    let mut random = Random(0x1234_5678_9abc_def1);
    for round in 0..300 {
        let bytes = noise(&mut random);
        let mut whole = terminal(7, 4);
        let mut single = terminal(7, 4);
        let reply = whole.advance(&bytes);
        let replies: Vec<u8> = bytes
            .iter()
            .flat_map(|byte| single.advance(std::slice::from_ref(byte)))
            .collect();
        assert_eq!(snapshot(&whole), snapshot(&single), "round {round}");
        assert_eq!(reply, replies, "round {round}");
        assert_eq!(whole.title(), single.title(), "round {round}");
        assert_eq!(whole.input_modes(), single.input_modes(), "round {round}");
    }
}

#[test]
fn random_output_resizes_and_selections_do_not_panic() {
    let mut random = Random(0x0fed_cba9_8765_4321);
    let mut frame = Snapshot::default();
    let kinds = [
        SelectionKind::Characters,
        SelectionKind::Words,
        SelectionKind::Lines,
    ];
    let sides = [CellSide::Left, CellSide::Right];
    for round in 0..200 {
        let mut terminal = terminal(8, 4);
        if round % 2 == 0 {
            terminal.expect_redraws();
        }
        for _ in 0..30 {
            let bytes = noise(&mut random);
            terminal.advance(&bytes[..random.below(bytes.len().min(200))]);
            let mut position = || at(random.below(12) as u16, random.below(8) as u16);
            let (from, to) = (position(), position());
            match random.below(8) {
                0 => terminal.resize(TerminalSize::new(from.column, from.row)),
                1 => terminal.scroll(Scroll::Lines(random.below(20) as i32 - 10)),
                2 => terminal.start_selection(kinds[random.below(3)], from, sides[random.below(2)]),
                3 => terminal.extend_selection(to, sides[random.below(2)]),
                4 => drop(terminal.end_sync()),
                _ => {}
            }
            let _ = terminal.selected_text();
            terminal.snapshot(&mut frame);
        }
    }
}

fn terminal_with_redraws(columns: u16, rows: u16) -> Terminal {
    let mut terminal = terminal(columns, rows);
    terminal.expect_redraws();
    terminal
}

/// A terminal behind a console that draws the screen again. Lines 1 to 9 and a
/// prompt, of which the last rows are on the screen.
fn redrawn(rows: u16) -> Terminal {
    let mut terminal = terminal_with_redraws(10, rows);
    let text: String = (1..=9).map(|line| format!("line {line}\r\n")).collect();
    terminal.advance(text.as_bytes());
    terminal.advance(b">");
    terminal
}

/// What the console draws after a new size.
fn draw(terminal: &mut Terminal, rows: &[&str], cursor: (usize, usize)) {
    let rows = rows.join("\x1b[K\r\n");
    let (row, column) = cursor;
    let drawing = format!("\x1b[?25l\x1b[H{rows}\x1b[K\x1b[{row};{column}H\x1b[?25h");
    // It can arrive in parts.
    for part in drawing.as_bytes().chunks(7) {
        terminal.advance(part);
    }
}

#[test]
fn a_redrawn_screen_replaces_no_history() {
    let mut terminal = redrawn(3);
    assert_eq!(lines(&terminal), ["line 8", "line 9", ">"]);
    terminal.resize(TerminalSize::new(10, 6));
    draw(
        &mut terminal,
        &["line 8", "line 9", ">", "", "", ""],
        (3, 2),
    );
    // As with any other program: the lines above come back into view.
    let expected = ["line 5", "line 6", "line 7", "line 8", "line 9", ">"];
    assert_eq!(lines(&terminal), expected);
    assert!(!terminal.is_scrolled_back());
    let frame = snapshot(&terminal);
    assert_eq!((frame.scrolled_lines(), frame.history_lines()), (0, 4));
    assert_eq!(frame.cursor().unwrap().position.row, 5);
    // The program knows other rows than the user sees.
    let at = |row| CellPosition { column: 2, row };
    assert_eq!(terminal.program_cell(at(5)), at(2));
    assert_eq!(terminal.program_cell(at(1)), at(0));

    // The rows fill up, and the view follows.
    terminal.advance(b"a\r\nb\r\nc\r\nd\r\ne");
    assert_eq!(lines(&terminal), ["line 9", ">a", "b", "c", "d", "e"]);
    assert!(!terminal.is_scrolled_back());
    terminal.scroll(Scroll::Top);
    assert_eq!(lines(&terminal)[0], "line 1");
}

#[test]
fn scrolling_ends_above_the_empty_rows() {
    let mut terminal = redrawn(3);
    terminal.resize(TerminalSize::new(10, 5));
    draw(&mut terminal, &["line 8", "line 9", ">", "", ""], (3, 2));
    let newest = lines(&terminal);
    terminal.scroll(Scroll::Lines(2));
    assert!(terminal.is_scrolled_back());
    assert_eq!(snapshot(&terminal).scrolled_lines(), 2);
    assert_eq!(lines(&terminal)[0], "line 4");
    // Output does not move what the user looks at.
    terminal.advance(b"new");
    assert_eq!(lines(&terminal)[0], "line 4");
    terminal.scroll(Scroll::Lines(-9));
    assert!(!terminal.is_scrolled_back());
    terminal.scroll(Scroll::PageUp);
    terminal.scroll(Scroll::Bottom);
    assert_eq!(lines(&terminal)[..4], newest[..4]);
    assert_eq!(lines(&terminal)[4], ">new");
}

#[test]
fn a_cleared_redrawn_screen_stays_clear() {
    let mut terminal = redrawn(3);
    terminal.resize(TerminalSize::new(10, 5));
    draw(&mut terminal, &["line 8", "line 9", ">", "", ""], (3, 2));
    draw(&mut terminal, &[">", "", "", "", ""], (1, 2));
    assert_eq!(lines(&terminal), [">", "", "", "", ""]);

    // Also when the prompt is not at the top.
    let mut terminal = redrawn(3);
    terminal.resize(TerminalSize::new(10, 5));
    draw(&mut terminal, &["line 8", "line 9", ">", "", ""], (3, 2));
    draw(&mut terminal, &["", "", "", "", ""], (4, 1));
    terminal.advance(b"\x1b[?25l\x1b[2;1H>\x1b[?25h");
    assert_eq!(lines(&terminal), ["", ">", "", "", ""]);
}

#[test]
fn a_redrawn_screen_that_gets_narrower_has_no_line_twice() {
    let mut terminal = redrawn(3);
    terminal.resize(TerminalSize::new(10, 7));
    draw(
        &mut terminal,
        &["line 8", "line 9", ">", "", "", "", ""],
        (3, 2),
    );
    terminal.resize(TerminalSize::new(5, 7));
    draw(&mut terminal, &["line 8", "line 9", ">", "", ""], (5, 2));
    let expected = ["line ", "7", "line ", "8", "line ", "9", ">"];
    let expected = expected.map(str::trim_end);
    assert_eq!(lines(&terminal), expected);

    // Without a history there is nothing to show in place of the empty rows.
    let mut terminal = terminal_with_redraws(10, 7);
    terminal.advance(b"line 1\r\nline 2\r\n>");
    terminal.resize(TerminalSize::new(5, 7));
    draw(&mut terminal, &["line 1", "line 2", ">", "", ""], (5, 2));
    assert_eq!(lines(&terminal), ["line", "1", "line", "2", ">", "", ""]);
    assert_eq!(snapshot(&terminal).history_lines(), 0);
}

#[test]
fn a_cut_line_of_a_redrawn_screen_keeps_both_parts() {
    let mut terminal = terminal_with_redraws(10, 3);
    terminal.advance(b"0123456789abcdefghij\r\nx\r\n>");
    assert_eq!(lines(&terminal), ["abcdefghij", "x", ">"]);
    terminal.resize(TerminalSize::new(20, 4));
    draw(&mut terminal, &["abcdefghij", "x", ">", ""], (3, 2));
    assert_eq!(lines(&terminal), ["0123456789", "abcdefghij", "x", ">"]);
}

#[test]
fn a_redrawn_screen_keeps_the_selection_and_the_alternate_screen_apart() {
    let mut terminal = redrawn(3);
    let start = CellPosition { column: 0, row: 1 };
    terminal.start_selection(SelectionKind::Lines, start, CellSide::Left);
    assert_eq!(terminal.selected_text().as_deref(), Some("line 9"));
    terminal.resize(TerminalSize::new(10, 5));
    assert_eq!(terminal.selected_text().as_deref(), Some("line 9"));
    terminal.clear_selection();

    terminal.advance(b"\x1b[?1049h\x1b[Hfull");
    assert_eq!(lines(&terminal), ["full", "", "", "", ""]);
    terminal.resize(TerminalSize::new(10, 7));
    draw(&mut terminal, &["full", "", "", "", "", "", ""], (1, 5));
    assert_eq!(lines(&terminal)[0], "full");
    terminal.advance(b"\x1b[?1049l");
    let expected = [
        "line 4", "line 5", "line 6", "line 7", "line 8", "line 9", ">",
    ];
    assert_eq!(lines(&terminal), expected);
}
