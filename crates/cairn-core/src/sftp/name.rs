//! Names of files, on the server and here.
//!
//! A name from the server is untrusted. It is only ever used as one name in a
//! folder and never as a path, so that a server cannot choose where a file lands.

use std::fmt;
use std::path::Path;

/// The longest text that is made of a name for the screen, in characters.
const MAX_SHOWN: usize = 512;

/// The name of a file or folder on the server: bytes in no known encoding, that
/// are neither empty nor a path.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct RemoteName(Vec<u8>);

impl RemoteName {
    /// Accepts one name. Returns `None` for what cannot be one: nothing, `.`,
    /// `..`, and anything with a slash or a null byte.
    pub fn new(bytes: impl Into<Vec<u8>>) -> Option<Self> {
        let bytes = bytes.into();
        let is_name = !matches!(bytes.as_slice(), b"" | b"." | b"..")
            && !bytes.iter().any(|byte| matches!(byte, b'/' | 0));
        is_name.then_some(Self(bytes))
    }

    /// The name as the server knows it.
    pub fn as_bytes(&self) -> &[u8] {
        &self.0
    }

    /// Whether the name starts with a dot, which hides it on most servers.
    pub fn is_hidden(&self) -> bool {
        self.0.starts_with(b".")
    }

    /// The name for a file on this computer, if it can be used as it is.
    pub fn local(&self) -> Option<LocalName> {
        LocalName::new(std::str::from_utf8(&self.0).ok()?)
    }

    /// A name for this computer that resembles this one and can be used.
    pub fn local_suggestion(&self) -> LocalName {
        LocalName::resembling(&String::from_utf8_lossy(&self.0), Rules::of_this_system())
    }
}

/// Shows the name without anything that could deceive: see [`readable`].
impl fmt::Display for RemoteName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&readable(&self.0))
    }
}

/// Text for the screen from bytes that the server sent. Control characters, those
/// that change the reading direction or cannot be seen, and bytes that are not
/// UTF-8 are written as codes. Very long text is cut off.
pub(super) fn readable(bytes: &[u8]) -> String {
    use fmt::Write as _;

    let mut text = String::new();
    let mut length = 0;
    for chunk in bytes.utf8_chunks() {
        for character in chunk.valid().chars() {
            length += 1;
            if length > MAX_SHOWN {
                text.push('\u{2026}');
                return text;
            }
            if is_deceptive(character) {
                // Writing to a string does not fail.
                let _ = write!(text, "\\u{{{:x}}}", u32::from(character));
            } else {
                text.push(character);
            }
        }
        for byte in chunk.invalid() {
            length += 1;
            let _ = write!(text, "\\x{byte:02x}");
        }
    }
    text
}

/// A path on this computer for the screen. A part of it may come from a server.
pub(super) fn readable_path(path: &Path) -> String {
    readable(path.to_string_lossy().as_bytes())
}

/// Whether the character changes the direction in which others are read, so that
/// `exe.txt` can be shown for `txt.exe`.
fn turns_text(character: char) -> bool {
    matches!(character, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
}

fn is_deceptive(character: char) -> bool {
    character.is_control()
        || matches!(
            character,
            // Soft hyphen, zero-width and direction marks, separators, embeddings
            // and isolates, invisible operators, the byte order mark, and tags.
            '\u{ad}'
                | '\u{61c}'
                | '\u{180e}'
                | '\u{200b}'..='\u{200f}'
                | '\u{2028}'..='\u{202e}'
                | '\u{2060}'..='\u{206f}'
                | '\u{feff}'
                | '\u{fff9}'..='\u{fffb}'
                | '\u{e0000}'..='\u{e007f}'
        )
}

/// What a system accepts as the name of a file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Rules {
    Windows,
    Other,
}

impl Rules {
    fn of_this_system() -> Self {
        if std::path::MAIN_SEPARATOR == '\\' {
            Rules::Windows
        } else {
            Rules::Other
        }
    }

