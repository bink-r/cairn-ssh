//! Key chords: a set of modifiers plus one logical key.

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Deserializer, Serialize, Serializer, de};

use super::ChordParseError;

/// The modifier keys held together with a key.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct Modifiers {
    /// The Control key.
    pub ctrl: bool,
    /// The Alt key (Option on macOS).
    pub alt: bool,
    /// The Shift key.
    pub shift: bool,
    /// The Command key on macOS.
    pub cmd: bool,
}

/// A logical key, independent of its physical position on the keyboard.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Key {
    /// A printable, non-space character. Build it with [`Key::char`], which
    /// stores ASCII letters in uppercase.
    Char(char),
    /// Enter or Return.
    Enter,
    /// Tab.
    Tab,
    /// The space bar.
    Space,
    /// Backspace.
    Backspace,
    /// Escape.
    Escape,
    /// Insert.
    Insert,
    /// Forward delete.
    Delete,
    /// Home.
    Home,
    /// End.
    End,
    /// Page up.
    PageUp,
    /// Page down.
    PageDown,
    /// Up arrow.
    ArrowUp,
    /// Down arrow.
    ArrowDown,
    /// Left arrow.
    ArrowLeft,
    /// Right arrow.
    ArrowRight,
    /// A function key, 1 to 24. Build it with [`Key::function`].
    Function(u8),
}

const NAMED_KEYS: [(&str, Key); 15] = [
    ("Enter", Key::Enter),
    ("Tab", Key::Tab),
    ("Space", Key::Space),
    ("Backspace", Key::Backspace),
    ("Escape", Key::Escape),
    ("Insert", Key::Insert),
    ("Delete", Key::Delete),
    ("Home", Key::Home),
    ("End", Key::End),
    ("PageUp", Key::PageUp),
    ("PageDown", Key::PageDown),
    ("ArrowUp", Key::ArrowUp),
    ("ArrowDown", Key::ArrowDown),
    ("ArrowLeft", Key::ArrowLeft),
    ("ArrowRight", Key::ArrowRight),
];

/// How the `+` key is written, since `+` separates the parts of a chord.
const PLUS_NAME: &str = "Plus";

impl Key {
    /// A character key, or `None` for whitespace and control characters.
    /// ASCII letters are normalized to uppercase.
    pub fn char(c: char) -> Option<Key> {
        (!c.is_whitespace() && !c.is_control()).then(|| Key::Char(c.to_ascii_uppercase()))
    }

    /// A function key, or `None` if `number` is not within 1 to 24.
    pub fn function(number: u8) -> Option<Key> {
        (1..=24).contains(&number).then_some(Key::Function(number))
    }

    fn parse(name: &str) -> Option<Key> {
        if name.eq_ignore_ascii_case(PLUS_NAME) {
            return Some(Key::Char('+'));
        }
        if let Some(&(_, key)) = NAMED_KEYS
            .iter()
            .find(|(candidate, _)| name.eq_ignore_ascii_case(candidate))
        {
            return Some(key);
        }
        let mut chars = name.chars();
        let first = chars.next()?;
        let rest = chars.as_str();
        if rest.is_empty() {
            return Key::char(first);
        }
        if first.eq_ignore_ascii_case(&'f') && !rest.starts_with('0') {
            return rest.parse().ok().and_then(Key::function);
        }
        None
    }
}

impl fmt::Display for Key {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match *self {
            Key::Char('+') => f.write_str(PLUS_NAME),
            Key::Char(c) => write!(f, "{c}"),
            Key::Function(number) => write!(f, "F{number}"),
            named => NAMED_KEYS
                .iter()
                .find(|(_, key)| *key == named)
                .map_or(Ok(()), |(name, _)| f.write_str(name)),
        }
    }
}

/// A key pressed together with modifiers, written as `"Ctrl+Shift+C"`.
///
/// Shift is significant and is never inferred from the character.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct KeyChord {
    /// The modifiers held.
    pub modifiers: Modifiers,
    /// The key pressed.
    pub key: Key,
}

