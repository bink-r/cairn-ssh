//! The screen model.

mod redraw;

use std::sync::{Arc, Mutex, PoisonError};
use std::time::Instant;

use alacritty_terminal::Term;
use alacritty_terminal::event::{Event, EventListener};
use alacritty_terminal::grid::{Cursor, Dimensions, Scroll as GridScroll};
use alacritty_terminal::index::{Column, Line, Point, Side};
use alacritty_terminal::selection::{Selection, SelectionRange, SelectionType};
use alacritty_terminal::term::cell::{Cell as GridCell, Flags};
use alacritty_terminal::term::{Config, Osc52, TermMode};
use alacritty_terminal::vte::ansi::{
    Attr, CharsetIndex, ClearMode, CursorShape, CursorStyle, Handler, LineClearMode, Mode,
    PrivateMode, Processor, Rgb, StandardCharset, TabulationClearMode,
};

use redraw::Rest;

use super::line::{Answered, CommandLine, Follower};
use super::palette::Palette;
use super::snapshot::{CellPosition, Snapshot};
use super::{InputModes, MouseEncoding, MouseReporting};

/// The longest scrollback a terminal keeps, whatever the caller asks for.
const MAX_SCROLLBACK: usize = 1_000_000;

/// The longest operating system command (titles, colors) that is read. The
/// parser would otherwise buffer an unterminated one without limit.
const MAX_OSC_BYTES: usize = 4096;

/// The longest window title, in characters.
const MAX_TITLE_CHARS: usize = 256;

/// The most zero-width characters one cell keeps.
const MAX_COMBINING: usize = 16;

/// The distance between the default tab stops.
const TAB_WIDTH: usize = 8;

/// The size of the screen in cells.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TerminalSize {
    columns: u16,
    rows: u16,
}

impl TerminalSize {
    /// Creates a size. It is raised to at least 2 columns, so that a wide
    /// character fits, and 1 row.
    pub fn new(columns: u16, rows: u16) -> Self {
        TerminalSize {
            columns: columns.max(2),
            rows: rows.max(1),
        }
    }

    /// Number of columns.
    pub fn columns(self) -> u16 {
        self.columns
    }

    /// Number of rows.
    pub fn rows(self) -> u16 {
        self.rows
    }
}

impl Default for TerminalSize {
    fn default() -> Self {
        TerminalSize::new(80, 24)
    }
}

impl Dimensions for TerminalSize {
    fn total_lines(&self) -> usize {
        self.screen_lines()
    }

    fn screen_lines(&self) -> usize {
        usize::from(self.rows)
    }

    fn columns(&self) -> usize {
        usize::from(self.columns)
    }
}

/// A movement of the view through the scrollback.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scroll {
    /// By a number of lines. Positive goes back in history.
    Lines(i32),
    /// One screen back in history.
    PageUp,
    /// One screen towards the newest output.
    PageDown,
    /// To the oldest line.
    Top,
    /// To the newest output.
    Bottom,
}

/// The half of a cell the pointer is on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CellSide {
    /// The left half.
    Left,
    /// The right half.
    Right,
}

impl From<CellSide> for Side {
    fn from(side: CellSide) -> Self {
        match side {
            CellSide::Left => Side::Left,
            CellSide::Right => Side::Right,
        }
    }
}

/// What a selection is made of.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SelectionKind {
    /// Single characters, as when dragging.
    Characters,
    /// Whole words, as after a double click.
    Words,
    /// Whole lines, as after a triple click.
    Lines,
}

/// An emulated terminal: the screen, its history, and the selection.
///
/// All input to it comes from the remote side and is untrusted.
pub struct Terminal {
    screen: Screen,
    parser: Processor,
    limiter: OscLimiter,
    size: TerminalSize,
    scrollback: usize,
    rest: Rest,
}

