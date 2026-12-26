//! Why commands could not be kept.

use std::io;

use thiserror::Error;

use crate::secrets::SecretError;

/// Why commands are not kept after Cairn closes. It never holds a command.
#[derive(Debug, Error)]
pub enum CommandsError {
    /// The keychain could not give or keep the key of the files.
    #[error("the key for the remembered commands is not available")]
    Key(#[source] SecretError),
    /// A file could not be read.
    #[error("cannot read the remembered commands")]
    Read(#[source] io::Error),
    /// A file could not be written or deleted.
    #[error("cannot change the remembered commands")]
    Write(#[source] io::Error),
    /// A file was changed by something else, or belongs to another key.
    #[error("the remembered commands are damaged")]
    Damaged,
    /// The system has no random numbers, without which nothing can be encrypted.
    #[error("cannot encrypt the commands")]
    Encrypt,
}
