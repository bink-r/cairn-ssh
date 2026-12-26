//! Another size for programs behind a console that draws the screen again.
//!
//! The console of Windows does that after every new size. It keeps only the screen:
//! when that gets higher it leaves the text at the top and adds empty rows below,
//! where the emulator takes lines back from the history. What the console then draws
//! would replace those lines, and they would be gone.
//!
//! So the lines stay in the history, and the view rests a little above the newest
//! row, so that the empty rows are out of sight. It looks the same as with any other
//! program, and the view comes down as the rows fill up.

use alacritty_terminal::grid::{Dimensions, Scroll as GridScroll};
use alacritty_terminal::index::Line;
use alacritty_terminal::term::TermMode;
use alacritty_terminal::term::cell::Flags;

use super::{CellPosition, Terminal, TerminalSize, has_text};

/// How the view rests when nobody has scrolled back.
#[derive(Debug, Default)]
pub(super) struct Rest {
    /// The console draws the screen again after a new size.
    is_redrawn: bool,
    /// How many empty rows at the bottom are out of sight.
    hidden: usize,
    /// Whether the user has scrolled further back than that.
    is_left: bool,
}

impl Rest {
    pub(super) fn is_left(&self) -> bool {
        self.is_left
    }
}

impl Terminal {
    /// Expects that the whole screen is drawn again after [`Terminal::resize`], until
    /// [`Terminal::start_over`].
    pub(crate) fn expect_redraws(&mut self) {
        self.rest.is_redrawn = true;
    }

    /// Where a cell of the view is on the screen that the program knows.
    pub fn program_cell(&self, position: CellPosition) -> CellPosition {
        // At most the number of rows, which is a `u16`.
        let hidden = self.hidden_rows() as u16;
        CellPosition {
            row: position.row.saturating_sub(hidden),
            ..position
        }
    }

    /// The scroll offset at which the newest output is in view.
    pub(super) fn hidden_rows(&self) -> usize {
        // The alternate screen has no history to show in place of empty rows.
        if self.is_alternate() {
            0
        } else {
            self.rest.hidden
        }
    }

    pub(super) fn show_newest(&mut self) {
        self.rest.is_left = false;
        self.scroll_to(self.hidden_rows());
    }

    /// Call this after the view was moved.
    pub(super) fn after_scroll(&mut self) {
        let hidden = self.hidden_rows();
        let offset = self.screen.term.grid().display_offset();
        self.rest.is_left = offset > hidden;
        if offset < hidden {
            self.scroll_to(hidden);
        }
    }

    /// Call this after output.
    pub(super) fn settle_view(&mut self) {
        if !self.rest.is_redrawn || self.is_alternate() {
            return;
        }
        let term = &self.screen.term;
        let is_at_top = term.grid().cursor.point.line.0 == 0;
        if is_at_top && term.mode().contains(TermMode::SHOW_CURSOR) {
            // The screen was cleared, so what was above it must not come back. While
            // the console draws, it hides the cursor.
            self.rest.hidden = 0;
        }
        self.limit_hidden();
        if !self.rest.is_left {
            self.scroll_to(self.rest.hidden);
        }
    }

    pub(super) fn resize_screen(&mut self, size: TerminalSize) {
        self.size = size;
        if !self.rest.is_redrawn {
            self.screen.term.resize(size);
            return;
        }
        let is_alternate = self.is_alternate();
        if is_alternate {
            // Its contents are drawn again too, and the lines to keep are below it.
            self.screen.term.swap_alt();
        }
        self.resize_main(size);
        if is_alternate {
            self.screen.term.swap_alt();
        }
    }

