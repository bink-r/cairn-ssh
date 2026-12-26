//! Keybindings as data: chords, actions, conflicts, and presets.

mod action;
mod catalog;
mod chord;
mod error;
mod map;
mod preset_id;
mod store;

pub use action::Action;
pub use catalog::{BuiltinPreset, CatalogError, CatalogIssue, KeymapCatalog, Platform};
pub use chord::{Key, KeyChord, Modifiers};
pub use error::{ChordParseError, InvalidPresetId, KeymapError, PresetError};
pub use map::{Binding, Condition, KeyContext, Keymap, Resolution};
pub use preset_id::PresetId;
pub use store::PresetStore;
