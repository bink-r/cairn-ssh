//! The keychain of the operating system: Credential Manager on Windows, the
//! login keychain on macOS, and the Secret Service on Linux.

use std::collections::HashMap;
use std::sync::Arc;

use keyring_core::api::CredentialStoreApi;
use keyring_core::{Entry, Error};
use secrecy::{ExposeSecret as _, SecretString};

use super::{SecretError, SecretId, SecretStore};

/// What the entries are listed under in the tools of the system.
const SERVICE: &str = "Cairn";

/// The keychain of the operating system.
pub struct Keychain {
    store: Arc<dyn CredentialStoreApi + Send + Sync>,
    service: String,
}

impl Keychain {
    /// Connects to the keychain.
    ///
    /// # Errors
    ///
    /// Fails if the system has none that can be used.
    pub fn open() -> Result<Self, SecretError> {
        Self::open_as(SERVICE)
    }

    /// Like [`Keychain::open`], for entries of another service, so that a test
    /// cannot touch the real ones.
    pub fn open_as(service: &str) -> Result<Self, SecretError> {
        Ok(Self {
            store: native_store().map_err(convert)?,
            service: service.to_owned(),
        })
    }

    fn entry(&self, id: &SecretId) -> Result<Entry, SecretError> {
        #[cfg(windows)]
        let target = format!("{}/{}", self.service, id.name());
        #[cfg(windows)]
        let modifiers = Some(HashMap::from([
            ("target", target.as_str()),
            // The default, "Enterprise", lets entries roam to other computers of
            // a company network.
            ("persistence", "Local"),
        ]));
        #[cfg(not(windows))]
        let modifiers: Option<HashMap<&str, &str>> = None;
        self.store
            .build(&self.service, id.name(), modifiers.as_ref())
            .map_err(convert)
    }
}

impl SecretStore for Keychain {
    fn read(&self, id: &SecretId) -> Result<Option<SecretString>, SecretError> {
        match self.entry(id)?.get_password() {
            Ok(secret) => Ok(Some(secret.into())),
            Err(Error::NoEntry) => Ok(None),
            Err(error) => Err(convert(error)),
        }
    }

    fn write(&self, id: &SecretId, secret: &SecretString) -> Result<(), SecretError> {
        self.entry(id)?
            .set_password(secret.expose_secret())
            .map_err(convert)
    }

    fn delete(&self, id: &SecretId) -> Result<(), SecretError> {
        match self.entry(id)?.delete_credential() {
            Ok(()) | Err(Error::NoEntry) => Ok(()),
            Err(error) => Err(convert(error)),
        }
    }
}

#[cfg(windows)]
fn native_store() -> keyring_core::Result<Arc<dyn CredentialStoreApi + Send + Sync>> {
    Ok(windows_native_keyring_store::Store::new()?)
}

#[cfg(target_os = "macos")]
fn native_store() -> keyring_core::Result<Arc<dyn CredentialStoreApi + Send + Sync>> {
    Ok(apple_native_keyring_store::keychain::Store::new()?)
}

#[cfg(target_os = "linux")]
fn native_store() -> keyring_core::Result<Arc<dyn CredentialStoreApi + Send + Sync>> {
    Ok(zbus_secret_service_keyring_store::Store::new()?)
}

#[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
fn native_store() -> keyring_core::Result<Arc<dyn CredentialStoreApi + Send + Sync>> {
    Err(Error::NoDefaultStore)
}

/// Takes over what went wrong. Some of the original errors hold the secret they
/// failed on and show it in debug output, so they must not be passed on.
fn convert(error: Error) -> SecretError {
    match error {
        Error::NoStorageAccess(source) => SecretError::Unavailable {
            reason: source.to_string(),
        },
        Error::PlatformFailure(source) => SecretError::Failed {
            reason: source.to_string(),
        },
        Error::NoDefaultStore => SecretError::Unavailable {
            reason: "this system has none that Cairn supports".to_owned(),
        },
        Error::TooLong(..) => SecretError::TooLong,
        Error::BadEncoding(_) | Error::BadDataFormat(..) => SecretError::Damaged,
        Error::NoEntry => SecretError::Failed {
            reason: "the entry has disappeared".to_owned(),
        },
        Error::Ambiguous(_) => SecretError::Failed {
            reason: "there are several entries for this host".to_owned(),
        },
        // Without the text, which may repeat what was passed in.
        _ => SecretError::Failed {
            reason: "the request was not understood".to_owned(),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn errors_do_not_carry_the_secret() {
        let secret = b"hunter2".to_vec();
        let source = || Box::new(std::io::Error::other("denied"));
        for error in [
            Error::BadEncoding(secret.clone()),
            Error::BadDataFormat(secret.clone(), source()),
            Error::Invalid("password".into(), "hunter2".into()),
            Error::BadStoreFormat("hunter2".into()),
            Error::NotSupportedByStore("hunter2".into()),
            Error::TooLong("hunter2".into(), 3),
        ] {
            let error = convert(error);
            let text = format!("{error} {error:?}");
            assert!(!text.contains("hunter2"), "{text}");
            assert!(!text.contains("104, 117"), "{text}");
        }
        assert_eq!(
            convert(Error::NoStorageAccess(source())).to_string(),
            "the keychain is not available: denied"
        );
    }
}
