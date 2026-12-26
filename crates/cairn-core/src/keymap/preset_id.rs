//! Identifiers of keymap presets.

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};

use super::InvalidPresetId;

pub(super) const MAX_LENGTH: usize = 64;

/// The identifier of a keymap preset.
///
/// It holds 1 to 64 lowercase ASCII letters, digits, or `-`, which also makes
/// it safe to use as a file name.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct PresetId(pub(super) String);

impl TryFrom<String> for PresetId {
    type Error = InvalidPresetId;

    fn try_from(id: String) -> Result<Self, Self::Error> {
        let allowed = |byte: u8| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-';
        if (1..=MAX_LENGTH).contains(&id.len()) && id.bytes().all(allowed) {
            Ok(Self(id))
        } else {
            Err(InvalidPresetId { id })
        }
    }
}

impl TryFrom<&str> for PresetId {
    type Error = InvalidPresetId;

    fn try_from(id: &str) -> Result<Self, Self::Error> {
        Self::try_from(id.to_owned())
    }
}

impl FromStr for PresetId {
    type Err = InvalidPresetId;

    fn from_str(id: &str) -> Result<Self, Self::Err> {
        Self::try_from(id)
    }
}

impl From<PresetId> for String {
    fn from(id: PresetId) -> Self {
        id.0
    }
}

impl fmt::Display for PresetId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_valid_ids() {
        for id in ["a", "windows", "my-preset-2", &"a".repeat(64)] {
            assert_eq!(id.parse::<PresetId>().unwrap().to_string(), id);
        }
    }

    #[test]
    fn rejects_invalid_ids() {
        let long = "a".repeat(65);
        for id in ["", "Windows", "a b", "a_b", "..", "a/b", r"a\b", "é", &long] {
            assert!(id.parse::<PresetId>().is_err(), "{id:?}");
        }
    }

    #[test]
    fn serde_uses_a_validated_string() {
        #[derive(Debug, Serialize, Deserialize)]
        struct Wrapper {
            id: PresetId,
        }

        let wrapper: Wrapper = toml::from_str(r#"id = "vim-friendly""#).unwrap();
        assert_eq!(
            toml::to_string(&wrapper).unwrap().trim(),
            r#"id = "vim-friendly""#
        );
        assert!(toml::from_str::<Wrapper>(r#"id = "../x""#).is_err());
    }
}
