//! Errors reported by the settings store.

use std::io;
use std::path::PathBuf;

use thiserror::Error;

/// Why the settings could not be loaded or saved.
#[derive(Debug, Error)]
pub enum SettingsError {
    /// The file exists but could not be read, or is not UTF-8.
    #[error("cannot read settings file {}", path.display())]
    Read {
        /// The settings file.
        path: PathBuf,
        /// What went wrong.
        source: io::Error,
    },
    /// The file or its directory could not be written.
    #[error("cannot write settings file {}", path.display())]
    Write {
        /// The settings file.
        path: PathBuf,
        /// What went wrong.
        source: io::Error,
    },
    /// A file that does not load could not be moved aside before saving.
    #[error("cannot back up settings file {}", path.display())]
    Backup {
        /// The settings file.
        path: PathBuf,
        /// What went wrong.
        source: io::Error,
    },
    /// The file is not a valid settings file.
    #[error("invalid settings file {}", path.display())]
    Parse {
        /// The settings file.
        path: PathBuf,
        /// What went wrong.
        source: toml::de::Error,
    },
    /// The settings could not be written as TOML.
    #[error("cannot serialize the settings for {}", path.display())]
    Serialize {
        /// The settings file.
        path: PathBuf,
        /// What went wrong.
        source: toml::ser::Error,
    },
    /// The file uses a format version this build does not know.
    #[error("unsupported settings schema {found} in {}", path.display())]
    UnsupportedSchema {
        /// The settings file.
        path: PathBuf,
        /// The schema number in the file.
        found: i64,
    },
}
