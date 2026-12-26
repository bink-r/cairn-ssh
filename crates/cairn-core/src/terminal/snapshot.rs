//! A copy of the visible screen for drawing.

use alacritty_terminal::Term;
use alacritty_terminal::event::EventListener;
use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Column, Line, Point};
use alacritty_terminal::selection::SelectionRange;
use alacritty_terminal::term::TermMode;
use alacritty_terminal::term::cell::{Cell as GridCell, Flags};
use alacritty_terminal::vte::ansi::{
    Color as AnsiColor, CursorShape as AnsiCursorShape, NamedColor,
};

use super::model::TerminalSize;
use super::palette::Palette;
use crate::theme::Color;

/// A cell on the visible screen. Row 0 is the top row.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CellPosition {
    /// Column, counted from the left.
    pub column: u16,
    /// Row, counted from the top.
    pub row: u16,
}

/// The text attributes of a cell that affect which glyph is drawn and how.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CellStyle {
    /// Bold text.
    pub bold: bool,
    /// Italic text.
    pub italic: bool,
    /// Underlined text, with any kind of underline.
    pub underline: bool,
    /// Struck-through text.
    pub strikethrough: bool,
}

/// How many columns a cell takes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum CellWidth {
    /// An ordinary character.
    #[default]
    Single,
    /// The first of the two cells of a wide character.
    Wide,
    /// The second cell of a wide character, or the filler at the end of a line
    /// where a wide character did not fit. Only its background is drawn.
    Spacer,
}

/// One cell of the screen, with its final colors.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cell {
    /// The character, a space for an empty cell.
    pub character: char,
    /// Zero-width characters that combine with `character`.
    pub combining: Option<Box<str>>,
    /// Text color.
    pub foreground: Color,
    /// Background color, or `None` for the default background.
    pub background: Option<Color>,
    /// Text attributes.
    pub style: CellStyle,
    /// Width of the cell.
    pub width: CellWidth,
    /// Whether the cell is part of the selection.
    pub selected: bool,
}

impl Cell {
    /// The content of a cell before it is filled.
    const BLANK: Cell = Cell {
        character: ' ',
        combining: None,
        foreground: TRANSPARENT,
        background: None,
        style: CellStyle {
            bold: false,
            italic: false,
            underline: false,
            strikethrough: false,
        },
        width: CellWidth::Single,
        selected: false,
    };
}

/// The shape of the text cursor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CursorShape {
    /// Covers the whole cell.
    Block,
    /// A line under the cell.
    Underline,
    /// A vertical line at the left of the cell.
    Beam,
}

/// The visible text cursor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cursor {
    /// Where the cursor is. On a wide character this is its first cell.
    pub position: CellPosition,
    /// The shape the remote program asked for.
    pub shape: CursorShape,
    /// Cursor color.
    pub color: Color,
}

const TRANSPARENT: Color = Color {
    r: 0,
    g: 0,
    b: 0,
    a: 0,
};

/// The visible screen at one moment.
///
/// Reuse one value from frame to frame, so that its memory is reused. A default
/// snapshot has no rows until a terminal fills it.
#[derive(Debug, Clone, PartialEq)]
pub struct Snapshot {
    size: TerminalSize,
    /// All rows, one after another.
    cells: Vec<Cell>,
    cursor: Option<Cursor>,
    scrolled_lines: usize,
    history_lines: usize,
    background: Color,
}

impl Default for Snapshot {
    fn default() -> Self {
        Snapshot {
            size: TerminalSize::default(),
            cells: Vec::new(),
            cursor: None,
            scrolled_lines: 0,
            history_lines: 0,
            background: TRANSPARENT,
        }
    }
}

impl Snapshot {
    /// The size of the screen.
    pub fn size(&self) -> TerminalSize {
        self.size
    }

    /// The cells of one row, or an empty slice when `row` is out of range.
    pub fn row(&self, row: u16) -> &[Cell] {
        let columns = usize::from(self.size.columns());
        let start = usize::from(row) * columns;
        self.cells.get(start..start + columns).unwrap_or(&[])
    }

    /// All rows from top to bottom.
    pub fn rows(&self) -> impl Iterator<Item = &[Cell]> {
        self.cells.chunks(usize::from(self.size.columns()))
    }

    /// The cursor, or `None` when it is hidden or scrolled out of view.
    pub fn cursor(&self) -> Option<Cursor> {
        self.cursor
    }

    /// How many lines the view is scrolled back into history.
    pub fn scrolled_lines(&self) -> usize {
        self.scrolled_lines
    }

    /// How many lines of history there are.
    pub fn history_lines(&self) -> usize {
        self.history_lines
    }

    /// The default background color.
    pub fn background(&self) -> Color {
        self.background
    }

