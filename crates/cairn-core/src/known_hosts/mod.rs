//! Which servers the user trusts, in the format of OpenSSH's `known_hosts`.
//!
//! Cairn has a file of its own, which it reads and writes. It also reads the one
//! of OpenSSH, so that servers the user already trusts are known, but never
//! changes it. Nothing here accepts a key by itself: a key is known, revoked, or
//! a question for the user.

mod error;
mod line;
mod list;
mod name;
mod save;

use std::fs::File;
use std::io::{self, Read as _};
use std::path::{Path, PathBuf};

use russh::keys::Algorithm;
use russh::keys::ssh_key::known_hosts::Marker;

pub use error::KnownHostsError;
pub use list::{EntryKind, KnownEntry};

use crate::ssh::HostKey;
use line::Content;
use name::LookupName;

/// More than any real file holds. A larger one is an error and not cut off,
/// because the missing part could hold the line that matters.
const MAX_FILE_BYTES: u64 = 16 * 1024 * 1024;

/// The files that say which host keys are trusted.
#[derive(Debug, Clone)]
pub struct KnownHosts {
    own: PathBuf,
    openssh: Option<PathBuf>,
}

/// What the files say about the key of a server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Check {
    /// The key is saved for this server.
    Known,
    /// The key is marked as revoked and must not be used.
    Revoked {
        /// The file that says so.
        path: PathBuf,
        /// The line, counted from 1.
        line: usize,
    },
    /// The user has to decide.
    Ask(Doubt),
}

/// Why the files do not settle whether a key can be trusted.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Doubt {
    saved: Vec<SavedKey>,
    gaps: Vec<Gap>,
}

impl Doubt {
    /// The keys saved for this server, none of which is the presented one. If
    /// there are any, the key has changed; otherwise the server is new.
    pub fn saved(&self) -> &[SavedKey] {
        &self.saved
    }

    /// Whether another key is saved for this server.
    pub fn is_change(&self) -> bool {
        !self.saved.is_empty()
    }

    /// Whether [`KnownHosts::save`] can replace the saved keys. It cannot if one
    /// of them is saved for a pattern of names, which the user has to edit.
    pub fn is_replaceable(&self) -> bool {
        !self.saved.iter().any(|saved| saved.by_pattern)
    }

    /// What could not be read, and may have held an answer.
    pub fn gaps(&self) -> &[Gap] {
        &self.gaps
    }
}

/// A key that is saved for a server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SavedKey {
    key: HostKey,
    path: PathBuf,
    line: usize,
    by_pattern: bool,
}

impl SavedKey {
    /// The saved key.
    pub fn key(&self) -> &HostKey {
        &self.key
    }

    /// The file that holds it.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The line that holds it, counted from 1.
    pub fn line(&self) -> usize {
        self.line
    }

    /// Whether Cairn's file holds it for a pattern such as `*.example.org`.
    pub fn is_by_pattern(&self) -> bool {
        self.by_pattern
    }
}

/// Something that could not be read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Gap {
    /// Some lines of a file make no sense.
    Lines {
        /// The file.
        path: PathBuf,
        /// How many lines.
        count: usize,
    },
    /// A whole file.
    File {
        /// The file.
        path: PathBuf,
        /// What went wrong.
        reason: String,
    },
}

impl KnownHosts {
    /// Uses `own` as Cairn's file and `openssh`, if given, as the one to read
    /// along. Nothing is read or created yet, and neither has to exist.
    pub fn new(own: impl Into<PathBuf>, openssh: Option<PathBuf>) -> Self {
        Self {
            own: own.into(),
            openssh,
        }
    }

    /// Cairn's file.
    pub fn path(&self) -> &Path {
        &self.own
    }

    /// Looks up the key a server presents.
    ///
    /// # Errors
    ///
    /// Fails if Cairn's file exists but cannot be read. Treating it as empty
    /// would turn a changed key into a new server.
    pub fn check(&self, host: &str, port: u16, key: &HostKey) -> Result<Check, KnownHostsError> {
        let name = LookupName::new(host, port);
        Ok(decide(&name, key, &self.read_own()?, &self.read_openssh()))
    }

    /// The types of the keys saved for a server. A server with several keys has
    /// to be asked for one of these, or it would seem to have changed.
    pub(crate) fn key_types(
        &self,
        host: &str,
        port: u16,
    ) -> Result<Vec<Algorithm>, KnownHostsError> {
        let name = LookupName::new(host, port);
        Ok(
            deciding_keys(&name, &self.read_own()?, &self.read_openssh())
                .iter()
                .map(|saved| saved.key.key_type())
                .collect(),
        )
    }

