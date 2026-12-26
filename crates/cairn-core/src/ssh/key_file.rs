//! Reading private key files.

use std::fs::File;
use std::io::{self, Read as _};
use std::path::Path;

use russh::keys::{Error as KeyError, PrivateKey, decode_secret_key};
use secrecy::zeroize::Zeroizing;
use secrecy::{ExposeSecret as _, SecretString};

use super::ConnectError;

/// Far larger than any key, but keeps a wrong path from filling the memory.
const MAX_KEY_FILE_BYTES: u64 = 1024 * 1024;

/// Reads and, if needed, decrypts a private key. Decrypting takes long on
/// purpose, so this must not run on an async worker thread.
pub(super) fn load(
    path: &Path,
    passphrase: Option<&SecretString>,
) -> Result<PrivateKey, ConnectError> {
    let unreadable = |source| ConnectError::KeyFileUnreadable {
        path: path.to_owned(),
        source,
    };
    let invalid = || ConnectError::KeyFileInvalid {
        path: path.to_owned(),
    };

    let mut text = Zeroizing::new(String::new());
    match File::open(path)
        .map_err(unreadable)?
        .take(MAX_KEY_FILE_BYTES)
        .read_to_string(&mut text)
    {
        Ok(_) => {}
        // Not UTF-8, so not a key in any supported format.
        Err(error) if error.kind() == io::ErrorKind::InvalidData => return Err(invalid()),
        Err(error) => return Err(unreadable(error)),
    }

    match decode_secret_key(&text, None) {
        Ok(key) => Ok(key),
        Err(error) => {
            if !matches!(error, KeyError::KeyIsEncrypted) && !looks_encrypted(&text) {
                return Err(invalid());
            }
            let Some(passphrase) = passphrase.filter(|secret| !secret.expose_secret().is_empty())
            else {
                return Err(ConnectError::PassphraseRequired {
                    path: path.to_owned(),
                });
            };
            decode_secret_key(&text, Some(passphrase.expose_secret())).map_err(|_| {
                ConnectError::WrongPassphrase {
                    path: path.to_owned(),
                }
            })
        }
    }
}

/// Whether the header of a PKCS#8 or PuTTY key says that it is encrypted. For
/// these, russh reports only that it cannot parse them.
fn looks_encrypted(text: &str) -> bool {
    text.contains("BEGIN ENCRYPTED PRIVATE KEY")
        || (text.starts_with("PuTTY-User-Key-File-")
            && text
                .lines()
                .filter_map(|line| line.strip_prefix("Encryption:"))
                .any(|cipher| cipher.trim() != "none"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use russh::keys::key::safe_rng;
    use russh::keys::ssh_key::LineEnding;
    use russh::keys::{Algorithm, encode_pkcs8_pem, encode_pkcs8_pem_encrypted};
    use std::fs;
    use std::path::PathBuf;
    use tempfile::TempDir;

    fn key() -> PrivateKey {
        PrivateKey::random(&mut safe_rng(), Algorithm::Ed25519).unwrap()
    }

    fn written(content: &[u8]) -> (TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("key");
        fs::write(&path, content).unwrap();
        (dir, path)
    }

    fn openssh(key: &PrivateKey) -> Vec<u8> {
        key.to_openssh(LineEnding::LF).unwrap().as_bytes().to_vec()
    }

    #[test]
    fn reads_unencrypted_keys_and_ignores_a_passphrase() {
        let key = key();
        let mut pkcs8 = Vec::new();
        encode_pkcs8_pem(&key, &mut pkcs8).unwrap();
        for content in [openssh(&key), pkcs8] {
            let (_dir, path) = written(&content);
            for passphrase in [None, Some("unneeded".into())] {
                let loaded = load(&path, passphrase.as_ref()).unwrap();
                assert_eq!(loaded.public_key().key_data(), key.public_key().key_data());
            }
        }
    }

    #[test]
    fn encrypted_keys_need_the_right_passphrase() {
        let key = key();
        let encrypted = key.encrypt(&mut safe_rng(), "right").unwrap();
        let mut pkcs8 = Vec::new();
        encode_pkcs8_pem_encrypted(&key, b"right", 10, &mut pkcs8).unwrap();
        for content in [openssh(&encrypted), pkcs8] {
            let (_dir, path) = written(&content);
            for missing in [None, Some("".into())] {
                assert!(matches!(
                    load(&path, missing.as_ref()),
                    Err(ConnectError::PassphraseRequired { .. })
                ));
            }
            assert!(matches!(
                load(&path, Some(&"wrong".into())),
                Err(ConnectError::WrongPassphrase { .. })
            ));
            let loaded = load(&path, Some(&"right".into())).unwrap();
            assert_eq!(loaded.public_key().key_data(), key.public_key().key_data());
        }
    }

    #[test]
    fn recognizes_encrypted_putty_keys() {
        let header = |cipher| format!("PuTTY-User-Key-File-3: ssh-ed25519\nEncryption: {cipher}\n");
        assert!(looks_encrypted(&header("aes256-cbc")));
        assert!(!looks_encrypted(&header("none")));
    }

    #[test]
    fn rejects_other_files() {
        let public = key().public_key().to_openssh().unwrap();
        for content in [
            public.as_bytes(),
            b"",
            b"hello",
            b"\xff\xfe\x00",
            b"-----BEGIN OPENSSH PRIVATE KEY-----\nAAAA\n",
        ] {
            let (_dir, path) = written(content);
            assert!(matches!(
                load(&path, None),
                Err(ConnectError::KeyFileInvalid { .. })
            ));
        }
        let (dir, _) = written(b"");
        for path in [dir.path().join("missing"), dir.path().to_owned()] {
            assert!(matches!(
                load(&path, None),
                Err(ConnectError::KeyFileUnreadable { .. })
            ));
        }
    }
}
