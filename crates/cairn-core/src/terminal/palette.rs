//! Resolving terminal colors.

use alacritty_terminal::term::color::{COUNT, Colors};
use alacritty_terminal::vte::ansi::{Color as AnsiColor, NamedColor, Rgb};

use crate::theme::{Color, TerminalColors};

/// The six channel levels of the 6x6x6 color cube, indices 16 to 231.
const CUBE_LEVELS: [u8; 6] = [0, 95, 135, 175, 215, 255];

/// The colors a terminal draws with, unless the remote program overrides them.
///
/// Indices 0 to 15 and the default colors come from the theme. Indices 16 to
/// 255 are the standard color cube and gray ramp.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Palette {
    indexed: [Color; 256],
    foreground: Color,
    background: Color,
    cursor: Color,
}

impl From<&TerminalColors> for Palette {
    fn from(colors: &TerminalColors) -> Self {
        let mut indexed = [colors.foreground; 256];
        let ansi = colors
            .normal
            .as_array()
            .into_iter()
            .chain(colors.bright.as_array());
        let cube = CUBE_LEVELS.into_iter().flat_map(|r| {
            CUBE_LEVELS
                .into_iter()
                .flat_map(move |g| CUBE_LEVELS.into_iter().map(move |b| opaque(r, g, b)))
        });
        let grays = (0..24u8).map(|step| {
            let level = 8 + 10 * step;
            opaque(level, level, level)
        });
        for (slot, color) in indexed.iter_mut().zip(ansi.chain(cube).chain(grays)) {
            *slot = color;
        }

        Palette {
            indexed,
            foreground: colors.foreground,
            background: colors.background,
            cursor: colors.cursor,
        }
    }
}

impl Palette {
    /// The color at a terminal color index: the program's override if it set
    /// one, and the palette color otherwise.
    pub(super) fn lookup(&self, overrides: &Colors, index: usize) -> Color {
        if index < COUNT
            && let Some(rgb) = overrides[index]
        {
            return opaque(rgb.r, rgb.g, rgb.b);
        }

        if index == NamedColor::Background as usize {
            self.background
        } else if index == NamedColor::Cursor as usize {
            self.cursor
        } else {
            self.indexed.get(index).copied().unwrap_or(self.foreground)
        }
    }

    /// Resolves the color of a cell. The flag is true for the named dim colors,
    /// which the caller dims like text with the dim attribute.
    pub(super) fn resolve(&self, overrides: &Colors, color: AnsiColor) -> (Color, bool) {
        let named = match color {
            AnsiColor::Spec(Rgb { r, g, b }) => return (opaque(r, g, b), false),
            AnsiColor::Indexed(index) => {
                return (self.lookup(overrides, usize::from(index)), false);
            }
            AnsiColor::Named(named) => named,
        };

        let (base, dim) = match named {
            NamedColor::Black
            | NamedColor::Red
            | NamedColor::Green
            | NamedColor::Yellow
            | NamedColor::Blue
            | NamedColor::Magenta
            | NamedColor::Cyan
            | NamedColor::White
            | NamedColor::BrightBlack
            | NamedColor::BrightRed
            | NamedColor::BrightGreen
            | NamedColor::BrightYellow
            | NamedColor::BrightBlue
            | NamedColor::BrightMagenta
            | NamedColor::BrightCyan
            | NamedColor::BrightWhite
            | NamedColor::Foreground
            | NamedColor::Background
            | NamedColor::Cursor => (named, false),
            NamedColor::DimBlack => (NamedColor::Black, true),
            NamedColor::DimRed => (NamedColor::Red, true),
            NamedColor::DimGreen => (NamedColor::Green, true),
            NamedColor::DimYellow => (NamedColor::Yellow, true),
            NamedColor::DimBlue => (NamedColor::Blue, true),
            NamedColor::DimMagenta => (NamedColor::Magenta, true),
            NamedColor::DimCyan => (NamedColor::Cyan, true),
            NamedColor::DimWhite => (NamedColor::White, true),
            NamedColor::BrightForeground => (NamedColor::Foreground, false),
            NamedColor::DimForeground => (NamedColor::Foreground, true),
        };
        (self.lookup(overrides, base as usize), dim)
    }
}

/// An opaque color.
fn opaque(r: u8, g: u8, b: u8) -> Color {
    Color { r, g, b, a: 255 }
}
