//! Why there is no shell on this computer.

use std::io;

use thiserror::Error;

/// Why a shell on this computer did not start.
#[derive(Debug, Error)]
pub enum LocalError {
    /// There is no shell where it should be.
    #[error("PowerShell was not found on this computer")]
    Missing,
    /// The system refused to start it.
    #[error("the shell cannot be started")]
    Start(#[source] io::Error),
    /// It stopped before it had started, for a reason that is not known.
    #[error("the shell stopped while it was starting")]
    Stopped,
}
