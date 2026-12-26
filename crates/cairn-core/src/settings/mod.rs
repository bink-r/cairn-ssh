//! User settings and their storage.

mod error;
mod store;

pub use error::SettingsError;
pub use store::{SaveOutcome, SettingsStore};

use crate::keymap::PresetId;
use crate::suggest::CommandOptions;

/// Which theme to use.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ThemeChoice {
    /// The same as the operating system.
    #[default]
    System,
    /// Always the dark one.
    Dark,
    /// Always the light one.
    Light,
}

impl ThemeChoice {
    /// Every choice, in the order to show them.
    pub const ALL: [Self; 3] = [Self::System, Self::Dark, Self::Light];

    /// The name in the settings file.
    fn name(self) -> &'static str {
        match self {
            Self::System => "system",
            Self::Dark => "dark",
            Self::Light => "light",
        }
    }

    /// A name that this version does not know, such as one from a later version,
    /// is no reason to drop all settings.
    fn from_name(name: &str) -> Self {
        let mut choices = Self::ALL.into_iter();
        choices
            .find(|choice| choice.name() == name)
            .unwrap_or_default()
    }
}

/// What the user has chosen. The default holds no choices.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Settings {
    /// The selected keymap preset. `None` means the preset of the current
    /// platform, so that no platform choice is stored until the user makes one.
    pub keymap_preset: Option<PresetId>,
    /// The theme.
    pub theme: ThemeChoice,
    /// Whether anything moves that need not move.
    pub animations: bool,
    /// What is suggested and remembered at the prompt.
    pub commands: CommandOptions,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            keymap_preset: None,
            theme: ThemeChoice::default(),
            animations: true,
            commands: CommandOptions::default(),
        }
    }
}