impl Terminal {
    /// Creates an empty terminal that keeps up to `scrollback` lines of history,
    /// at most one million.
    pub fn new(size: TerminalSize, scrollback: usize, palette: Palette) -> Self {
        let scrollback = scrollback.min(MAX_SCROLLBACK);
        let config = Config {
            scrolling_history: scrollback,
            // Remote programs must not reach the local clipboard.
            osc52: Osc52::Disabled,
            ..Config::default()
        };
        let events = Listener::default();
        Terminal {
            screen: Screen {
                term: Term::new(config, &size, events.clone()),
                events,
                palette,
                title: None,
                reply: Vec::new(),
                follower: Follower::default(),
            },
            parser: Processor::new(),
            limiter: OscLimiter::default(),
            size,
            scrollback,
            rest: Rest::default(),
        }
    }

    /// Feeds output from the remote side into the terminal. Returns the bytes
    /// the terminal answers with, which must be sent to the remote side.
    pub fn advance(&mut self, bytes: &[u8]) -> Vec<u8> {
        let before = self.view_position();
        self.limiter.feed(bytes, |part| {
            self.parser.advance(&mut self.screen, part);
        });
        self.keep_view(before);
        self.settle_view();
        self.screen.follower.after_output();
        self.screen.take_reply()
    }

    /// Call this with what the user sends to the shell, before it is sent. The
    /// terminal then knows the command that is being typed.
    pub fn before_input(&mut self, bytes: &[u8]) {
        self.screen.follower.before_input(&self.screen.term, bytes);
    }

    /// The command that is being typed at the prompt of the shell. `None` in other
    /// programs, for answers to a question, and whenever it is not certain.
    pub fn command_line(&self) -> Option<CommandLine> {
        self.screen.follower.line(&self.screen.term)
    }

    /// Does not follow commands until [`Terminal::start_over`].
    pub(crate) fn ignore_commands(&mut self) {
        self.screen.follower.turn_off();
    }

    /// The commands that were run since the last call.
    pub(crate) fn take_entered(&mut self) -> Vec<String> {
        self.screen.follower.take_entered()
    }

    /// The commands since the last call to which there was an answer, up to the next
    /// key of the user.
    pub(crate) fn take_answered(&mut self) -> Vec<Answered> {
        self.screen.follower.take_answered()
    }

    /// When a synchronized update that holds back output expires, if one is
    /// running. Call [`Terminal::end_sync`] once this time has passed.
    pub fn sync_deadline(&self) -> Option<Instant> {
        self.parser.sync_timeout().sync_timeout()
    }

    /// Ends a synchronized update and shows the output it held back. Returns
    /// bytes to send, as [`Terminal::advance`] does.
    pub fn end_sync(&mut self) -> Vec<u8> {
        if self.sync_deadline().is_some() {
            let before = self.view_position();
            self.parser.stop_sync(&mut self.screen);
            self.keep_view(before);
            self.settle_view();
        }
        self.screen.take_reply()
    }

    /// Changes the size of the screen and reflows wrapped lines.
    pub fn resize(&mut self, size: TerminalSize) {
        self.resize_screen(size);
    }

    /// Prepares for the output of another program. The text stays, and `note`
    /// goes below it. Nothing else that the program before has set is left, such
    /// as its colors, its title, or that it reads the mouse. `note` must not hold
    /// control characters.
    pub fn start_over(&mut self, note: &str) {
        self.end_sync();
        if self.screen.term.mode().contains(TermMode::ALT_SCREEN) {
            self.screen.term.swap_alt();
        }
        if !self.rest.is_left() {
            // The next program starts without hidden rows.
            self.screen.term.scroll_display(GridScroll::Bottom);
        }
        let fresh = Terminal::new(self.size, self.scrollback, self.screen.palette.clone());
        let mut old = std::mem::replace(self, fresh);
        std::mem::swap(old.screen.term.grid_mut(), self.screen.term.grid_mut());

        let grid = self.screen.term.grid_mut();
        // These also hold colors and character sets.
        grid.cursor = Cursor::default();
        grid.saved_cursor = Cursor::default();
        let last = grid.bottommost_line().0;
        let used = (0..=last)
            .rev()
            .find(|line| grid[Line(*line)][..].iter().any(has_text));
        let mut text = String::new();
        if let Some(line) = used {
            grid.cursor.point.line = Line(line);
            text.push_str("\r\n");
        }
        text.push_str("\x1b[2m");
        text.push_str(note);
        text.push_str("\x1b[0m\r\n");
        self.advance(text.as_bytes());
    }

