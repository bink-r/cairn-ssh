//! The terminal: the screen model, and what keys and pasted text mean to it.
//!
//! The emulation comes from alacritty_terminal. None of its types appear in
//! this module's public API, so that front ends do not depend on it.

mod input;
mod line;
mod model;
mod palette;
mod snapshot;

pub use input::{
    MouseAction, MouseButton, encode_key, encode_mouse, encode_paste, encode_text, encode_wheel,
    paste_needs_confirmation,
};
pub(crate) use line::Answered;
pub use line::CommandLine;
pub use model::{CellSide, Scroll, SelectionKind, Terminal, TerminalSize};
pub use palette::Palette;
pub use snapshot::{Cell, CellPosition, CellStyle, CellWidth, Cursor, CursorShape, Snapshot};

/// The terminal modes that change how input is sent. The remote program sets
/// them.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct InputModes {
    /// Unmodified arrow keys, Home, and End use their application form.
    pub application_cursor: bool,
    /// Pasted text is marked as such.
    pub bracketed_paste: bool,
    /// A full-screen program is running, which has no scrollback.
    pub alternate_screen: bool,
    /// The mouse wheel sends arrow keys on the alternate screen.
    pub alternate_scroll: bool,
    /// Enter sends a line feed after the carriage return.
    pub newline: bool,
    /// What the program wants to hear about the mouse.
    pub mouse: MouseReporting,
    /// How mouse reports are written.
    pub mouse_encoding: MouseEncoding,
}

impl InputModes {
    /// The same modes as if the program had not asked for the mouse. For while
    /// the user holds Shift.
    pub fn without_mouse(self) -> Self {
        Self {
            mouse: MouseReporting::Off,
            mouse_encoding: MouseEncoding::Classic,
            ..self
        }
    }
}

/// What the remote program wants to hear about the mouse.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum MouseReporting {
    /// Nothing: the mouse belongs to the front end.
    #[default]
    Off,
    /// Presses, releases, and the wheel (mode 1000).
    Clicks,
    /// Also movement while a button is held (mode 1002).
    Drags,
    /// Also movement without a button (mode 1003).
    Motion,
}

/// How mouse reports are written.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum MouseEncoding {
    /// One byte per value, which reaches column and row 223.
    #[default]
    Classic,
    /// Each value as a UTF-8 character, which reaches column and row 2015
    /// (mode 1005).
    Utf8,
    /// Decimal numbers, without a limit (mode 1006).
    Sgr,
}
