//! What is in a folder on the server.

use std::cmp::Ordering;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use russh_sftp::protocol::{File, FileAttributes, FileMode};

use super::{RemoteName, RemotePath};

/// The most entries of one folder that are kept.
pub(super) const MAX_ENTRIES: usize = 100_000;
/// The most memory for the names in one folder.
const MAX_NAME_BYTES: usize = 32 * 1024 * 1024;

/// What an entry is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntryKind {
    /// A folder.
    Folder,
    /// A file with contents.
    File,
    /// A symbolic link to something else.
    Link,
    /// A device, a socket, or a pipe. It cannot be copied.
    Other,
}

impl EntryKind {
    pub(super) fn of(attributes: &FileAttributes) -> Self {
        // Some servers do not say what an entry is. Most entries are files.
        let Some(mode) = attributes.permissions else {
            return Self::File;
        };
        match FileMode::from_bits_truncate(mode) {
            FileMode::DIR => Self::Folder,
            FileMode::LNK => Self::Link,
            mode if mode == FileMode::REG || mode.is_empty() => Self::File,
            _ => Self::Other,
        }
    }
}

/// A file or folder on the server, as the server describes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    /// Its name in the folder.
    pub name: RemoteName,
    /// What it is.
    pub kind: EntryKind,
    /// The size in bytes, if the server says so.
    pub size: Option<u64>,
    /// When it was last changed, if the server says so.
    pub modified: Option<SystemTime>,
}

/// A folder on the server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Folder {
    /// Where it is.
    pub path: RemotePath,
    /// What is in it, in the order of the server.
    pub entries: Vec<Entry>,
    /// Whether there is more than Cairn keeps.
    pub is_cut_off: bool,
    /// How many entries were left out because their names cannot be names.
    pub unusable: usize,
}

/// Collects the entries of a folder, up to a limit.
pub(super) struct Collector {
    folder: Folder,
    seen: usize,
    name_bytes: usize,
}

impl Collector {
    pub(super) fn new(path: RemotePath) -> Self {
        Self {
            folder: Folder {
                path,
                entries: Vec::new(),
                is_cut_off: false,
                unusable: 0,
            },
            seen: 0,
            name_bytes: 0,
        }
    }

    /// Takes in what the server sent. Returns whether there is room for more.
    pub(super) fn add(&mut self, files: Vec<File>) -> bool {
        for file in files {
            let bytes = file.filename.into_bytes();
            if matches!(bytes.as_slice(), b"." | b"..") {
                continue;
            }
            self.seen += 1;
            self.name_bytes = self.name_bytes.saturating_add(bytes.len());
            if self.seen > MAX_ENTRIES || self.name_bytes > MAX_NAME_BYTES {
                self.folder.is_cut_off = true;
                return false;
            }
            let Some(name) = RemoteName::new(bytes) else {
                self.folder.unusable += 1;
                continue;
            };
            self.folder.entries.push(Entry {
                name,
                kind: EntryKind::of(&file.attrs),
                size: file.attrs.size,
                modified: file
                    .attrs
                    .mtime
                    .map(|seconds| UNIX_EPOCH + Duration::from_secs(seconds.into())),
            });
        }
        true
    }

    pub(super) fn finish(self) -> Folder {
        self.folder
    }
}

/// What a listing is sorted by.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum SortBy {
    /// The name, without regard to case.
    #[default]
    Name,
    /// The size in bytes.
    Size,
    /// The time of the last change.
    Modified,
}

impl Folder {
    /// The positions of the entries to show, in order. Folders come first in
    /// either direction. Entries that are equal are in the order of their names.
    pub fn arranged(&self, by: SortBy, descending: bool, show_hidden: bool) -> Vec<usize> {
        let mut shown: Vec<(usize, &Entry, String)> = self
            .entries
            .iter()
            .enumerate()
            .filter(|(_, entry)| show_hidden || !entry.name.is_hidden())
            .map(|(index, entry)| (index, entry, entry.name.to_string().to_lowercase()))
            .collect();
        shown.sort_by(|(_, a, a_name), (_, b, b_name)| {
            let folders_first = (b.kind == EntryKind::Folder).cmp(&(a.kind == EntryKind::Folder));
            let names = || a_name.cmp(b_name).then_with(|| a.name.cmp(&b.name));
            let order = match by {
                SortBy::Name => names(),
                SortBy::Size => a.size.cmp(&b.size),
                SortBy::Modified => a.modified.cmp(&b.modified),
            };
            let order = if descending { order.reverse() } else { order };
            folders_first.then(order).then_with(|| match by {
                SortBy::Name => Ordering::Equal,
                _ => names(),
            })
        });
        shown.into_iter().map(|(index, ..)| index).collect()
    }
}
