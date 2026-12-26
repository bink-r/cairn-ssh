//! Why something with files did not work.

use std::io;
use std::path::PathBuf;
use std::sync::Arc;

use russh_sftp::client::error::Error as ProtocolError;
use russh_sftp::protocol::StatusCode;
use thiserror::Error;

use super::name::{readable, readable_path};

/// Why something with files on the server or here did not work. Text from the
/// server is in it only in a form that is safe to show.
#[derive(Debug, Clone, Error)]
pub enum SftpError {
    /// The server has no SFTP, or does not allow it.
    #[error("the server does not offer file transfer")]
    NotOffered,
    /// The server took too long to answer.
    #[error("the server did not answer in time")]
    TimedOut,
    /// The connection or its channel for files is gone.
    #[error("the connection for files was lost")]
    Disconnected,
    /// The server does not follow the protocol.
    #[error("the server sent an answer that makes no sense")]
    Nonsense,
    /// There is nothing at this path.
    #[error("{path} does not exist on the server")]
    NotFound {
        /// The path, ready to be shown.
        path: String,
    },
    /// The user has no right to do this.
    #[error("the server denies access to {path}")]
    Denied {
        /// The path, ready to be shown.
        path: String,
    },
    /// The server refused for a reason of its own.
    #[error("the server refused {path}{}", reason(message))]
    Refused {
        /// The path, ready to be shown.
        path: String,
        /// What the server said, ready to be shown. It may be empty.
        message: String,
    },
    /// The folder has something in it, or the server says no for another reason.
    #[error("cannot delete {path}. Only empty folders can be deleted")]
    FolderInUse {
        /// The path, ready to be shown.
        path: String,
    },
    /// Something has this name already.
    #[error("{path} exists already")]
    Exists {
        /// The path, ready to be shown.
        path: String,
    },
    /// The text is not a path.
    #[error("enter a path")]
    InvalidPath,
    /// The text cannot be the name of a file.
    #[error("a name cannot be empty and cannot hold a slash")]
    InvalidName,
    /// The file ended before its announced size.
    #[error("{path} was cut off")]
    CutOff {
        /// The path, ready to be shown.
        path: String,
    },
    /// Neither a file nor a folder.
    #[error("{path} is neither a file nor a folder")]
    NotCopyable {
        /// The path, ready to be shown.
        path: String,
    },
    /// There is more in a folder than Cairn copies at once.
    #[error("{path} holds too much to copy at once")]
    TooMuch {
        /// The path, ready to be shown.
        path: String,
    },
    /// A file on this computer cannot be read or written.
    #[error("cannot use {}", readable_path(path))]
    Local {
        /// The file or folder.
        path: PathBuf,
        /// What went wrong.
        source: Arc<io::Error>,
    },
}

fn reason(message: &str) -> String {
    if message.is_empty() {
        String::new()
    } else {
        format!(": {message}")
    }
}

impl SftpError {
    /// What `error` means for something done with `path`.
    pub(super) fn about(path: impl ToString, error: ProtocolError) -> Self {
        let path = path.to_string();
        match error {
            ProtocolError::Status(status) => match status.status_code {
                StatusCode::NoSuchFile => Self::NotFound { path },
                StatusCode::PermissionDenied => Self::Denied { path },
                StatusCode::NoConnection | StatusCode::ConnectionLost => Self::Disconnected,
                _ => {
                    // OpenSSH only says "Failure" when it has no better reason.
                    let message = readable(status.error_message.trim().as_bytes());
                    let says_nothing = message.eq_ignore_ascii_case("failure");
                    Self::Refused {
                        path,
                        message: if says_nothing { String::new() } else { message },
                    }
                }
            },
            ProtocolError::Timeout => Self::TimedOut,
            ProtocolError::IO(_) => Self::Disconnected,
            // The library also says this when the channel has ended.
            ProtocolError::UnexpectedBehavior(_) => Self::Disconnected,
            ProtocolError::UnexpectedPacket | ProtocolError::Limited(_) => Self::Nonsense,
        }
    }

    /// A problem with a file on this computer.
    pub(super) fn local(path: impl Into<PathBuf>, source: io::Error) -> Self {
        Self::Local {
            path: path.into(),
            source: Arc::new(source),
        }
    }

    /// Whether nothing else will work either until the files are opened again.
    pub(super) fn is_final(&self) -> bool {
        matches!(self, Self::Disconnected | Self::Nonsense)
    }
}