    fn allows(self, name: &str) -> bool {
        let is_name = !matches!(name, "" | "." | "..");
        // A backslash is refused everywhere: the file could be copied on to
        // Windows, where it separates folders.
        let has_path = name.contains(['/', '\\', '\0']);
        // Other programs show the file as well, and could be fooled.
        let is_honest = !name.contains(turns_text);
        is_name && !has_path && is_honest && (self == Rules::Other || is_windows_name(name))
    }
}

/// Whether Windows takes the name as it is. It drops dots and spaces at the end,
/// a colon opens a hidden part of a file, and some names stand for devices.
fn is_windows_name(name: &str) -> bool {
    let has_reserved = name
        .chars()
        .any(|c| c < ' ' || matches!(c, '<' | '>' | ':' | '"' | '|' | '?' | '*'));
    !has_reserved && !name.ends_with(['.', ' ']) && !is_device(name)
}

fn is_device(name: &str) -> bool {
    // What follows a dot does not matter: NUL.txt is NUL as well.
    let stem = name.split('.').next().unwrap_or(name).trim_end_matches(' ');
    let stem = stem.to_ascii_uppercase();
    if matches!(
        stem.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    ) {
        return true;
    }
    let number = stem
        .strip_prefix("COM")
        .or_else(|| stem.strip_prefix("LPT"));
    number.is_some_and(|number| {
        let mut characters = number.chars();
        let first = characters.next();
        // Windows also takes the superscript digits for numbers.
        first.is_some_and(|c| c.is_ascii_digit() || matches!(c, '¹' | '²' | '³'))
            && characters.next().is_none()
    })
}

/// A name that a file on this computer can have.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct LocalName(String);

impl LocalName {
    /// Accepts one name. Returns `None` for a path, and for what this system does
    /// not take as it is.
    pub fn new(name: &str) -> Option<Self> {
        Self::with(name, Rules::of_this_system())
    }

    fn with(name: &str, rules: Rules) -> Option<Self> {
        rules.allows(name).then(|| Self(name.to_owned()))
    }

    /// Replaces what `rules` refuse.
    fn resembling(name: &str, rules: Rules) -> Self {
        if let Some(name) = Self::with(name, rules) {
            return name;
        }
        let replaced: String = name
            .chars()
            .map(|c| match c {
                '/' | '\\' | '<' | '>' | ':' | '"' | '|' | '?' | '*' => '_',
                c if is_deceptive(c) => '_',
                c => c,
            })
            .collect();
        let trimmed = replaced.trim_end_matches(['.', ' ']);
        Self::with(trimmed, rules)
            // A device, or nothing is left.
            .or_else(|| Self::with(&format!("_{trimmed}"), rules))
            .unwrap_or_else(|| Self("_".to_owned()))
    }

    /// The name as text.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for LocalName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&readable(self.0.as_bytes()))
    }
}

#[cfg(test)]
mod tests {
    use std::path::Component;

    use super::*;

    #[test]
    fn a_remote_name_is_never_a_path() {
        for bad in [
            "",
            ".",
            "..",
            "/",
            "a/b",
            "/etc/passwd",
            "../../.bashrc",
            "a\0b",
            "a/",
        ] {
            assert_eq!(RemoteName::new(bad), None, "{bad:?}");
        }
        for good in ["a", "...", "..a", " ", "a\\b", "CON", "a:b", "\n"] {
            assert!(RemoteName::new(good).is_some(), "{good:?}");
        }
        assert!(RemoteName::new(b"\xff".to_vec()).is_some());
    }

