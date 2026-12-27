//! Errors reported by the keymap.

use std::io;
use std::path::PathBuf;

use thiserror::Error;

use super::{Action, Condition, KeyChord, PresetId};

/// Why a key chord could not be parsed or used.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ChordParseError {
    /// Two `+` in a row, a leading or trailing `+`, or an empty string.
    #[error("key chord {input:?} has an empty part; write the plus key as \"Plus\"")]
    EmptyPart {
        /// The text that was parsed.
        input: String,
    },
    /// Only modifiers were given.
    #[error("key chord {input:?} has no key")]
    MissingKey {
        /// The text that was parsed.
        input: String,
    },
    /// The same modifier appears twice.
    #[error("key chord {input:?} repeats the modifier {modifier:?}")]
    DuplicateModifier {
        /// The text that was parsed.
        input: String,
        /// The repeated modifier, as written.
        modifier: String,
    },
    /// A part before the key is not a modifier.
    #[error("key chord {input:?} has an unknown modifier {name:?}")]
    UnknownModifier {
        /// The text that was parsed.
        input: String,
        /// The unknown part.
        name: String,
    },
    /// The last part is not a known key.
    #[error("key chord {input:?} has an unknown key {name:?}")]
    UnknownKey {
        /// The text that was parsed.
        input: String,
        /// The unknown part.
        name: String,
    },
    /// A chord built in code holds a key that cannot be written down.
    #[error("{key} is not a valid key")]
    InvalidKey {
        /// A description of the rejected key.
        key: String,
    },
}

/// Why a keymap could not be read, written, or changed.
#[derive(Debug, Error)]
pub enum KeymapError {
    /// The text is not a valid keymap file.
    #[error(transparent)]
    Parse(#[from] toml::de::Error),
    /// The keymap could not be written as TOML.
    #[error(transparent)]
    Serialize(#[from] toml::ser::Error),
    /// A key chord is malformed.
    #[error(transparent)]
    Chord(#[from] ChordParseError),
    /// The chord is already taken by another action.
    #[error("{chord} is already bound to {}{}", existing.label(), condition_suffix(*when))]
    Conflict {
        /// The contested chord.
        chord: KeyChord,
        /// The action that already has the chord.
        existing: Action,
        /// The action that was being bound.
        requested: Action,
        /// The condition of the existing binding.
        when: Condition,
    },
    /// The binding would stop the user from typing.
    #[error("{chord} cannot be bound because it is needed for typing")]
    SwallowsTyping {
        /// The rejected chord.
        chord: KeyChord,
    },
    /// The file uses a format version this build does not know.
    #[error("unsupported keymap schema {found}")]
    UnsupportedSchema {
        /// The schema number in the file.
        found: i64,
    },
    /// A binding lists no chords.
    #[error("the binding for {} has no keys", action.label())]
    EmptyKeys {
        /// The action of the empty binding.
        action: Action,
    },
}

fn condition_suffix(when: Condition) -> &'static str {
    match when {
        Condition::Always => "",
        Condition::Selection => " when text is selected",
        Condition::NoSelection => " when no text is selected",
        Condition::Suggestion => " when a command is suggested",
        Condition::NoFullScreen => " outside full-screen programs",
    }
}

/// Why a custom preset could not be created, changed, or deleted.
#[derive(Debug, Error)]
pub enum PresetError {
    /// Built-in presets stay as they are.
    #[error("{id} is a built-in preset, which cannot be changed or deleted")]
    BuiltIn {
        /// The built-in preset.
        id: PresetId,
    },
    /// The name for the preset cannot be used.
    #[error("a preset name has 1 to 64 characters and no control characters")]
    Label,
    /// Another preset has this name.
    #[error("there is already a preset called {label}")]
    LabelTaken {
        /// The name as it was entered.
        label: String,
    },
    /// There is no file for the preset.
    #[error("keymap preset {} no longer exists", path.display())]
    NotFound {
        /// The preset file.
        path: PathBuf,
    },
    /// The file exists but could not be read, or is larger than 16 MiB.
    #[error("cannot read keymap preset {}", path.display())]
    Read {
        /// The preset file.
        path: PathBuf,
        /// What went wrong.
        source: io::Error,
    },
    /// The file is not a valid keymap. It is left as it is.
    #[error("invalid keymap preset {}", path.display())]
    Invalid {
        /// The preset file.
        path: PathBuf,
        /// What is wrong with it.
        source: KeymapError,
    },
    /// The requested change is not possible.
    #[error("cannot change keymap preset {}", path.display())]
    Change {
        /// The preset file.
        path: PathBuf,
        /// Why the change was refused.
        source: KeymapError,
    },
    /// The file, its lock, or its directory could not be written.
    #[error("cannot write keymap preset {}", path.display())]
    Write {
        /// The preset file or directory.
        path: PathBuf,
        /// What went wrong.
        source: io::Error,
    },
    /// Another copy of Cairn keeps the file to itself.
    #[error("keymap preset {} is in use by another copy of Cairn", path.display())]
    Busy {
        /// The preset file.
        path: PathBuf,
    },
}

/// A preset id that does not follow the naming rules.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error("invalid preset id {id:?}: use 1 to 64 lowercase ASCII letters, digits, or '-'")]
pub struct InvalidPresetId {
    /// The rejected text.
    pub id: String,
}
