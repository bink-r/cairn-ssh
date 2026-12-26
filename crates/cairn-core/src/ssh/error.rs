//! Errors reported while connecting. None of them ever holds a secret.

use std::error::Error;
use std::io;
use std::path::PathBuf;

use thiserror::Error;

use crate::known_hosts::KnownHostsError;

/// Why the entered connection details cannot be used.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum RequestError {
    /// The host is empty or holds spaces or control characters.
    #[error("enter a host name or IP address")]
    Host,
    /// The port is zero.
    #[error("the port must be between 1 and 65535")]
    Port,
    /// The user name is empty or holds control characters.
    #[error("enter a user name")]
    User,
    /// No key file was given.
    #[error("enter the path of a private key file")]
    KeyFile,
}

/// Why a connection could not be made or a login failed.
#[derive(Debug, Error)]
pub enum ConnectError {
    /// The host name has no known address.
    #[error("cannot find the host {host}")]
    UnknownHost {
        /// The host as entered.
        host: String,
        /// What went wrong.
        source: io::Error,
    },
    /// No connection could be made to the port.
    #[error("cannot connect to {host} on port {port}")]
    Unreachable {
        /// The host as entered.
        host: String,
        /// The port.
        port: u16,
        /// What went wrong.
        source: io::Error,
    },
    /// The server took too long to answer.
    #[error("the server did not answer in time")]
    TimedOut,
    /// The server ended the connection.
    #[error("the server closed the connection")]
    ClosedByServer,
    /// The server supports no algorithm that Cairn considers safe.
    #[error("the server only supports outdated or unknown {kind} algorithms: {}", offered.join(", "))]
    NoCommonAlgorithm {
        /// What the algorithm is for, such as `host key`.
        kind: &'static str,
        /// What the server offers.
        offered: Vec<String>,
    },
    /// The user did not accept the host key.
    #[error("the host key was not accepted")]
    HostKeyRejected,
    /// The host key is marked as revoked.
    #[error("the host key of this server was revoked in line {line} of {}", path.display())]
    HostKeyRevoked {
        /// The file that says so.
        path: PathBuf,
        /// The line, counted from 1.
        line: usize,
    },
    /// The list of trusted servers cannot be used.
    #[error(transparent)]
    KnownHosts(#[from] KnownHostsError),
    /// The key file could not be read.
    #[error("cannot read the key file {}", path.display())]
    KeyFileUnreadable {
        /// The key file.
        path: PathBuf,
        /// What went wrong.
        source: io::Error,
    },
    /// The file does not hold a private key in a supported format.
    #[error("{} is not a supported private key", path.display())]
    KeyFileInvalid {
        /// The key file.
        path: PathBuf,
    },
    /// The key is encrypted and no passphrase was given.
    #[error("the key {} needs a passphrase", path.display())]
    PassphraseRequired {
        /// The key file.
        path: PathBuf,
    },
    /// The key could not be decrypted.
    #[error("wrong passphrase for the key {}", path.display())]
    WrongPassphrase {
        /// The key file.
        path: PathBuf,
    },
    /// The server does not allow this way of logging in.
    #[error("the server does not accept a {wanted} login; it offers: {}", offered.join(", "))]
    MethodNotOffered {
        /// The chosen way of logging in.
        wanted: &'static str,
        /// The methods the server names.
        offered: Vec<String>,
    },
    /// The user name or password is wrong.
    #[error("wrong user name or password")]
    PasswordRejected,
    /// The server does not know the key for this user.
    #[error("the server does not accept this key for this user")]
    KeyRejected,
    /// The user did not enter the password or passphrase.
    #[error("the login was canceled")]
    LoginCanceled,
    /// The server wants another proof of identity after this one.
    #[error("the server asks for an additional login step, which is not supported yet")]
    AdditionalStepRequired,
    /// The server refused to start a terminal or shell.
    #[error("the server refused to start a shell")]
    ShellRefused,
    /// The server broke the protocol, or the connection failed.
    #[error("the connection failed")]
    Protocol(#[source] Box<dyn Error + Send + Sync>),
}

impl ConnectError {
    /// What the user can do about it, if the message does not say so already.
    pub fn advice(&self) -> Option<&'static str> {
        Some(match self {
            ConnectError::UnknownHost { .. } => {
                "Check the spelling of the host, and whether this computer has a network."
            }
            ConnectError::Unreachable { .. } | ConnectError::TimedOut => {
                "Check the address and the port, whether the server is running, and whether \
                 a firewall is in between."
            }
            ConnectError::ClosedByServer => {
                "The server may be starting, or may refuse this computer after failed logins."
            }
            ConnectError::NoCommonAlgorithm { .. } => {
                "Cairn does not use methods that are known to be weak. The server needs an \
                 update."
            }
            ConnectError::HostKeyRevoked { .. } => {
                "Do not connect before the administrator of the server has explained it."
            }
            ConnectError::KeyFileInvalid { .. } => {
                "Choose the private key, and not the file that ends in .pub."
            }
            ConnectError::MethodNotOffered { .. } => "Choose another way to log in.",
            ConnectError::KeyRejected => {
                "Check the user name, and whether the public key is in authorized_keys on \
                 the server."
            }
            ConnectError::ShellRefused => {
                "This account may only be meant for files or for one command."
            }
            ConnectError::HostKeyRejected
            | ConnectError::KnownHosts(_)
            | ConnectError::KeyFileUnreadable { .. }
            | ConnectError::PassphraseRequired { .. }
            | ConnectError::WrongPassphrase { .. }
            | ConnectError::PasswordRejected
            | ConnectError::LoginCanceled
            | ConnectError::AdditionalStepRequired
            | ConnectError::Protocol(_) => return None,
        })
    }

    /// Whether it may work later without anybody changing anything, as when a
    /// network is away for a moment. A refusal does not pass, and trying it again
    /// and again can get the user blocked.
    pub fn may_pass(&self) -> bool {
        match self {
            ConnectError::UnknownHost { .. }
            | ConnectError::Unreachable { .. }
            | ConnectError::TimedOut
            | ConnectError::ClosedByServer => true,
            ConnectError::NoCommonAlgorithm { .. }
            | ConnectError::HostKeyRejected
            | ConnectError::HostKeyRevoked { .. }
            | ConnectError::KnownHosts(_)
            | ConnectError::KeyFileUnreadable { .. }
            | ConnectError::KeyFileInvalid { .. }
            | ConnectError::PassphraseRequired { .. }
            | ConnectError::WrongPassphrase { .. }
            | ConnectError::MethodNotOffered { .. }
            | ConnectError::PasswordRejected
            | ConnectError::KeyRejected
            | ConnectError::LoginCanceled
            | ConnectError::AdditionalStepRequired
            | ConnectError::ShellRefused => false,
            // The network, and not something that the server did wrong.
            ConnectError::Protocol(source) => {
                matches!(source.downcast_ref(), Some(russh::Error::IO(_)))
            }
        }
    }
}

impl From<russh::Error> for ConnectError {
    fn from(error: russh::Error) -> Self {
        use russh::{AlgorithmKind, Error as E};

        match error {
            E::NoCommonAlgo { kind, theirs, .. } => ConnectError::NoCommonAlgorithm {
                kind: match kind {
                    AlgorithmKind::Kex => "key exchange",
                    AlgorithmKind::Key => "host key",
                    AlgorithmKind::Cipher => "encryption",
                    AlgorithmKind::Compression => "compression",
                    AlgorithmKind::Mac => "integrity",
                },
                offered: theirs,
            },
            E::HUP | E::Disconnect | E::SendError | E::RecvError => ConnectError::ClosedByServer,
            E::ConnectionTimeout | E::KeepaliveTimeout | E::InactivityTimeout | E::Elapsed(_) => {
                ConnectError::TimedOut
            }
            E::IO(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::ConnectionReset
                        | io::ErrorKind::ConnectionAborted
                        | io::ErrorKind::BrokenPipe
                        | io::ErrorKind::UnexpectedEof
                ) =>
            {
                ConnectError::ClosedByServer
            }
            error => ConnectError::Protocol(Box::new(error)),
        }
    }
}