    /// Names, whether Windows takes them, and whether other systems do.
    const LOCAL: &[(&str, bool, bool)] = &[
        ("file.txt", true, true),
        (".bashrc", true, true),
        ("...a", true, true),
        ("naïve 日本.txt", true, true),
        ("", false, false),
        (".", false, false),
        ("..", false, false),
        ("a/b", false, false),
        ("a\\b", false, false),
        ("..\\..\\x", false, false),
        ("C:\\x", false, false),
        ("a\0", false, false),
        ("\u{202e}txt.exe", false, false),
        ("a\u{2066}b", false, false),
        ("👨\u{200d}👩\u{200d}👧.png", true, true),
        ("C:", false, true),
        ("file:stream", false, true),
        ("a.", false, true),
        ("a ", false, true),
        ("...", false, true),
        ("a?", false, true),
        ("a\tb", false, true),
        ("CON", false, true),
        ("con.txt", false, true),
        ("Nul .tar.gz", false, true),
        ("COM1", false, true),
        ("lpt9.log", false, true),
        ("COM¹", false, true),
        ("CONOUT$", false, true),
        ("COM", true, true),
        ("COM10", true, true),
        ("CONSOLE", true, true),
        ("com1x", true, true),
    ];

    #[test]
    fn local_names_follow_the_rules_of_the_system() {
        for &(name, windows, other) in LOCAL {
            assert_eq!(Rules::Windows.allows(name), windows, "{name:?} on Windows");
            assert_eq!(Rules::Other.allows(name), other, "{name:?} elsewhere");
        }
    }

    #[test]
    fn suggestions_can_always_be_used() {
        let harmful = ["../../.bashrc", "\u{202e}txt.exe", "////", "\\\\server\\x"];
        let names = LOCAL.iter().map(|(name, ..)| *name).chain(harmful);
        for name in names {
            for rules in [Rules::Windows, Rules::Other] {
                let suggestion = LocalName::resembling(name, rules);
                assert!(rules.allows(suggestion.as_str()), "{name:?} {suggestion:?}");
                if rules != Rules::of_this_system() {
                    continue;
                }
                let parts: Vec<_> = Path::new(suggestion.as_str()).components().collect();
                assert!(matches!(parts[..], [Component::Normal(_)]), "{parts:?}");
            }
        }
        let windows = |name| LocalName::resembling(name, Rules::Windows).0;
        assert_eq!(windows("12:30.log"), "12_30.log");
        assert_eq!(windows("CON.txt"), "_CON.txt");
        assert_eq!(windows("a. . "), "a");
        assert_eq!(windows("..."), "_");
        assert_eq!(windows("fine"), "fine");
    }

    #[test]
    fn random_bytes_never_become_a_path() {
        // xorshift, so that every run tries the same.
        let mut state = 0x9e37_79b9_7f4a_7c15_u64;
        let mut byte = || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            // Half of them are the characters that matter.
            let special = b"/\\.:. \0\xe2\x80\xae";
            let value = (state >> 32) as usize;
            if value % 2 == 0 {
                special[value / 2 % special.len()]
            } else {
                (value / 2) as u8
            }
        };
        for length in (0..20).cycle().take(20_000) {
            let bytes: Vec<u8> = (0..length).map(|_| byte()).collect();
            let Some(name) = RemoteName::new(bytes) else {
                continue;
            };
            for local in name.local().into_iter().chain([name.local_suggestion()]) {
                let folder = Path::new("folder");
                let path = folder.join(local.as_str());
                assert_eq!(path.parent(), Some(folder), "{name:?}");
                assert!(path.file_name().is_some(), "{name:?}");
            }
        }
    }

    #[test]
    fn deceptive_characters_are_shown_as_codes() {
        for (bytes, shown) in [
            (&b"plain.txt"[..], "plain.txt"),
            ("日本 é".as_bytes(), "日本 é"),
            ("a\u{202e}txt.exe".as_bytes(), "a\\u{202e}txt.exe"),
            (b"a\x1b[31m\n", "a\\u{1b}[31m\\u{a}"),
            ("a\u{200b}b\u{feff}".as_bytes(), "a\\u{200b}b\\u{feff}"),
            (b"a\xffb\xc3", "a\\xffb\\xc3"),
        ] {
            assert_eq!(readable(bytes), shown);
        }
        let long = readable("x".repeat(100_000).as_bytes());
        assert_eq!(long.chars().count(), MAX_SHOWN + 1);
    }
}
