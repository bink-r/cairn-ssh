//! Errors about the list of trusted servers.

use std::io;
use std::path::PathBuf;

use thiserror::Error;

/// Why the list of trusted servers could not be read or changed.
#[derive(Debug, Error)]
pub enum KnownHostsError {
    /// The file exists but could not be read.
    #[error("cannot read the list of trusted servers {}", path.display())]
    Read {
        /// The file.
        path: PathBuf,
        /// What went wrong.
        source: io::Error,
    },
    /// The file could not be written. It is unchanged.
    #[error("cannot write the list of trusted servers {}", path.display())]
    Write {
        /// The file.
        path: PathBuf,
        /// What went wrong.
        source: io::Error,
    },
    /// Another copy of Cairn is changing the file and does not finish.
    #[error("the list of trusted servers {} is in use", path.display())]
    Busy {
        /// The file.
        path: PathBuf,
    },
    /// The files changed after the user was asked, so the answer may no longer
    /// be meant. Nothing was saved.
    #[error("the list of trusted servers has changed in the meantime")]
    Outdated,
    /// The saved key belongs to a pattern of names, which only the user can
    /// change.
    #[error("the key in line {line} of {} is saved for a pattern of names", path.display())]
    Pattern {
        /// The file.
        path: PathBuf,
        /// The line, counted from 1.
        line: usize,
    },
    /// The host name has characters with a special meaning in the file.
    #[error("the host name cannot be saved")]
    Name,
}
