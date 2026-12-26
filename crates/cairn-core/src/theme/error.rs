//! Errors produced while loading themes.

use thiserror::Error;

/// A string that is not a `#RRGGBB` or `#RRGGBBAA` color.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error("invalid color {input:?}: expected \"#RRGGBB\" or \"#RRGGBBAA\"")]
pub struct ColorParseError {
    /// The rejected text.
    pub input: String,
}

/// Why a theme could not be loaded.
#[derive(Debug, Error)]
pub enum ThemeError {
    /// The text is not valid TOML, or does not match the theme structure.
    #[error("invalid theme file: {0}")]
    Parse(#[from] toml::de::Error),
    /// The file declares a schema version this build does not understand.
    #[error("unsupported theme schema {found}, expected {expected}")]
    UnsupportedSchema {
        /// The version in the file.
        found: u32,
        /// The version this build reads.
        expected: u32,
    },
    /// A length or ratio is outside its allowed range.
    #[error("{token} must be {requirement}")]
    InvalidLength {
        /// Dotted path of the offending token, such as `spacing.m`.
        token: &'static str,
        /// The rule the value broke.
        requirement: &'static str,
    },
}