impl KeyChord {
    /// Whether binding this chord would stop the user from typing: no Ctrl,
    /// Alt, or Cmd is held and the key is needed for text entry or editing.
    pub fn would_swallow_typing(&self) -> bool {
        let Modifiers { ctrl, alt, cmd, .. } = self.modifiers;
        !(ctrl || alt || cmd)
            && matches!(
                self.key,
                Key::Char(_)
                    | Key::Space
                    | Key::Enter
                    | Key::Tab
                    | Key::Backspace
                    | Key::Escape
                    | Key::ArrowUp
                    | Key::ArrowDown
                    | Key::ArrowLeft
                    | Key::ArrowRight
            )
    }

    /// Whether this key does nothing useful at the end of a line, so that it can mean
    /// something else while a command is suggested there.
    pub(super) fn may_take_a_suggestion(&self) -> bool {
        matches!(self.key, Key::ArrowRight | Key::ArrowDown | Key::Tab)
    }

    /// The chord with its key in the form [`Key::char`] and [`Key::function`]
    /// produce. Keys are public variants, so code can build other forms.
    pub(super) fn normalized(self) -> Result<Self, ChordParseError> {
        let key = match self.key {
            Key::Char(c) => Key::char(c),
            Key::Function(number) => Key::function(number),
            key => Some(key),
        };
        match key {
            Some(key) => Ok(Self { key, ..self }),
            None => Err(ChordParseError::InvalidKey {
                key: format!("{:?}", self.key),
            }),
        }
    }
}

impl FromStr for KeyChord {
    type Err = ChordParseError;

    fn from_str(input: &str) -> Result<Self, Self::Err> {
        let owned = || input.to_owned();
        if input.split('+').any(str::is_empty) {
            return Err(ChordParseError::EmptyPart { input: owned() });
        }

        let (prefix, name) = match input.rsplit_once('+') {
            Some((prefix, name)) => (Some(prefix), name),
            None => (None, input),
        };

        let mut modifiers = Modifiers::default();
        for part in prefix.into_iter().flat_map(|prefix| prefix.split('+')) {
            let Some(held) = modifier_flag(&mut modifiers, part) else {
                return Err(ChordParseError::UnknownModifier {
                    input: owned(),
                    name: part.to_owned(),
                });
            };
            if std::mem::replace(held, true) {
                return Err(ChordParseError::DuplicateModifier {
                    input: owned(),
                    modifier: part.to_owned(),
                });
            }
        }

        match Key::parse(name) {
            Some(key) => Ok(Self { modifiers, key }),
            None if modifier_flag(&mut modifiers, name).is_some() => {
                Err(ChordParseError::MissingKey { input: owned() })
            }
            None => Err(ChordParseError::UnknownKey {
                input: owned(),
                name: name.to_owned(),
            }),
        }
    }
}

fn modifier_flag<'a>(modifiers: &'a mut Modifiers, name: &str) -> Option<&'a mut bool> {
    match name.to_ascii_lowercase().as_str() {
        "ctrl" => Some(&mut modifiers.ctrl),
        "alt" => Some(&mut modifiers.alt),
        "shift" => Some(&mut modifiers.shift),
        "cmd" => Some(&mut modifiers.cmd),
        _ => None,
    }
}

impl fmt::Display for KeyChord {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Modifiers {
            ctrl,
            alt,
            shift,
            cmd,
        } = self.modifiers;
        for (held, name) in [(ctrl, "Ctrl"), (alt, "Alt"), (shift, "Shift"), (cmd, "Cmd")] {
            if held {
                write!(f, "{name}+")?;
            }
        }
        self.key.fmt(f)
    }
}

impl Serialize for KeyChord {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for KeyChord {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        String::deserialize(deserializer)?
            .parse()
            .map_err(de::Error::custom)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chord(text: &str) -> KeyChord {
        text.parse().unwrap()
    }