    /// The size of the screen.
    pub fn size(&self) -> TerminalSize {
        self.size
    }

    /// Replaces the colors, for example after a theme change.
    pub fn set_palette(&mut self, palette: Palette) {
        self.screen.palette = palette;
    }

    /// The window title the remote program set, without control characters.
    pub fn title(&self) -> Option<&str> {
        self.screen.title.as_deref()
    }

    /// The modes that change how input must be sent.
    pub fn input_modes(&self) -> InputModes {
        let mode = self.screen.term.mode();
        // The emulator keeps at most one of each group.
        let mouse = if mode.contains(TermMode::MOUSE_MOTION) {
            MouseReporting::Motion
        } else if mode.contains(TermMode::MOUSE_DRAG) {
            MouseReporting::Drags
        } else if mode.contains(TermMode::MOUSE_REPORT_CLICK) {
            MouseReporting::Clicks
        } else {
            MouseReporting::Off
        };
        let mouse_encoding = if mode.contains(TermMode::SGR_MOUSE) {
            MouseEncoding::Sgr
        } else if mode.contains(TermMode::UTF8_MOUSE) {
            MouseEncoding::Utf8
        } else {
            MouseEncoding::Classic
        };
        InputModes {
            application_cursor: mode.contains(TermMode::APP_CURSOR),
            bracketed_paste: mode.contains(TermMode::BRACKETED_PASTE),
            alternate_screen: mode.contains(TermMode::ALT_SCREEN),
            alternate_scroll: mode.contains(TermMode::ALTERNATE_SCROLL),
            newline: mode.contains(TermMode::LINE_FEED_NEW_LINE),
            mouse,
            mouse_encoding,
        }
    }

    /// Moves the view through the scrollback.
    pub fn scroll(&mut self, scroll: Scroll) {
        let scroll = match scroll {
            Scroll::Lines(lines) => {
                // The emulator adds this to the offset, which must not overflow.
                // Both bounds are far below `i32::MAX`.
                let limit = (self.scrollback + usize::from(self.size.rows)) as i32;
                GridScroll::Delta(lines.clamp(-limit, limit))
            }
            Scroll::PageUp => GridScroll::PageUp,
            Scroll::PageDown => GridScroll::PageDown,
            Scroll::Top => GridScroll::Top,
            Scroll::Bottom => return self.show_newest(),
        };
        self.screen.term.scroll_display(scroll);
        self.after_scroll();
    }

    /// Whether the view is scrolled back into the history.
    pub fn is_scrolled_back(&self) -> bool {
        self.screen.term.grid().display_offset() > self.hidden_rows()
    }

    /// Starts a new selection at a cell of the visible screen.
    pub fn start_selection(&mut self, kind: SelectionKind, position: CellPosition, side: CellSide) {
        let kind = match kind {
            SelectionKind::Characters => SelectionType::Simple,
            SelectionKind::Words => SelectionType::Semantic,
            SelectionKind::Lines => SelectionType::Lines,
        };
        let point = self.grid_point(position);
        self.screen.term.selection = Some(Selection::new(kind, point, side.into()));
    }

    /// Moves the end of the selection. Does nothing without a selection.
    pub fn extend_selection(&mut self, position: CellPosition, side: CellSide) {
        let point = self.grid_point(position);
        if let Some(selection) = self.screen.term.selection.as_mut() {
            selection.update(point, side.into());
        }
    }

    /// Removes the selection.
    pub fn clear_selection(&mut self) {
        self.screen.term.selection = None;
    }

    /// Whether anything is selected.
    pub fn has_selection(&self) -> bool {
        self.selection_range().is_some()
    }

