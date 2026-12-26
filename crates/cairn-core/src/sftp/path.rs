//! Paths on the server.

use std::fmt;

use super::name::{RemoteName, readable};

/// An absolute path on the server, as bytes in no known encoding.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct RemotePath(Vec<u8>);

impl RemotePath {
    /// Accepts an absolute path, such as the server sends.
    pub fn new(bytes: impl Into<Vec<u8>>) -> Option<Self> {
        let mut bytes = bytes.into();
        if !bytes.starts_with(b"/") || bytes.contains(&0) {
            return None;
        }
        while bytes.len() > 1 && bytes.ends_with(b"/") {
            bytes.pop();
        }
        Some(Self(bytes))
    }

    /// What the user typed while this folder was shown: an absolute path, one
    /// from here, or one that starts at `home` with `~`. The server still has to
    /// resolve it.
    pub fn typed(&self, text: &str, home: &RemotePath) -> Option<Self> {
        let text = text.trim();
        if text.is_empty() {
            return None;
        }
        let (base, rest) = match text.strip_prefix('~') {
            Some(rest) if rest.is_empty() || rest.starts_with('/') => (home, rest),
            _ if text.starts_with('/') => return Self::new(text),
            _ => (self, text),
        };
        let mut bytes = base.0.clone();
        bytes.push(b'/');
        bytes.extend_from_slice(rest.trim_start_matches('/').as_bytes());
        Self::new(bytes)
    }

    /// The path of `name` in this folder.
    pub fn join(&self, name: &RemoteName) -> Self {
        let mut bytes = self.0.clone();
        if !bytes.ends_with(b"/") {
            bytes.push(b'/');
        }
        bytes.extend_from_slice(name.as_bytes());
        Self(bytes)
    }

    /// The folder that holds this. The root has none.
    pub fn parent(&self) -> Option<Self> {
        if self.0 == b"/" {
            return None;
        }
        let slash = self.0.iter().rposition(|byte| *byte == b'/')?;
        Some(Self(self.0[..slash.max(1)].to_vec()))
    }

    /// The last part. The root has none.
    pub fn name(&self) -> Option<RemoteName> {
        let slash = self.0.iter().rposition(|byte| *byte == b'/')?;
        RemoteName::new(self.0.get(slash + 1..)?)
    }

    /// The path as the server knows it.
    pub fn as_bytes(&self) -> &[u8] {
        &self.0
    }

    /// The path as text that [`RemotePath`] can be typed as, if there is one.
    pub fn as_text(&self) -> Option<&str> {
        std::str::from_utf8(&self.0).ok()
    }
}

/// Shows the path without anything that could deceive.
impl fmt::Display for RemotePath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&readable(&self.0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn path(text: &str) -> RemotePath {
        RemotePath::new(text).unwrap()
    }

    #[test]
    fn only_absolute_paths_count() {
        for bad in ["", "a", "./a", "~", "C:\\a", "/a\0b"] {
            assert_eq!(RemotePath::new(bad), None, "{bad:?}");
        }
        assert_eq!(path("/a/b//").as_bytes(), b"/a/b");
        assert_eq!(path("///").as_bytes(), b"/");
    }

    #[test]
    fn walks_down_and_up() {
        let name = RemoteName::new(b"\xff b".to_vec()).unwrap();
        let below = path("/home/me").join(&name);
        assert_eq!(below.as_bytes(), b"/home/me/\xff b");
        assert_eq!(below.name(), Some(name.clone()));
        assert_eq!(below.parent(), Some(path("/home/me")));
        assert_eq!(below.as_text(), None);
        assert_eq!(below.to_string(), "/home/me/\\xff b");

        let top = path("/").join(&name);
        assert_eq!(top.as_bytes(), b"/\xff b");
        assert_eq!(top.parent(), Some(path("/")));
        assert_eq!(path("/").parent(), None);
        assert_eq!(path("/").name(), None);
    }

    #[test]
    fn typed_paths_start_at_the_root_here_or_at_home() {
        let (here, home) = (path("/srv/www"), path("/home/me"));
        for (typed, expected) in [
            ("/etc", Some("/etc")),
            (" /etc/ ", Some("/etc")),
            ("logs", Some("/srv/www/logs")),
            ("../x", Some("/srv/www/../x")),
            ("~", Some("/home/me")),
            ("~/a", Some("/home/me/a")),
            // Another user's home is for the shell to know.
            ("~root", Some("/srv/www/~root")),
            ("", None),
            ("  ", None),
        ] {
            let found = here.typed(typed, &home);
            assert_eq!(found, expected.map(path), "{typed:?}");
        }
        assert_eq!(path("/").typed("a", &home), Some(path("//a")));
    }
}
