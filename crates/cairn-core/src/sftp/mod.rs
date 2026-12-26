//! Files on the server, and copying them to and from this computer.
//!
//! The protocol comes from russh-sftp. None of its types appear in this module's
//! public API. Everything a server sends is untrusted: names, sizes, and how much
//! there is of it.

mod client;
mod copy;
mod error;
mod files;
mod job;
mod listing;
mod name;
mod pace;
mod path;
mod transfer;

pub use error::SftpError;
pub use files::{Files, FilesState, FilesView};
pub(crate) use files::{Service, channel};
pub use listing::{Entry, EntryKind, Folder, SortBy};
pub use name::{LocalName, RemoteName};
pub use path::RemotePath;
pub use transfer::{Answer, Direction, Note, Question, Transfer, TransferId, TransferState};

#[cfg(test)]
mod tests;