    /// The selected text. Wrapped lines are joined, and the empty cells at the
    /// end of a line are left out.
    pub fn selected_text(&self) -> Option<String> {
        let range = self.selection_range()?;
        let grid = self.screen.term.grid();
        let columns = grid.columns();
        let spacers = Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER;
        let mut text = String::new();

        for line in range.start.line.0..=range.end.line.0 {
            let row = &grid[Line(line)][..];
            let wrapped = row
                .last()
                .is_some_and(|cell| cell.flags.contains(Flags::WRAPLINE));
            let mut first = if line == range.start.line.0 {
                range.start.column.0
            } else {
                0
            };
            let last = if line == range.end.line.0 {
                range.end.column.0
            } else {
                columns - 1
            };
            if row
                .get(first)
                .is_some_and(|cell| cell.flags.contains(Flags::WIDE_CHAR_SPACER))
            {
                first = first.saturating_sub(1);
            }
            let used = if wrapped {
                row.len()
            } else {
                row.iter().rposition(has_text).map_or(0, |last| last + 1)
            };

            let mut in_tab = false;
            let cells = row.iter().enumerate().take(used.min(last + 1)).skip(first);
            for (column, cell) in cells {
                // A tab is followed by the blank cells it jumped over.
                if in_tab && cell.c == ' ' && column % TAB_WIDTH != 0 {
                    continue;
                }
                in_tab = cell.c == '\t';
                if !cell.flags.intersects(spacers) {
                    push_cell(&mut text, cell);
                }
            }

            if line != range.end.line.0 {
                if !wrapped {
                    text.push('\n');
                }
            } else if last == columns - 1
                && row
                    .last()
                    .is_some_and(|cell| cell.flags.contains(Flags::LEADING_WIDE_CHAR_SPACER))
                && line < grid.bottommost_line().0
            {
                // The wide character that did not fit is part of the selection.
                if let Some(cell) = grid[Line(line + 1)][..].first() {
                    push_cell(&mut text, cell);
                }
            }
        }

        (!text.is_empty()).then_some(text)
    }

    /// Copies the visible screen into `snapshot`, reusing its memory.
    pub fn snapshot(&self, snapshot: &mut Snapshot) {
        snapshot.fill(
            &self.screen.term,
            self.size,
            &self.screen.palette,
            self.selection_range(),
            self.hidden_rows(),
        );
    }

    /// The selected cells, or `None` when the selection is empty.
    fn selection_range(&self) -> Option<SelectionRange> {
        let term = &self.screen.term;
        term.selection.as_ref()?.to_range(term)
    }

    /// Converts a position on the screen into one in the grid.
    fn grid_point(&self, position: CellPosition) -> Point {
        let row = position.row.min(self.size.rows - 1);
        let column = position.column.min(self.size.columns - 1);
        let offset = self.screen.term.grid().display_offset();
        // The offset is at most `MAX_SCROLLBACK`.
        Point::new(
            Line(i32::from(row) - offset as i32),
            Column(usize::from(column)),
        )
    }

    /// The scroll offset and history length of the current screen.
    fn view_position(&self) -> (usize, usize) {
        let grid = self.screen.term.grid();
        (grid.display_offset(), grid.history_size())
    }

    /// Keeps the visible text in place after output, if the view is scrolled
    /// back.
    ///
    /// The emulator also moves the view when a scroll region that does not start
    /// at the top scrolls, although that adds nothing to the history.
    fn keep_view(&mut self, (offset, history): (usize, usize)) {
        let (new_offset, new_history) = self.view_position();
        // With a full history, lines drop off the top and the offset has to
        // move although the length stays the same.
        if offset == 0 || new_history < history || new_history >= self.scrollback {
            return;
        }
        let expected = offset + (new_history - history);
        if new_offset > expected {
            // Both are at most `MAX_SCROLLBACK`.
            let back = (new_offset - expected) as i32;
            self.screen.term.scroll_display(GridScroll::Delta(-back));
        }
    }
}

/// Whether a cell shows anything that belongs in copied text.
fn has_text(cell: &GridCell) -> bool {
    cell.c != ' ' || cell.zerowidth().is_some_and(|marks| !marks.is_empty())
}

