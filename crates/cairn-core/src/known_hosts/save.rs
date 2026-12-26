//! Changing Cairn's file.

use std::io;
use std::time::Duration;

use super::line::Content;
use super::name::LookupName;
use super::{Check, Doubt, KnownHosts, KnownHostsError, Source, decide, line};
use crate::files::{FileLock, LockError, Replacement};
use crate::ssh::HostKey;

/// How long another copy of Cairn may keep the file to itself. Saving takes
/// milliseconds.
const LOCK_TIMEOUT: Duration = Duration::from_secs(if cfg!(test) { 1 } else { 5 });

impl KnownHosts {
    /// Saves `key` for a server in Cairn's file, in place of any other key the
    /// file holds for exactly this server. `answered` is what the user was asked
    /// about; if that is no longer how things are, nothing is saved.
    ///
    /// Waits for the disk, and up to a few seconds for another copy of Cairn.
    ///
    /// # Errors
    ///
    /// Fails, leaving the file as it was, if it cannot be read or written, if
    /// the question has changed, or if a saved key belongs to a pattern.
    pub fn save(
        &self,
        host: &str,
        port: u16,
        key: &HostKey,
        answered: &Doubt,
    ) -> Result<(), KnownHostsError> {
        let name = LookupName::new(host, port);
        if !name.is_literal() {
            return Err(KnownHostsError::Name);
        }
        // Held until the end, so that two copies of Cairn take turns.
        let _lock = self.lock(LOCK_TIMEOUT)?;

        let content = self.content()?;
        let own = Source::new(&self.own, &content, true);
        let openssh = self.read_openssh();
        match decide(&name, key, &own, &openssh) {
            // The other copy was faster.
            Check::Known => return Ok(()),
            Check::Ask(doubt) if doubt.saved == answered.saved => {}
            Check::Ask(_) | Check::Revoked { .. } => return Err(KnownHostsError::Outdated),
        }
        if let Some(saved) = answered.saved.iter().find(|saved| saved.by_pattern) {
            return Err(KnownHostsError::Pattern {
                path: saved.path.clone(),
                line: saved.line,
            });
        }

        let key_text = key
            .to_openssh()
            .map_err(|error| self.write_error(io::Error::other(error)))?;
        let changed = replaced(&content, &name, &key_text);
        // The new file has to say what the user meant before it takes effect.
        let own = Source::new(&self.own, &changed, true);
        if decide(&name, key, &own, &openssh) != Check::Known {
            return Err(self.write_error(io::ErrorKind::InvalidData.into()));
        }
        Replacement::prepare(&self.own, &changed)
            .and_then(Replacement::commit)
            .map_err(|source| self.write_error(source))
    }

    pub(super) fn lock(&self, timeout: Duration) -> Result<FileLock, KnownHostsError> {
        FileLock::acquire(&self.own, timeout).map_err(|error| match error {
            LockError::Busy => KnownHostsError::Busy {
                path: self.own.clone(),
            },
            LockError::Io(source) => self.write_error(source),
        })
    }

    pub(super) fn write_error(&self, source: io::Error) -> KnownHostsError {
        KnownHostsError::Write {
            path: self.own.clone(),
            source,
        }
    }
}

/// `content` with `key` as the only key for exactly `name`. All else stays byte
/// for byte, including lines with a marker.
fn replaced(content: &[u8], name: &LookupName, key: &str) -> Vec<u8> {
    let mut result = Vec::with_capacity(content.len());
    for raw in line::split(content) {
        match line::parse(raw) {
            Content::Entry(entry)
                if entry.marker().is_none() && line::names_exactly(entry.host_patterns(), name) =>
            {
                if let Some(rest) = line::without(raw, entry.host_patterns(), name) {
                    result.extend(rest);
                }
            }
            _ => result.extend_from_slice(raw),
        }
    }

    let line_break: &[u8] = if result.ends_with(b"\r\n") {
        b"\r\n"
    } else {
        b"\n"
    };
    if !result.is_empty() && !result.ends_with(b"\n") {
        result.extend_from_slice(line_break);
    }
    result.extend_from_slice(format!("{name} {key}").as_bytes());
    result.extend_from_slice(line_break);
    result
}
