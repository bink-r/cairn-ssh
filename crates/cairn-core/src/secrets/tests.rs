use std::sync::Arc;

use secrecy::ExposeSecret as _;

use super::*;
use crate::hosts::{HostDetails, HostId};

fn profile(host: &str, port: u16, user: &str, login: HostLogin) -> HostProfile {
    let details = HostDetails::new("", host, port, user, login).unwrap();
    HostProfile::new(HostId::parse("0123456789abcdef").unwrap(), details)
}

fn key() -> HostLogin {
    HostLogin::Key {
        path: "id_ed25519".into(),
    }
}

#[test]
fn a_secret_belongs_to_one_login() {
    let id = |host: &str, port, user: &str| {
        SecretId::of(&profile(host, port, user, HostLogin::Password))
    };
    let usual = id("example.org", 22, "me");
    assert_eq!(usual.name(), "0123456789abcdef/password/example.org/22/me");
    assert_eq!(usual, id("Example.ORG", 22, "me"));
    for other in [
        id("evil.example", 22, "me"),
        id("example.org", 2222, "me"),
        id("example.org", 22, "Me"),
        id("example.org", 22, "root"),
        SecretId::of(&profile("example.org", 22, "me", key())),
    ] {
        assert_ne!(usual, other);
    }

    // Another host with the same details has secrets of its own.
    let details = profile("example.org", 22, "me", HostLogin::Password);
    let twin = HostProfile::new(HostId::random(), details.details().clone());
    assert_ne!(usual, SecretId::of(&twin));
}

#[test]
fn parts_of_a_name_cannot_run_into_each_other() {
    let name = |host: &str, user: &str| {
        SecretId::of(&profile(host, 22, user, HostLogin::Password)).to_string()
    };
    assert_ne!(name("a/22/b", "c"), name("a", "b/22/c"));
    assert_ne!(name("a%2Fb", "c"), name("a/b", "c"));
}

#[test]
fn orphans_are_what_a_changed_host_no_longer_uses() {
    let old = profile("example.org", 22, "me", HostLogin::Password);
    let password = SecretId::new(&old, SecretKind::Password);
    let passphrase = SecretId::new(&old, SecretKind::Passphrase);
    let both = vec![password.clone(), passphrase.clone()];

    assert_eq!(SecretId::orphaned(&old, None), both);
    assert_eq!(SecretId::orphaned(&old, Some(&old)), [passphrase]);
    let with_key = profile("example.org", 22, "me", key());
    assert_eq!(SecretId::orphaned(&old, Some(&with_key)), [password]);
    let moved = profile("other.example", 22, "me", HostLogin::Password);
    assert_eq!(SecretId::orphaned(&old, Some(&moved)), both);
}

#[tokio::test]
async fn the_vault_remembers_what_it_learns() {
    let vault = Vault::new(Arc::new(MemoryStore::default()));
    let id = SecretId::of(&profile("example.org", 22, "me", HostLogin::Password));

    assert_eq!(vault.status(&id), None);
    assert_eq!(vault.status(&id), Some(SecretStatus::Checking));
    assert!(vault.read(&id).await.unwrap().is_none());
    assert_eq!(vault.status(&id), Some(SecretStatus::Missing));

    vault.write(&id, "hunter2".into()).await.unwrap();
    assert_eq!(vault.status(&id), Some(SecretStatus::Saved));
    let secret = vault.read(&id).await.unwrap().unwrap();
    assert_eq!(secret.expose_secret(), "hunter2");

    vault.delete(&id).await.unwrap();
    assert_eq!(vault.status(&id), Some(SecretStatus::Missing));
    vault.delete(&id).await.unwrap();
}

#[tokio::test]
async fn a_missing_keychain_is_reported_every_time() {
    let error = SecretError::Unavailable {
        reason: "no service".to_owned(),
    };
    let vault = Vault::new(Arc::new(NoStore::new(error.clone())));
    let id = SecretId::of(&profile("example.org", 22, "me", HostLogin::Password));
    assert_eq!(vault.read(&id).await.err(), Some(error.clone()));
    assert_eq!(vault.write(&id, "x".into()).await, Err(error.clone()));
    assert_eq!(vault.delete(&id).await, Err(error.clone()));
    assert_eq!(vault.status(&id), Some(SecretStatus::Failed(error.clone())));

    // A failed deletion is told once, because the secret may still be there.
    assert_eq!(vault.take_not_deleted(), [error]);
    assert!(vault.take_not_deleted().is_empty());

    // Only a failure is looked up again.
    vault.forget_failure(&id);
    assert_eq!(vault.status(&id), None);
    vault.forget_failure(&id);
    assert_eq!(vault.status(&id), Some(SecretStatus::Checking));
}

/// Touches the keychain of whoever runs it, under a service name for tests only.
#[cfg(feature = "keychain")]
#[test]
#[ignore = "uses the real keychain"]
fn the_real_keychain_saves_reads_and_deletes() {
    let store = Keychain::open_as("Cairn test, please delete").unwrap();
    let details = HostDetails::new("", "example.org", 22, "me", HostLogin::Password).unwrap();
    // A new id each time, so that a leftover cannot make this pass.
    let id = SecretId::of(&HostProfile::new(HostId::random(), details));

    // The store is not used after a panic, except to clean up.
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        assert!(store.read(&id).unwrap().is_none());
        for secret in ["first", "secónd \u{2713} \"quoted\" ", ""] {
            store.write(&id, &secret.into()).unwrap();
            let read = store.read(&id).unwrap().unwrap();
            assert!(read.expose_secret() == secret);
        }
        #[cfg(windows)]
        assert_eq!(
            store.write(&id, &"x".repeat(1281).into()),
            Err(SecretError::TooLong)
        );
    }));
    store.delete(&id).unwrap();
    assert!(store.read(&id).unwrap().is_none());
    store.delete(&id).unwrap();
    if let Err(panic) = result {
        std::panic::resume_unwind(panic);
    }
}