fn push_cell(text: &mut String, cell: &GridCell) {
    text.push(cell.c);
    text.extend(cell.zerowidth().into_iter().flatten());
}

/// Collects the events of the emulator until [`Screen`] handles them.
#[derive(Clone, Default)]
struct Listener(Arc<Mutex<Vec<Event>>>);

impl Listener {
    fn take(&self) -> Vec<Event> {
        std::mem::take(&mut *self.0.lock().unwrap_or_else(PoisonError::into_inner))
    }
}

impl EventListener for Listener {
    fn send_event(&self, event: Event) {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(event);
    }
}

/// The emulator, behind a filter for what the parser asks it to do.
///
/// Only the requests forwarded here have any effect. Hyperlinks and clipboard
/// access are left out on purpose.
struct Screen {
    term: Term<Listener>,
    events: Listener,
    palette: Palette,
    title: Option<String>,
    reply: Vec<u8>,
    follower: Follower,
}

impl Screen {
    fn handle_events(&mut self) {
        for event in self.events.take() {
            match event {
                Event::PtyWrite(text) => self.reply.extend_from_slice(text.as_bytes()),
                Event::ColorRequest(index, format) => {
                    let color = self.palette.lookup(self.term.colors(), index);
                    let rgb = Rgb {
                        r: color.r,
                        g: color.g,
                        b: color.b,
                    };
                    self.reply.extend_from_slice(format(rgb).as_bytes());
                }
                Event::Title(title) => self.title = Some(title).filter(|title| !title.is_empty()),
                Event::ResetTitle => self.title = None,
                _ => {}
            }
        }
    }

    fn take_reply(&mut self) -> Vec<u8> {
        self.handle_events();
        std::mem::take(&mut self.reply)
    }

    /// The cell that a zero-width character would be added to.
    fn combining_target(&self) -> Point {
        let grid = self.term.grid();
        let cursor = &grid.cursor;
        let mut point = cursor.point;
        if !cursor.input_needs_wrap {
            point.column.0 = point.column.0.saturating_sub(1);
        }
        if grid[point.line][point.column]
            .flags
            .contains(Flags::WIDE_CHAR_SPACER)
        {
            point.column.0 = point.column.0.saturating_sub(1);
        }
        point
    }
}

/// Passes requests on to the emulator unchanged.
macro_rules! forward {
    ($(fn $name:ident($($argument:ident: $kind:ty),*);)*) => {
        $(
            fn $name(&mut self, $($argument: $kind),*) {
                Handler::$name(&mut self.term, $($argument),*);
            }
        )*
    };
}

impl Handler for Screen {
    fn input(&mut self, character: char) {
        self.follower.output(character);
        let target = self.combining_target();
        Handler::input(&mut self.term, character);

        // Without a limit, one cell could collect marks for ever. The emulator
        // cannot remove single marks, so the cell is rebuilt.
        let cell = &mut self.term.grid_mut()[target.line][target.column];
        if let Some(marks) = cell.zerowidth()
            && marks.len() > MAX_COMBINING
        {
            let kept: Vec<char> = marks.iter().copied().take(MAX_COMBINING).collect();
            cell.extra = None;
            for mark in kept {
                cell.push_zerowidth(mark);
            }
        }
    }

    fn linefeed(&mut self) {
        self.follower.before_line_feed(&self.term);
        Handler::linefeed(&mut self.term);
    }

    fn set_title(&mut self, title: Option<String>) {
        // Cleaned here, so that the emulator's title stack stays small too.
        let title = title.map(|title| {
            title
                .chars()
                .filter(|character| !character.is_control())
                .take(MAX_TITLE_CHARS)
                .collect()
        });
        Handler::set_title(&mut self.term, title);
    }

    fn dynamic_color_sequence(&mut self, prefix: String, index: usize, terminator: &str) {
        Handler::dynamic_color_sequence(&mut self.term, prefix, index, terminator);
        // Answer now, so that later output cannot change the answer.
        self.handle_events();
    }

    fn reset_state(&mut self) {
        Handler::reset_state(&mut self.term);
        // The emulator drops its title without reporting it.
        self.handle_events();
        self.title = None;
    }