    /// Replaces the contents with the visible screen of `term`. With `hidden_rows`
    /// at its bottom out of sight, the view is not scrolled back.
    pub(super) fn fill<T: EventListener>(
        &mut self,
        term: &Term<T>,
        size: TerminalSize,
        palette: &Palette,
        selection: Option<SelectionRange>,
        hidden_rows: usize,
    ) {
        let grid = term.grid();
        let overrides = term.colors();
        let columns = usize::from(size.columns());
        let offset = grid.display_offset();

        self.size = size;
        self.scrolled_lines = offset.saturating_sub(hidden_rows);
        self.history_lines = grid.history_size().saturating_sub(hidden_rows);
        self.background = palette.lookup(overrides, NamedColor::Background as usize);
        self.cells
            .resize(columns * usize::from(size.rows()), Cell::BLANK);

        for (row, cells) in self.cells.chunks_mut(columns).enumerate() {
            // Both are bounded by the history and screen size.
            let line = Line(row as i32 - offset as i32);
            let source = &grid[line][..];
            for (column, (cell, source)) in cells.iter_mut().zip(source).enumerate() {
                fill_cell(cell, source, palette, term, self.background);
                cell.selected =
                    selection.is_some_and(|range| range.contains(Point::new(line, Column(column))));
            }
            select_wide_pairs(cells);
        }

        self.cursor = cursor(term, size, palette);
    }
}

fn fill_cell<T: EventListener>(
    cell: &mut Cell,
    source: &GridCell,
    palette: &Palette,
    term: &Term<T>,
    default_background: Color,
) {
    let flags = source.flags;
    let overrides = term.colors();
    let (mut foreground, named_dim) = palette.resolve(overrides, source.fg);
    let is_default = source.bg == AnsiColor::Named(NamedColor::Background);
    let mut background = if is_default {
        default_background
    } else {
        palette.resolve(overrides, source.bg).0
    };
    let mut explicit_background = !is_default;

    if flags.contains(Flags::INVERSE) {
        std::mem::swap(&mut foreground, &mut background);
        explicit_background = true;
    }
    if named_dim || flags.contains(Flags::DIM) {
        foreground = halfway(foreground, background);
    }
    if flags.contains(Flags::HIDDEN) {
        foreground = background;
    }

    // A tab is stored as a control character in the cell where it started.
    cell.character = if source.c.is_control() { ' ' } else { source.c };
    match source.zerowidth() {
        Some(marks) if !marks.is_empty() => {
            // Only allocate when the marks differ from the previous frame.
            let unchanged = cell
                .combining
                .as_deref()
                .is_some_and(|old| old.chars().eq(marks.iter().copied()));
            if !unchanged {
                cell.combining = Some(marks.iter().collect::<String>().into_boxed_str());
            }
        }
        _ => cell.combining = None,
    }
    cell.foreground = foreground;
    cell.background = explicit_background.then_some(background);
    cell.style = CellStyle {
        bold: flags.contains(Flags::BOLD),
        italic: flags.contains(Flags::ITALIC),
        underline: flags.intersects(Flags::ALL_UNDERLINES),
        strikethrough: flags.contains(Flags::STRIKEOUT),
    };
    cell.width = if flags.contains(Flags::WIDE_CHAR) {
        CellWidth::Wide
    } else if flags.intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER) {
        CellWidth::Spacer
    } else {
        CellWidth::Single
    };
}

/// Selects both cells of a wide character when either one is selected.
fn select_wide_pairs(cells: &mut [Cell]) {
    let mut rest = cells;
    while let [first, tail @ ..] = rest {
        if first.width == CellWidth::Wide
            && let Some(second) = tail.first_mut()
        {
            let selected = first.selected || second.selected;
            first.selected = selected;
            second.selected = selected;
        }
        rest = tail;
    }
}

fn halfway(from: Color, to: Color) -> Color {
    // The average of two bytes fits in a byte.
    let mix = |a: u8, b: u8| ((u16::from(a) + u16::from(b)) / 2) as u8;
    Color {
        r: mix(from.r, to.r),
        g: mix(from.g, to.g),
        b: mix(from.b, to.b),
        a: from.a,
    }
}

fn cursor<T: EventListener>(
    term: &Term<T>,
    size: TerminalSize,
    palette: &Palette,
) -> Option<Cursor> {
    if !term.mode().contains(TermMode::SHOW_CURSOR) {
        return None;
    }
    let shape = match term.cursor_style().shape {
        AnsiCursorShape::Block | AnsiCursorShape::HollowBlock => CursorShape::Block,
        AnsiCursorShape::Underline => CursorShape::Underline,
        AnsiCursorShape::Beam => CursorShape::Beam,
        AnsiCursorShape::Hidden => return None,
    };

    let grid = term.grid();
    let point = grid.cursor.point;
    let row = usize::try_from(point.line.0).ok()? + grid.display_offset();
    if row >= usize::from(size.rows()) {
        return None;
    }
    let mut column = point.column.0.min(usize::from(size.columns()) - 1);
    if grid[point.line][..]
        .get(column)
        .is_some_and(|cell| cell.flags.contains(Flags::WIDE_CHAR_SPACER))
    {
        column = column.saturating_sub(1);
    }

    Some(Cursor {
        // Both are below the size, which is made of `u16`.
        position: CellPosition {
            column: column as u16,
            row: row as u16,
        },
        shape,
        color: palette.lookup(term.colors(), NamedColor::Cursor as usize),
    })
}