    fn read_own(&self) -> Result<Source, KnownHostsError> {
        match read(&self.own) {
            Ok(content) => Ok(Source::new(&self.own, &content, true)),
            Err(source) => Err(KnownHostsError::Read {
                path: self.own.clone(),
                source,
            }),
        }
    }

    fn read_openssh(&self) -> Source {
        let Some(path) = &self.openssh else {
            return Source::default();
        };
        match read(path) {
            Ok(content) => Source::new(path, &content, false),
            // Not Cairn's file, so it does not stop the connection, but the
            // user gets to know.
            Err(error) => Source {
                entries: Vec::new(),
                gap: Some(Gap::File {
                    path: path.clone(),
                    reason: error.to_string(),
                }),
            },
        }
    }
}

/// The content of a file. A missing file is empty.
fn read(path: &Path) -> io::Result<Vec<u8>> {
    let file = match File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error),
    };
    let mut content = Vec::new();
    file.take(MAX_FILE_BYTES + 1).read_to_end(&mut content)?;
    if content.len() as u64 > MAX_FILE_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::FileTooLarge,
            "the file is larger than 16 MiB",
        ));
    }
    Ok(content)
}

/// One file, as far as it could be read.
#[derive(Default)]
struct Source {
    entries: Vec<SourceEntry>,
    gap: Option<Gap>,
}

struct SourceEntry {
    path: PathBuf,
    line: usize,
    /// Only Cairn's own lines can be replaced.
    own: bool,
    entry: Box<line::Entry>,
}

impl Source {
    fn new(path: &Path, content: &[u8], own: bool) -> Self {
        let mut entries = Vec::new();
        let mut broken = 0;
        for (index, raw) in line::split(content).enumerate() {
            match line::parse(raw) {
                Content::Nothing => {}
                Content::Broken => broken += 1,
                Content::Entry(entry) => entries.push(SourceEntry {
                    path: path.to_owned(),
                    line: index + 1,
                    own,
                    entry,
                }),
            }
        }
        Self {
            entries,
            gap: (broken > 0).then(|| Gap::Lines {
                path: path.to_owned(),
                count: broken,
            }),
        }
    }

    fn matching<'a>(&'a self, name: &'a LookupName) -> impl Iterator<Item = &'a SourceEntry> {
        self.entries
            .iter()
            .filter(|found| line::matches(found.entry.host_patterns(), name))
    }

    /// The keys saved for `name`, apart from revoked ones and those of
    /// certificate authorities, which do not identify a server.
    fn keys(&self, name: &LookupName) -> Vec<SavedKey> {
        self.matching(name)
            .filter(|found| found.entry.marker().is_none())
            .map(|found| SavedKey {
                key: found.entry.public_key().into(),
                path: found.path.clone(),
                line: found.line,
                by_pattern: found.own && !line::names_exactly(found.entry.host_patterns(), name),
            })
            .collect()
    }
}

/// The keys that decide about a server: those in Cairn's file if it has any,
/// and otherwise those of OpenSSH.
fn deciding_keys(name: &LookupName, own: &Source, openssh: &Source) -> Vec<SavedKey> {
    let keys = own.keys(name);
    if keys.is_empty() {
        openssh.keys(name)
    } else {
        keys
    }
}

fn decide(name: &LookupName, key: &HostKey, own: &Source, openssh: &Source) -> Check {
    // First, and in both files: nothing else can make up for this.
    let revoked = [own, openssh]
        .into_iter()
        .flat_map(|source| source.matching(name))
        .find(|found| {
            found.entry.marker() == Some(&Marker::Revoked)
                && key.is_same(&HostKey::from(found.entry.public_key()))
        });
    if let Some(found) = revoked {
        return Check::Revoked {
            path: found.path.clone(),
            line: found.line,
        };
    }

    let saved = deciding_keys(name, own, openssh);
    if saved.iter().any(|saved| saved.key.is_same(key)) {
        return Check::Known;
    }
    Check::Ask(Doubt {
        saved,
        gaps: [&own.gap, &openssh.gap]
            .into_iter()
            .flatten()
            .cloned()
            .collect(),
    })
}

#[cfg(test)]
mod tests;
