//! SSH connections: host key decision, login, and the remote shell.
//!
//! The protocol comes from russh. None of its types appear in this module's
//! public API. Sessions are run by [`crate::session`].

mod auth;
mod connection;
mod error;
mod host_key;
mod key_file;
mod request;
mod shell;

pub use error::{ConnectError, RequestError};
pub use host_key::HostKey;
pub use request::{ConnectRequest, Credentials};
pub use secrecy::SecretString;

pub(crate) use auth::{Login, load_key};
pub(crate) use connection::Connection;
pub(crate) use request::check_server;
pub(crate) use shell::{Answer, Shell, ShellOutput, ShellReader, ShellWriter};
