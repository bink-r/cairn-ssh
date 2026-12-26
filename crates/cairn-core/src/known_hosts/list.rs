//! Showing and removing the lines of Cairn's file.

use std::time::Duration;

use russh::keys::ssh_key::known_hosts::{HostPatterns, Marker};

use super::line::{self, Content};
use super::{KnownHosts, KnownHostsError, read};
use crate::files::Replacement;
use crate::ssh::HostKey;

/// How long another copy of Cairn may keep the file to itself. Shorter than when
/// saving, because a front end may wait for this.
const LOCK_TIMEOUT: Duration = Duration::from_secs(1);

/// What a line of the file is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntryKind {
    /// The key is trusted for the server.
    Trusted,
    /// The key must not be used.
    Revoked,
    /// The key of a certificate authority, which Cairn does not use.
    Authority,
}

/// A line of Cairn's file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KnownEntry {
    names: Option<String>,
    key: HostKey,
    kind: EntryKind,
    line: usize,
    /// The whole line, to find it again.
    raw: Vec<u8>,
}

impl KnownEntry {
    /// The names as the file holds them, such as `[example.org]:2222`. `None` if
    /// they are stored as a hash.
    pub fn names(&self) -> Option<&str> {
        self.names.as_deref()
    }

    /// The key.
    pub fn key(&self) -> &HostKey {
        &self.key
    }

    /// What the line is for.
    pub fn kind(&self) -> EntryKind {
        self.kind
    }

    /// The line, counted from 1.
    pub fn line(&self) -> usize {
        self.line
    }
}

impl KnownHosts {
    /// The entries of Cairn's file, in the order of the file. Lines that make no
    /// sense are left out.
    ///
    /// # Errors
    ///
    /// Fails if the file exists but cannot be read.
    pub fn entries(&self) -> Result<Vec<KnownEntry>, KnownHostsError> {
        let content = self.content()?;
        Ok(line::split(&content)
            .enumerate()
            .filter_map(|(index, raw)| {
                let Content::Entry(entry) = line::parse(raw) else {
                    return None;
                };
                Some(KnownEntry {
                    names: match entry.host_patterns() {
                        HostPatterns::Patterns(names) => Some(names.join(",")),
                        HostPatterns::HashedName { .. } => None,
                    },
                    key: entry.public_key().into(),
                    kind: match entry.marker() {
                        None => EntryKind::Trusted,
                        Some(Marker::Revoked) => EntryKind::Revoked,
                        Some(Marker::CertAuthority) => EntryKind::Authority,
                    },
                    line: index + 1,
                    raw: raw.to_vec(),
                })
            })
            .collect())
    }

    /// Removes a line from Cairn's file. All other lines stay byte for byte.
    ///
    /// Waits for the disk, and up to a second for another copy of Cairn.
    ///
    /// # Errors
    ///
    /// Fails, leaving the file as it was, if it cannot be read or written, or if
    /// the line has changed or moved since it was listed.
    pub fn remove(&self, entry: &KnownEntry) -> Result<(), KnownHostsError> {
        let _lock = self.lock(LOCK_TIMEOUT)?;
        let content = self.content()?;
        let lines: Vec<&[u8]> = line::split(&content).collect();
        let index = entry.line.wrapping_sub(1);
        if lines.get(index) != Some(&entry.raw.as_slice()) {
            return Err(KnownHostsError::Outdated);
        }
        let rest: Vec<u8> = lines
            .iter()
            .enumerate()
            .filter(|(other, _)| *other != index)
            .flat_map(|(_, raw)| raw.iter().copied())
            .collect();
        Replacement::prepare(&self.own, &rest)
            .and_then(Replacement::commit)
            .map_err(|source| self.write_error(source))
    }

    pub(super) fn content(&self) -> Result<Vec<u8>, KnownHostsError> {
        read(&self.own).map_err(|source| KnownHostsError::Read {
            path: self.own.clone(),
            source,
        })
    }
}
