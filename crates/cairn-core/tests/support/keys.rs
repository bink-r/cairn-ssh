//! Private keys for one test, generated on the spot and removed with it.

use std::fs;
use std::path::PathBuf;

use russh::keys::key::safe_rng;
use russh::keys::ssh_key::LineEnding;
use russh::keys::ssh_key::private::RsaKeypair;
use russh::keys::{Algorithm, HashAlg, PrivateKey};
use tempfile::TempDir;

use super::TestResult;

/// A private key file and what the server needs to know about it. It has no
/// `Debug`, so that no key can end up in test output.
pub struct KeyFile {
    pub path: PathBuf,
    /// The line for `authorized_keys`.
    pub public: String,
    /// SHA-256 fingerprint of the public key.
    pub fingerprint: String,
    _dir: TempDir,
}

pub fn ed25519() -> TestResult<KeyFile> {
    write(
        PrivateKey::random(&mut safe_rng(), Algorithm::Ed25519)?,
        None,
    )
}

pub fn encrypted_ed25519(passphrase: &str) -> TestResult<KeyFile> {
    write(
        PrivateKey::random(&mut safe_rng(), Algorithm::Ed25519)?,
        Some(passphrase),
    )
}

pub fn rsa_3072() -> TestResult<KeyFile> {
    let pair = RsaKeypair::random(&mut safe_rng(), 3072)?;
    write(PrivateKey::from(pair), None)
}

fn write(key: PrivateKey, passphrase: Option<&str>) -> TestResult<KeyFile> {
    let public = key.public_key().to_openssh()?;
    let fingerprint = key.public_key().fingerprint(HashAlg::Sha256).to_string();
    let key = match passphrase {
        Some(passphrase) => key.encrypt(&mut safe_rng(), passphrase)?,
        None => key,
    };
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("id");
    fs::write(&path, key.to_openssh(LineEnding::LF)?.as_bytes())?;
    Ok(KeyFile {
        path,
        public,
        fingerprint,
        _dir: dir,
    })
}
