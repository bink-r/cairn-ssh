//! Hosts the user has saved. Secrets are not part of them: those are only in the
//! keychain, see [`crate::secrets`].

mod error;
mod profile;
mod store;
#[cfg(test)]
mod tests;

pub use error::HostsError;
pub use profile::{HostDetails, HostId, HostLogin, HostProfile};
pub use store::HostStore;
