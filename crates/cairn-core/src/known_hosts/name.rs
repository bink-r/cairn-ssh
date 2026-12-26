//! The name a server is looked up by.

use std::fmt;

/// The port that is left out of the name.
const DEFAULT_PORT: u16 = 22;

/// How the files name a server: the host in lowercase, and `[host]:port` if the
/// port is not 22.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct LookupName(String);

impl LookupName {
    pub(super) fn new(host: &str, port: u16) -> Self {
        let host = host.to_ascii_lowercase();
        Self(if port == DEFAULT_PORT {
            host
        } else {
            format!("[{host}]:{port}")
        })
    }

    pub(super) fn as_str(&self) -> &str {
        &self.0
    }

    /// Whether the name means only itself when it is written to a file. A name
    /// such as `*` would otherwise be trusted for every server.
    pub(super) fn is_literal(&self) -> bool {
        !self.0.is_empty()
            && !self.0.starts_with(['#', '@', '|'])
            && !self
                .0
                .contains(|c: char| matches!(c, ',' | '*' | '?' | '!') || c.is_whitespace())
            && !self.0.contains(char::is_control)
    }
}

impl fmt::Display for LookupName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}
