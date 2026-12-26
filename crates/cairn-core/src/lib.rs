#![deny(missing_docs)]
//! UI-independent logic for Cairn, a native desktop SSH client.
//!
//! This crate has no GUI dependency, so that other front ends can reuse it.

pub mod crash;
mod files;
pub mod hosts;
pub mod keymap;
pub mod known_hosts;
#[cfg(feature = "local-shell")]
pub mod local;
pub mod palette;
pub mod secrets;
pub mod session;
pub mod settings;
pub mod sftp;
pub mod ssh;
pub mod suggest;
pub mod terminal;
pub mod theme;
