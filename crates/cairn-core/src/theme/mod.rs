//! Design tokens loaded from theme files.
//!
//! A theme is a TOML file holding every color, type size, spacing step, radius,
//! fixed size, and animation duration the UI uses. Parsing is strict: a missing
//! or unknown token is an error. The built-in theme is embedded in the binary.

mod color;
mod error;
mod tokens;

pub use color::Color;
pub use error::{ColorParseError, ThemeError};
pub use tokens::{
    AccentColors, AnsiColors, BorderColors, Colors, Depth, Motion, Radius, Size, Spacing,
    Spotlight, StatusColors, SurfaceColors, TerminalColors, TextColors, Theme, ThemeMode,
    Typography,
};

#[cfg(test)]
mod tests;
