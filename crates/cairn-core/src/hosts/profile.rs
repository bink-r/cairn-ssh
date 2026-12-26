//! What is saved about a host.

use std::fmt;
use std::path::{Path, PathBuf};

use crate::ssh::RequestError;

/// Length of an id: 64 bits in hexadecimal.
const ID_LENGTH: usize = 16;

/// Identifies a saved host. It never changes, and connects the host to its
/// secrets.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct HostId(String);

impl HostId {
    /// A new id that no other host has.
    pub(crate) fn random() -> Self {
        Self(format!("{:016x}", rand_u64()))
    }

    /// Reads an id from a file: 16 lowercase hexadecimal digits.
    pub(crate) fn parse(text: &str) -> Option<Self> {
        let valid = |byte: u8| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte);
        (text.len() == ID_LENGTH && text.bytes().all(valid)).then(|| Self(text.to_owned()))
    }

    pub(crate) fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for HostId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// How to log in to a saved host.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HostLogin {
    /// With a password.
    Password,
    /// With a private key file, which may need a passphrase.
    Key {
        /// The key file.
        path: PathBuf,
    },
}

/// Checked details of a host, as the user enters them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostDetails {
    name: Option<String>,
    host: String,
    port: u16,
    user: String,
    login: HostLogin,
}

impl HostDetails {
    /// Checks the details by the same rules as
    /// [`ConnectRequest`](crate::ssh::ConnectRequest). Spaces around the name are
    /// removed, and an empty name counts as none.
    ///
    /// # Errors
    ///
    /// Fails with the first detail that cannot be used.
    pub fn new(
        name: &str,
        host: &str,
        port: u16,
        user: &str,
        login: HostLogin,
    ) -> Result<Self, RequestError> {
        let host = crate::ssh::check_server(host, port, user)?;
        if let HostLogin::Key { path } = &login
            && path.as_os_str().is_empty()
        {
            return Err(RequestError::KeyFile);
        }
        let name: String = name.chars().filter(|c| !c.is_control()).collect();
        let name = name.trim();
        Ok(Self {
            name: (!name.is_empty()).then(|| name.to_owned()),
            host,
            port,
            user: user.to_owned(),
            login,
        })
    }

    /// The name the user gave the host.
    pub fn name(&self) -> Option<&str> {
        self.name.as_deref()
    }

    /// The host name or address.
    pub fn host(&self) -> &str {
        &self.host
    }

    /// The port.
    pub fn port(&self) -> u16 {
        self.port
    }

    /// The user name on the server.
    pub fn user(&self) -> &str {
        &self.user
    }

    /// How to log in.
    pub fn login(&self) -> &HostLogin {
        &self.login
    }

    /// The key file, if the host uses one.
    pub fn key_file(&self) -> Option<&Path> {
        match &self.login {
            HostLogin::Password => None,
            HostLogin::Key { path } => Some(path),
        }
    }

    /// What to call the host: its name, or `user@host`.
    pub fn label(&self) -> String {
        match &self.name {
            Some(name) => name.clone(),
            None => format!("{}@{}", self.user, self.host),
        }
    }
}

/// A saved host.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostProfile {
    id: HostId,
    details: HostDetails,
}

impl HostProfile {
    pub(crate) fn new(id: HostId, details: HostDetails) -> Self {
        Self { id, details }
    }

    /// The id, which never changes.
    pub fn id(&self) -> &HostId {
        &self.id
    }

    /// Everything the user entered.
    pub fn details(&self) -> &HostDetails {
        &self.details
    }
}

/// A random number from the operating system's seed. Ids only have to be
/// different, not secret.
fn rand_u64() -> u64 {
    use std::hash::{BuildHasher, RandomState};
    RandomState::new().hash_one(std::time::SystemTime::now())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn details(name: &str) -> HostDetails {
        HostDetails::new(name, " [::1] ", 2222, "me", HostLogin::Password).unwrap()
    }

    #[test]
    fn ids_are_random_and_readable_again() {
        let ids: std::collections::HashSet<HostId> =
            (0..10_000).map(|_| HostId::random()).collect();
        assert_eq!(ids.len(), 10_000);
        for id in ids {
            assert_eq!(HostId::parse(&id.to_string()), Some(id.clone()));
            assert_eq!(id.as_str().len(), ID_LENGTH);
        }
    }

    #[test]
    fn rejects_other_ids() {
        for text in [
            "",
            "3f9c2a7be04d516",
            "3f9c2a7be04d51689",
            "3F9C2A7BE04D5168",
            "3f9c2a7be04d516g",
            "+f9c2a7be04d5168",
        ] {
            assert_eq!(HostId::parse(text), None, "{text}");
        }
    }

    #[test]
    fn cleans_the_details() {
        let details = details("  Web\n server\t ");
        assert_eq!(details.name(), Some("Web server"));
        assert_eq!(details.host(), "::1");
        assert_eq!(details.port(), 2222);
        assert_eq!(details.user(), "me");
        assert_eq!(details.login(), &HostLogin::Password);
        assert_eq!(details.key_file(), None);
    }

    #[test]
    fn labels_with_the_name_or_the_login() {
        assert_eq!(details("Web").label(), "Web");
        for name in ["", "  ", "\n"] {
            assert_eq!(details(name).name(), None);
            assert_eq!(details(name).label(), "me@::1");
        }
    }

    #[test]
    fn rejects_unusable_details() {
        let new = |host, port, user, login| HostDetails::new("x", host, port, user, login);
        let password = || HostLogin::Password;
        assert_eq!(new("", 22, "me", password()), Err(RequestError::Host));
        assert_eq!(new("host", 0, "me", password()), Err(RequestError::Port));
        assert_eq!(new("host", 22, " ", password()), Err(RequestError::User));
        let empty = HostLogin::Key {
            path: PathBuf::new(),
        };
        assert_eq!(new("host", 22, "me", empty), Err(RequestError::KeyFile));
    }
}
