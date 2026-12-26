//! The actions a key binding can trigger.

use serde::{Deserialize, Serialize};

/// Something the user can trigger with a key binding.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Action {
    /// Copy the terminal selection to the clipboard.
    Copy,
    /// Paste the clipboard into the session.
    Paste,
    /// Make the terminal font larger.
    ZoomIn,
    /// Make the terminal font smaller.
    ZoomOut,
    /// Restore the default terminal font size.
    ZoomReset,
    /// Open a new tab.
    NewTab,
    /// Close the current tab.
    CloseTab,
    /// Switch to the next tab.
    NextTab,
    /// Switch to the previous tab.
    PreviousTab,
    /// Open a terminal on this computer.
    LocalTerminal,
    /// Show or hide the files on the server.
    ShowFiles,
    /// Type the command that is suggested.
    TakeSuggestion,
    /// Type the next word of the command that is suggested.
    TakeSuggestedWord,
    /// Open the command palette.
    CommandPalette,
    /// Open the settings screen.
    OpenSettings,
}

impl Action {
    /// Every action, in the order it should be listed.
    pub const ALL: &[Action] = &[
        Action::Copy,
        Action::Paste,
        Action::ZoomIn,
        Action::ZoomOut,
        Action::ZoomReset,
        Action::NewTab,
        Action::CloseTab,
        Action::NextTab,
        Action::PreviousTab,
        Action::LocalTerminal,
        Action::ShowFiles,
        Action::TakeSuggestion,
        Action::TakeSuggestedWord,
        Action::CommandPalette,
        Action::OpenSettings,
    ];

    /// The human-readable name of the action.
    pub fn label(self) -> &'static str {
        match self {
            Action::Copy => "Copy",
            Action::Paste => "Paste",
            Action::ZoomIn => "Zoom in",
            Action::ZoomOut => "Zoom out",
            Action::ZoomReset => "Reset zoom",
            Action::NewTab => "New tab",
            Action::CloseTab => "Close tab",
            Action::NextTab => "Next tab",
            Action::PreviousTab => "Previous tab",
            Action::LocalTerminal => "Local terminal",
            Action::ShowFiles => "Show files",
            Action::TakeSuggestion => "Take suggestion",
            Action::TakeSuggestedWord => "Take one word of it",
            Action::CommandPalette => "Command palette",
            Action::OpenSettings => "Open settings",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Debug, Serialize, Deserialize)]
    struct Wrapper {
        action: Action,
    }

    #[test]
    fn serializes_as_kebab_case() {
        let text = toml::to_string(&Wrapper {
            action: Action::ZoomIn,
        })
        .unwrap();
        assert_eq!(text.trim(), r#"action = "zoom-in""#);
    }

    #[test]
    fn all_actions_round_trip() {
        for &action in Action::ALL {
            let text = toml::to_string(&Wrapper { action }).unwrap();
            assert_eq!(toml::from_str::<Wrapper>(&text).unwrap().action, action);
        }
    }

    #[test]
    fn unknown_name_is_an_error() {
        assert!(toml::from_str::<Wrapper>(r#"action = "sigint""#).is_err());
    }
}
