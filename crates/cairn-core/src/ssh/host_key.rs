//! The key a server identifies itself with.

use russh::keys::{Algorithm, HashAlg, PublicKey};

/// The key a server identifies itself with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostKey {
    /// Without a comment, so that equal keys are equal values.
    key: PublicKey,
    algorithm: String,
    fingerprint: String,
}

impl HostKey {
    /// The key type, such as `ssh-ed25519`.
    pub fn algorithm(&self) -> &str {
        &self.algorithm
    }

    /// The SHA-256 fingerprint as OpenSSH writes it: `SHA256:...`.
    pub fn fingerprint(&self) -> &str {
        &self.fingerprint
    }

    /// Reads a public key as `known_hosts` holds it: the type, a space, and the
    /// key in base64. `None` if it is not one.
    pub fn from_openssh(text: &str) -> Option<Self> {
        PublicKey::from_openssh(text)
            .ok()
            .map(|key| Self::from(&key))
    }

    pub(crate) fn key_type(&self) -> Algorithm {
        self.key.algorithm()
    }

    /// Whether both are the same key. Compares the whole keys and not their
    /// fingerprints.
    pub(crate) fn is_same(&self, other: &HostKey) -> bool {
        self.key.key_data() == other.key.key_data()
    }

    /// The type and the key in base64, as `known_hosts` holds them.
    pub(crate) fn to_openssh(&self) -> Result<String, russh::keys::ssh_key::Error> {
        self.key.to_openssh()
    }
}

// Not public: russh's types stay inside this crate.
impl From<&PublicKey> for HostKey {
    fn from(key: &PublicKey) -> Self {
        let key = PublicKey::from(key.key_data().clone());
        Self {
            algorithm: key.algorithm().to_string(),
            fingerprint: key.fingerprint(HashAlg::Sha256).to_string(),
            key,
        }
    }
}
