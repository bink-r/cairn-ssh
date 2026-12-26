//! Errors of secret stores. None of them ever holds a secret.

use thiserror::Error;

/// Why a secret could not be read, saved, or deleted.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum SecretError {
    /// There is no keychain, or it is locked, or access was denied.
    #[error("the keychain is not available: {reason}")]
    Unavailable {
        /// What the system says.
        reason: String,
    },
    /// The keychain cannot hold a secret this long.
    #[error("the keychain cannot hold secrets this long")]
    TooLong,
    /// The entry in the keychain is not text, so Cairn did not write it.
    #[error("the entry in the keychain is damaged")]
    Damaged,
    /// Something else went wrong.
    #[error("the keychain reports an error: {reason}")]
    Failed {
        /// What the system says.
        reason: String,
    },
}