    #[test]
    fn displays_in_canonical_order() {
        assert_eq!(
            chord("cmd+SHIFT+alt+ctrl+c").to_string(),
            "Ctrl+Alt+Shift+Cmd+C"
        );
        assert_eq!(chord("ctrl+pageup").to_string(), "Ctrl+PageUp");
        assert_eq!(chord("Ctrl+plus").to_string(), "Ctrl+Plus");
        assert_eq!(chord("f12").to_string(), "F12");
        assert_eq!(chord("f").to_string(), "F");
    }

    #[test]
    fn every_key_round_trips() {
        let mut keys: Vec<Key> = NAMED_KEYS.iter().map(|&(_, key)| key).collect();
        keys.extend((1..=24).filter_map(Key::function));
        keys.extend(('!'..='~').filter_map(Key::char));
        keys.push(Key::Char('é'));
        for key in keys {
            for bits in 0..16u8 {
                let original = KeyChord {
                    modifiers: Modifiers {
                        ctrl: bits & 1 != 0,
                        alt: bits & 2 != 0,
                        shift: bits & 4 != 0,
                        cmd: bits & 8 != 0,
                    },
                    key,
                };
                assert_eq!(chord(&original.to_string()), original);
            }
        }
    }

    #[test]
    fn shift_is_never_inferred() {
        assert!(!chord("Ctrl+c").modifiers.shift);
        assert!(!chord("Ctrl+Plus").modifiers.shift);
        assert_ne!(chord("Ctrl+C"), chord("Ctrl+Shift+C"));
    }

    #[test]
    fn constructors_enforce_the_rules() {
        assert_eq!(Key::char('a'), Some(Key::Char('A')));
        assert_eq!(Key::char(' '), None);
        assert_eq!(Key::char('\n'), None);
        assert_eq!(Key::function(0), None);
        assert_eq!(Key::function(25), None);
        assert_eq!(Key::function(24), Some(Key::Function(24)));
    }

    #[test]
    fn rejects_malformed_chords() {
        use ChordParseError as E;
        let error = |text: &str| text.parse::<KeyChord>().unwrap_err();

        for text in ["", "+", "Ctrl+", "+C", "Ctrl++", "Ctrl++C"] {
            assert!(matches!(error(text), E::EmptyPart { .. }), "{text:?}");
        }
        for text in ["Ctrl", "Ctrl+Shift"] {
            assert!(matches!(error(text), E::MissingKey { .. }), "{text:?}");
        }
        assert!(matches!(error("Ctrl+ctrl+C"), E::DuplicateModifier { .. }));
        for text in ["Meta+C", "C+Ctrl"] {
            assert!(matches!(error(text), E::UnknownModifier { .. }), "{text:?}");
        }
        for text in ["Ctrl+Foo", "F0", "F01", "F25", "Ctrl+ ", "Ctrl+ C"] {
            assert!(matches!(error(text), E::UnknownKey { .. }), "{text:?}");
        }
    }

    #[test]
    fn detects_chords_that_swallow_typing() {
        for text in [
            "A",
            "Shift+A",
            "Space",
            "Enter",
            "Shift+Tab",
            "Backspace",
            "Escape",
            "ArrowLeft",
            "Shift+ArrowUp",
        ] {
            assert!(chord(text).would_swallow_typing(), "{text}");
        }
        for text in [
            "Ctrl+A",
            "Alt+Enter",
            "Cmd+A",
            "F1",
            "Shift+Insert",
            "Delete",
            "Home",
            "Shift+End",
            "PageUp",
            "Shift+PageDown",
        ] {
            assert!(!chord(text).would_swallow_typing(), "{text}");
        }
    }

    #[test]
    fn serde_uses_the_string_form() {
        #[derive(Debug, Serialize, Deserialize)]
        struct Wrapper {
            key: KeyChord,
        }

        let wrapper: Wrapper = toml::from_str(r#"key = "shift+ctrl+v""#).unwrap();
        assert_eq!(
            toml::to_string(&wrapper).unwrap().trim(),
            r#"key = "Ctrl+Shift+V""#
        );
        assert!(toml::from_str::<Wrapper>(r#"key = "Ctrl++""#).is_err());
    }
}
