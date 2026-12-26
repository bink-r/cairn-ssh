//! The encrypted file with the commands of one server.
//!
//! It is AES-256-GCM: whoever does not have the key can neither read the commands nor
//! change them unnoticed. The id of the server is part of what is checked, so that a
//! file cannot be given to another server.

use ring::aead::{AES_256_GCM, Aad, LessSafeKey, NONCE_LEN, Nonce, UnboundKey};
use ring::rand::{SecureRandom, SystemRandom};
use secrecy::zeroize::Zeroizing;
use secrecy::{ExposeSecret as _, SecretString};

use super::CommandsError;

/// The beginning of every file, with the version of the format.
const MAGIC: &[u8] = b"cairn-commands-1\n";

const KEY_BYTES: usize = 32;

/// The key for all files, as the text that is in the keychain.
#[derive(Clone)]
pub(super) struct FileKey(SecretString);

impl FileKey {
    pub(super) fn random() -> Result<Self, CommandsError> {
        let mut bytes = Zeroizing::new([0; KEY_BYTES]);
        SystemRandom::new()
            .fill(&mut *bytes)
            .map_err(|_| CommandsError::Encrypt)?;
        let digits: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
        Ok(Self(digits.into()))
    }

    /// Takes over what is in the keychain. `None` if it is not a key.
    pub(super) fn from_text(text: SecretString) -> Option<Self> {
        let key = Self(text);
        key.bytes().map(|_| key)
    }

    pub(super) fn text(&self) -> &SecretString {
        &self.0
    }

    fn bytes(&self) -> Option<Zeroizing<[u8; KEY_BYTES]>> {
        let text = self.0.expose_secret();
        if text.len() != KEY_BYTES * 2 || !text.bytes().all(|c| c.is_ascii_hexdigit()) {
            return None;
        }
        let mut bytes = Zeroizing::new([0; KEY_BYTES]);
        for (index, byte) in bytes.iter_mut().enumerate() {
            *byte = u8::from_str_radix(text.get(index * 2..index * 2 + 2)?, 16).ok()?;
        }
        Some(bytes)
    }

    fn cipher(&self) -> Option<LessSafeKey> {
        let bytes = self.bytes()?;
        let key = UnboundKey::new(&AES_256_GCM, &*bytes).ok()?;
        Some(LessSafeKey::new(key))
    }
}

fn bound_to(host: &str) -> Aad<Vec<u8>> {
    Aad::from([MAGIC, host.as_bytes()].concat())
}

/// Encrypts `text` for the server `host`.
pub(super) fn seal(key: &FileKey, host: &str, text: &str) -> Result<Vec<u8>, CommandsError> {
    let cipher = key.cipher().ok_or(CommandsError::Encrypt)?;
    // A new one every time. With 96 random bits, two are never the same in practice.
    let mut nonce = [0; NONCE_LEN];
    SystemRandom::new()
        .fill(&mut nonce)
        .map_err(|_| CommandsError::Encrypt)?;
    let mut content = text.as_bytes().to_vec();
    cipher
        .seal_in_place_append_tag(
            Nonce::assume_unique_for_key(nonce),
            bound_to(host),
            &mut content,
        )
        .map_err(|_| CommandsError::Encrypt)?;
    Ok([MAGIC, &nonce, &content].concat())
}

/// Decrypts what [`seal`] has made for the same server with the same key.
pub(super) fn open(
    key: &FileKey,
    host: &str,
    file: &[u8],
) -> Result<Zeroizing<String>, CommandsError> {
    let cipher = key.cipher().ok_or(CommandsError::Damaged)?;
    let rest = file.strip_prefix(MAGIC).ok_or(CommandsError::Damaged)?;
    let (nonce, content) = rest
        .split_first_chunk::<NONCE_LEN>()
        .ok_or(CommandsError::Damaged)?;
    let mut content = Zeroizing::new(content.to_vec());
    let text = cipher
        .open_in_place(
            Nonce::assume_unique_for_key(*nonce),
            bound_to(host),
            &mut content,
        )
        .map_err(|_| CommandsError::Damaged)?;
    let text = std::str::from_utf8(text).map_err(|_| CommandsError::Damaged)?;
    Ok(Zeroizing::new(text.to_owned()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opens_what_it_sealed() {
        let key = FileKey::random().unwrap();
        for text in ["", "ls -l\nécho ü\n"] {
            let file = seal(&key, "a1", text).unwrap();
            assert_eq!(**open(&key, "a1", &file).unwrap(), *text);
        }
        let again = FileKey::from_text(key.text().clone()).unwrap();
        let file = seal(&key, "a1", "ls").unwrap();
        assert_eq!(**open(&again, "a1", &file).unwrap(), *"ls");
    }

    #[test]
    fn nobody_can_read_it() {
        let key = FileKey::random().unwrap();
        let file = seal(&key, "a1", "echo a-very-special-word").unwrap();
        let shown = String::from_utf8_lossy(&file);
        assert!(
            !shown.contains("echo") && !shown.contains("special"),
            "{shown}"
        );
        // The same text looks different each time.
        assert_ne!(file, seal(&key, "a1", "echo a-very-special-word").unwrap());
    }

    #[test]
    fn refuses_everything_else() {
        let key = FileKey::random().unwrap();
        let file = seal(&key, "a1", "ls").unwrap();
        let is_damaged = |result| matches!(result, Err(CommandsError::Damaged));
        assert!(is_damaged(open(&FileKey::random().unwrap(), "a1", &file)));
        assert!(is_damaged(open(&key, "a2", &file)), "another server");
        for index in 0..file.len() {
            let mut changed = file.clone();
            changed[index] ^= 1;
            assert!(is_damaged(open(&key, "a1", &changed)), "byte {index}");
            assert!(
                is_damaged(open(&key, "a1", &file[..index])),
                "length {index}"
            );
        }
    }

    #[test]
    fn only_takes_a_real_key() {
        for text in ["", "abc", &"g".repeat(64), &"a".repeat(63), &"é".repeat(32)] {
            assert!(
                FileKey::from_text(text.to_owned().into()).is_none(),
                "{text}"
            );
        }
    }
}