    forward! {
        fn set_cursor_style(style: Option<CursorStyle>);
        fn set_cursor_shape(shape: CursorShape);
        fn goto(line: i32, column: usize);
        fn goto_line(line: i32);
        fn goto_col(column: usize);
        fn insert_blank(count: usize);
        fn move_up(lines: usize);
        fn move_down(lines: usize);
        fn identify_terminal(intermediate: Option<char>);
        fn device_status(argument: usize);
        fn move_forward(columns: usize);
        fn move_backward(columns: usize);
        fn move_down_and_cr(lines: usize);
        fn move_up_and_cr(lines: usize);
        fn put_tab(count: u16);
        fn backspace();
        fn carriage_return();
        fn newline();
        fn set_horizontal_tabstop();
        fn scroll_up(lines: usize);
        fn scroll_down(lines: usize);
        fn insert_blank_lines(lines: usize);
        fn delete_lines(lines: usize);
        fn erase_chars(count: usize);
        fn delete_chars(count: usize);
        fn move_backward_tabs(count: u16);
        fn move_forward_tabs(count: u16);
        fn save_cursor_position();
        fn restore_cursor_position();
        fn clear_line(mode: LineClearMode);
        fn clear_screen(mode: ClearMode);
        fn clear_tabs(mode: TabulationClearMode);
        fn reverse_index();
        fn terminal_attribute(attribute: Attr);
        fn set_mode(mode: Mode);
        fn unset_mode(mode: Mode);
        fn report_mode(mode: Mode);
        fn set_private_mode(mode: PrivateMode);
        fn unset_private_mode(mode: PrivateMode);
        fn report_private_mode(mode: PrivateMode);
        fn set_scrolling_region(top: usize, bottom: Option<usize>);
        fn set_keypad_application_mode();
        fn unset_keypad_application_mode();
        fn set_active_charset(index: CharsetIndex);
        fn configure_charset(index: CharsetIndex, charset: StandardCharset);
        fn set_color(index: usize, color: Rgb);
        fn reset_color(index: usize);
        fn decaln();
        fn push_title();
        fn pop_title();
        fn text_area_size_chars();
    }
}

/// Drops the excess of over-long operating system commands before the parser
/// sees them. It follows the parser far enough to know when one is being read.
#[derive(Debug, Default)]
enum OscLimiter {
    /// Anything that is not one of the states below.
    #[default]
    Other,
    /// After an escape character.
    Escape,
    /// Inside a command, with the number of bytes read so far.
    Command(usize),
}

impl OscLimiter {
    /// Passes `bytes` to `sink`, in parts if some have to be left out.
    fn feed(&mut self, bytes: &[u8], mut sink: impl FnMut(&[u8])) {
        let mut rest = bytes;
        while let Some(dropped) = rest.iter().position(|&byte| !self.keep(byte)) {
            let (kept, after) = rest.split_at(dropped);
            sink(kept);
            rest = after.get(1..).unwrap_or(&[]);
        }
        sink(rest);
    }

    fn keep(&mut self, byte: u8) -> bool {
        const ESCAPE: u8 = 0x1B;
        match (&mut *self, byte) {
            (_, ESCAPE) => *self = OscLimiter::Escape,
            (OscLimiter::Escape, b']') => *self = OscLimiter::Command(0),
            // Cancel, substitute, and every byte that completes or extends
            // another escape sequence.
            (OscLimiter::Escape, 0x18 | 0x1A | 0x20..=0x7E) => *self = OscLimiter::Other,
            // Bell, cancel, and substitute end a command.
            (OscLimiter::Command(_), 0x07 | 0x18 | 0x1A) => *self = OscLimiter::Other,
            // The parser ignores other control characters in a command.
            (OscLimiter::Command(_), 0x00..=0x1F) => {}
            (OscLimiter::Command(length), _) => {
                if *length >= MAX_OSC_BYTES {
                    return false;
                }
                *length += 1;
            }
            _ => {}
        }
        true
    }
}

#[cfg(test)]
mod tests;
