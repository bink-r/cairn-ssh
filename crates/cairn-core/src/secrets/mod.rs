//! Passwords and passphrases of saved hosts, which are kept only in the keychain
//! of the operating system.
//!
//! The keychain is reached through [`SecretStore`], so that another one can be
//! plugged in. A secret belongs to one login: it is found only by a host with the
//! same id, address, port, and user. Changing where a saved host points to, also
//! by editing the file, therefore never sends its password somewhere else.

mod error;
#[cfg(feature = "keychain")]
mod keychain;
mod memory;
mod vault;

use std::fmt;

use secrecy::SecretString;

pub use error::SecretError;
#[cfg(feature = "keychain")]
pub use keychain::Keychain;
pub use memory::{MemoryStore, NoStore};
pub use vault::SecretStatus;
pub(crate) use vault::Vault;

use crate::hosts::{HostLogin, HostProfile};

/// What kind of secret it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SecretKind {
    /// The password of the user on the server.
    Password,
    /// The passphrase of a private key file.
    Passphrase,
}

/// Which secret is meant. It holds nothing secret itself.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct SecretId {
    kind: SecretKind,
    name: String,
}

impl SecretId {
    /// The secret of this kind that belongs to `profile` as it is now.
    pub fn new(profile: &HostProfile, kind: SecretKind) -> Self {
        let details = profile.details();
        let kind_name = match kind {
            SecretKind::Password => "password",
            SecretKind::Passphrase => "passphrase",
        };
        // The parts cannot run into each other, because none of them can hold a
        // slash. Host names do not depend on case; user names do.
        let name = format!(
            "{}/{kind_name}/{}/{}/{}",
            profile.id(),
            escape(&details.host().to_ascii_lowercase()),
            details.port(),
            escape(details.user()),
        );
        Self { kind, name }
    }

    /// The secret that `profile` uses to log in.
    pub fn of(profile: &HostProfile) -> Self {
        let kind = match profile.details().login() {
            HostLogin::Password => SecretKind::Password,
            HostLogin::Key { .. } => SecretKind::Passphrase,
        };
        Self::new(profile, kind)
    }

    /// The key of the files with remembered commands. It belongs to no host, and
    /// nobody is ever asked for it, so its kind does not matter.
    pub(crate) fn of_commands() -> Self {
        Self {
            kind: SecretKind::Password,
            name: "commands/key".to_owned(),
        }
    }

    /// The secrets that `old` may have and that `new` does not use, or all of
    /// them if the host is gone. They should be deleted.
    pub fn orphaned(old: &HostProfile, new: Option<&HostProfile>) -> Vec<Self> {
        let used = new.map(Self::of);
        [SecretKind::Password, SecretKind::Passphrase]
            .into_iter()
            .map(|kind| Self::new(old, kind))
            .filter(|id| Some(id) != used.as_ref())
            .collect()
    }

    /// What kind of secret it is.
    pub fn kind(&self) -> SecretKind {
        self.kind
    }

    /// The name in the store. It is unique, and holds the address and the user
    /// so that people can recognize the entry.
    pub fn name(&self) -> &str {
        &self.name
    }
}

impl fmt::Display for SecretId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.name)
    }
}

fn escape(part: &str) -> String {
    part.replace('%', "%25").replace('/', "%2F")
}

/// A place that keeps secrets. The methods may take long, for example because the
/// system asks the user for permission, so they are never called on the thread of
/// the user interface.
pub trait SecretStore: Send + Sync {
    /// The secret, or `None` if there is none.
    ///
    /// # Errors
    ///
    /// Fails if the store cannot be used or refuses.
    fn read(&self, id: &SecretId) -> Result<Option<SecretString>, SecretError>;

    /// Saves a secret in place of an earlier one.
    ///
    /// # Errors
    ///
    /// Fails if the store cannot be used, refuses, or cannot hold the secret.
    fn write(&self, id: &SecretId, secret: &SecretString) -> Result<(), SecretError>;

    /// Deletes a secret. It is no error if there is none.
    ///
    /// # Errors
    ///
    /// Fails if the store cannot be used or refuses.
    fn delete(&self, id: &SecretId) -> Result<(), SecretError>;
}

#[cfg(test)]
mod tests;
