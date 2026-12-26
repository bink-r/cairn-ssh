//! Errors reported by the host store.
//!
//! None of them holds anything from the file, because someone may have written a
//! password into it by hand.

use std::io;
use std::path::PathBuf;

use thiserror::Error;

/// Why the saved hosts could not be read or changed.
#[derive(Debug, Error)]
pub enum HostsError {
    /// The file exists but could not be read, or is larger than 16 MiB.
    #[error("cannot read hosts file {}", path.display())]
    Read {
        /// The hosts file.
        path: PathBuf,
        /// What went wrong.
        source: io::Error,
    },
    /// The file, its lock, or its directory could not be written.
    #[error("cannot write hosts file {}", path.display())]
    Write {
        /// The hosts file.
        path: PathBuf,
        /// What went wrong.
        source: io::Error,
    },
    /// Another copy of Cairn keeps the file to itself.
    #[error("hosts file {} is in use by another copy of Cairn", path.display())]
    Busy {
        /// The hosts file.
        path: PathBuf,
    },
    /// The file is not a valid hosts file.
    #[error(
        "invalid hosts file {}{}: {reason}",
        path.display(),
        line.map(|line| format!(", line {line}")).unwrap_or_default()
    )]
    Invalid {
        /// The hosts file.
        path: PathBuf,
        /// The line with the problem, counted from 1, if it is on one line.
        line: Option<usize>,
        /// What is wrong. It never quotes the file.
        reason: String,
    },
    /// The file uses a format version this build does not know.
    #[error("unsupported hosts schema {found} in {}", path.display())]
    UnsupportedSchema {
        /// The hosts file.
        path: PathBuf,
        /// The schema number in the file.
        found: i64,
    },
    /// A key file has a path that cannot be written as text.
    #[error("the path of the key file is not valid Unicode, so it cannot be saved")]
    PathNotUnicode,
    /// The host to change is not in the file any more.
    #[error("the saved host no longer exists")]
    NotFound,
}
