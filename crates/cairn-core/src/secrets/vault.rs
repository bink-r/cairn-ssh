//! Using a store without waiting for it.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use secrecy::SecretString;
use tokio::task::spawn_blocking;

use super::{SecretError, SecretId, SecretStore};

/// Whether a secret is saved, as far as is known.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum SecretStatus {
    /// Being looked up or changed.
    #[default]
    Checking,
    /// It is in the keychain.
    Saved,
    /// It is not.
    Missing,
    /// The keychain could not say, or did not do what was asked.
    Failed(SecretError),
}

/// A store together with what is known about its content.
pub(crate) struct Vault {
    store: Arc<dyn SecretStore>,
    known: Mutex<HashMap<SecretId, SecretStatus>>,
    /// Deletions that did not work, until someone asks.
    not_deleted: Mutex<Vec<SecretError>>,
}

impl Vault {
    pub(crate) fn new(store: Arc<dyn SecretStore>) -> Self {
        Self {
            store,
            known: Mutex::default(),
            not_deleted: Mutex::default(),
        }
    }

    /// What is known about a secret. `None` means that nobody has asked yet; it
    /// then counts as being checked, and the caller has to call
    /// [`Vault::read`].
    pub(crate) fn status(&self, id: &SecretId) -> Option<SecretStatus> {
        let mut known = self.known();
        if let Some(status) = known.get(id) {
            return Some(status.clone());
        }
        known.insert(id.clone(), SecretStatus::Checking);
        None
    }

    /// Forgets that a lookup failed, so that the next question about the secret
    /// looks again.
    pub(crate) fn forget_failure(&self, id: &SecretId) {
        let mut known = self.known();
        if matches!(known.get(id), Some(SecretStatus::Failed(_))) {
            known.remove(id);
        }
    }

    /// Why secrets could not be deleted since the last call.
    pub(crate) fn take_not_deleted(&self) -> Vec<SecretError> {
        std::mem::take(&mut *self.not_deleted())
    }

    pub(crate) async fn read(&self, id: &SecretId) -> Result<Option<SecretString>, SecretError> {
        let result = self.run(id, |store, id| store.read(id)).await;
        self.learn(
            id,
            match &result {
                Ok(Some(_)) => SecretStatus::Saved,
                Ok(None) => SecretStatus::Missing,
                Err(error) => SecretStatus::Failed(error.clone()),
            },
        );
        result
    }

    pub(crate) async fn write(
        &self,
        id: &SecretId,
        secret: SecretString,
    ) -> Result<(), SecretError> {
        let result = self
            .run(id, move |store, id| store.write(id, &secret))
            .await;
        self.learn(
            id,
            match &result {
                Ok(()) => SecretStatus::Saved,
                Err(error) => SecretStatus::Failed(error.clone()),
            },
        );
        result
    }

    pub(crate) async fn delete(&self, id: &SecretId) -> Result<(), SecretError> {
        self.learn(id, SecretStatus::Checking);
        let result = self.run(id, |store, id| store.delete(id)).await;
        if let Err(error) = &result {
            self.not_deleted().push(error.clone());
        }
        self.learn(
            id,
            match &result {
                Ok(()) => SecretStatus::Missing,
                Err(error) => SecretStatus::Failed(error.clone()),
            },
        );
        result
    }

    async fn run<T: Send + 'static>(
        &self,
        id: &SecretId,
        work: impl FnOnce(&dyn SecretStore, &SecretId) -> Result<T, SecretError> + Send + 'static,
    ) -> Result<T, SecretError> {
        let store = Arc::clone(&self.store);
        let id = id.clone();
        spawn_blocking(move || work(&*store, &id))
            .await
            .unwrap_or_else(|_| {
                Err(SecretError::Failed {
                    reason: "the request was interrupted".to_owned(),
                })
            })
    }

    fn learn(&self, id: &SecretId, status: SecretStatus) {
        self.known().insert(id.clone(), status);
    }

    fn not_deleted(&self) -> MutexGuard<'_, Vec<SecretError>> {
        self.not_deleted
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    fn known(&self) -> MutexGuard<'_, HashMap<SecretId, SecretStatus>> {
        self.known.lock().unwrap_or_else(PoisonError::into_inner)
    }
}
