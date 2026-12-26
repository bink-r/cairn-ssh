//! Stores that keep nothing on the computer.

use std::collections::HashMap;
use std::sync::{Mutex, PoisonError};

use secrecy::SecretString;

use super::{SecretError, SecretId, SecretStore};

/// Forgets everything when it is dropped. For tests.
#[derive(Default)]
pub struct MemoryStore(Mutex<HashMap<SecretId, SecretString>>);

impl SecretStore for MemoryStore {
    fn read(&self, id: &SecretId) -> Result<Option<SecretString>, SecretError> {
        let secrets = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        Ok(secrets.get(id).cloned())
    }

    fn write(&self, id: &SecretId, secret: &SecretString) -> Result<(), SecretError> {
        let mut secrets = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        secrets.insert(id.clone(), secret.clone());
        Ok(())
    }

    fn delete(&self, id: &SecretId) -> Result<(), SecretError> {
        let mut secrets = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        secrets.remove(id);
        Ok(())
    }
}

/// Stands in for a keychain that cannot be used, and says why each time.
pub struct NoStore(SecretError);

impl NoStore {
    /// A store that always fails with `reason`.
    pub fn new(reason: SecretError) -> Self {
        Self(reason)
    }
}

impl SecretStore for NoStore {
    fn read(&self, _: &SecretId) -> Result<Option<SecretString>, SecretError> {
        Err(self.0.clone())
    }

    fn write(&self, _: &SecretId, _: &SecretString) -> Result<(), SecretError> {
        Err(self.0.clone())
    }

    fn delete(&self, _: &SecretId) -> Result<(), SecretError> {
        Err(self.0.clone())
    }
}