    fn resize_main(&mut self, size: TerminalSize) {
        let offset = self.screen.term.grid().display_offset();
        let back = offset.saturating_sub(self.rest.hidden);
        self.screen.term.scroll_display(GridScroll::Bottom);

        let columns = usize::from(size.columns());
        if columns != self.screen.term.columns() {
            self.cut_at_top();
        }
        let expected = self.rows_above_cursor(columns).min(size.screen_lines() - 1);
        // Without the rows below the cursor, the emulator moves no more into the history
        // than it takes back. What was there is drawn again. Both numbers came from a
        // `TerminalSize`.
        let old_columns = self.screen.term.columns() as u16;
        let used = self.screen.term.grid().cursor.point.line.0 as u16 + 1;
        for step in [
            TerminalSize::new(old_columns, used),
            TerminalSize::new(size.columns(), used),
            size,
        ] {
            self.screen.term.resize(step);
        }
        // At most the number of rows.
        let row = self.screen.term.grid().cursor.point.line.0.max(0) as usize;
        let returned = row.saturating_sub(expected);
        if returned > 0 {
            self.push_back(returned);
        }

        self.rest.hidden += returned;
        self.limit_hidden();
        if self.rest.is_left {
            self.scroll_to(self.rest.hidden + back);
        } else {
            self.scroll_to(self.rest.hidden);
        }
    }

    /// Ends a line at the top of the screen that began in the history. The console
    /// does not know its beginning, so the parts must not be joined again.
    fn cut_at_top(&mut self) {
        let grid = self.screen.term.grid_mut();
        if grid.history_size() > 0 {
            let last = grid.last_column();
            grid[Line(-1)][last].flags.remove(Flags::WRAPLINE);
        }
    }

    /// How many rows are above the cursor once the text of the screen is wrapped at
    /// another width.
    fn rows_above_cursor(&self, columns: usize) -> usize {
        let grid = self.screen.term.grid();
        let cursor = grid.cursor.point;
        let mut rows = 0;
        // The cells of the line so far, which can take several rows.
        let mut cells = 0;
        for line in 0..cursor.line.0 {
            let row = &grid[Line(line)][..];
            let wraps = row
                .last()
                .is_some_and(|cell| cell.flags.contains(Flags::WRAPLINE));
            if wraps {
                cells += row.len();
            } else {
                cells += row.iter().rposition(has_text).map_or(0, |last| last + 1);
                rows += cells.div_ceil(columns).max(1);
                cells = 0;
            }
        }
        rows + (cells + cursor.column.0) / columns
    }

    /// Moves the top rows of the screen back into the history.
    fn push_back(&mut self, count: usize) {
        let term = &mut self.screen.term;
        let region = Line(0)..Line(term.bottommost_line().0 + 1);
        let selection = term.selection.take();
        let grid = term.grid_mut();
        // New rows would get the background color of the cursor.
        let template = std::mem::take(&mut grid.cursor.template);
        grid.scroll_up(&region, count);
        grid.cursor.template = template;
        // At most the number of rows.
        let moved = count as i32;
        for cursor in [&mut grid.cursor, &mut grid.saved_cursor] {
            cursor.point.line = Line((cursor.point.line.0 - moved).max(0));
        }
        term.selection = selection.and_then(|old| old.rotate(&*term, &region, moved));
    }

    /// Hides no row with text, and no more than the history can fill.
    fn limit_hidden(&mut self) {
        if self.rest.hidden == 0 {
            return;
        }
        let grid = self.screen.term.grid();
        let last = grid.bottommost_line().0;
        let last_text = (0..=last).rev().find(|line| !grid[Line(*line)].is_clear());
        let Some(last_text) = last_text else {
            // Whoever clears the whole screen wants to see it empty.
            self.rest.hidden = 0;
            return;
        };
        // The console hides the cursor while it draws, and moves it all over the screen.
        let is_shown = self.screen.term.mode().contains(TermMode::SHOW_CURSOR);
        let used = if is_shown {
            last_text.max(grid.cursor.point.line.0)
        } else {
            last_text
        };
        // Both are rows of the screen, and `used` is not below the last.
        let empty = (last - used) as usize;
        self.rest.hidden = self.rest.hidden.min(empty).min(grid.history_size());
    }

    fn scroll_to(&mut self, offset: usize) {
        let now = self.screen.term.grid().display_offset();
        // Both are at most `MAX_SCROLLBACK`.
        let change = offset as i32 - now as i32;
        self.screen.term.scroll_display(GridScroll::Delta(change));
    }

    fn is_alternate(&self) -> bool {
        self.screen.term.mode().contains(TermMode::ALT_SCREEN)
    }
}
