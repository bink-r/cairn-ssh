//! What the user enters to connect.

use std::path::PathBuf;

use secrecy::SecretString;

use super::RequestError;
use crate::hosts::HostProfile;

/// How to prove who the user is. Debug output hides the secrets.
#[derive(Debug, Clone)]
pub enum Credentials {
    /// The password of the user on the server.
    Password(SecretString),
    /// A private key file.
    PrivateKey {
        /// The key file.
        path: PathBuf,
        /// The passphrase, needed only if the key is encrypted.
        passphrase: Option<SecretString>,
    },
    /// Whatever is saved for a host. The secret comes from the keychain, or from
    /// the user if it is not there.
    Saved(Box<HostProfile>),
}

/// Checked connection details.
#[derive(Debug, Clone)]
pub struct ConnectRequest {
    pub(crate) host: String,
    pub(crate) port: u16,
    pub(crate) user: String,
    pub(crate) credentials: Credentials,
}

impl ConnectRequest {
    /// Checks the details. Spaces around the host are ignored, and an IPv6
    /// address may be written in square brackets.
    ///
    /// # Errors
    ///
    /// Fails with the first detail that cannot be used.
    pub fn new(
        host: &str,
        port: u16,
        user: &str,
        credentials: Credentials,
    ) -> Result<Self, RequestError> {
        let host = check_server(host, port, user)?;
        if let Credentials::PrivateKey { path, .. } = &credentials
            && path.as_os_str().is_empty()
        {
            return Err(RequestError::KeyFile);
        }
        Ok(Self {
            host,
            port,
            user: user.to_owned(),
            credentials,
        })
    }

    /// Connects to a saved host.
    pub fn to_host(profile: &HostProfile) -> Self {
        let details = profile.details();
        Self {
            host: details.host().to_owned(),
            port: details.port(),
            user: details.user().to_owned(),
            credentials: Credentials::Saved(Box::new(profile.clone())),
        }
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
}

/// Checks where to connect and as whom. Returns the host without spaces around it
/// and without the square brackets of an IPv6 address.
pub(crate) fn check_server(host: &str, port: u16, user: &str) -> Result<String, RequestError> {
    let host = host.trim();
    let host = host
        .strip_prefix('[')
        .and_then(|rest| rest.strip_suffix(']'))
        .unwrap_or(host);
    if host.is_empty() || host.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err(RequestError::Host);
    }
    if port == 0 {
        return Err(RequestError::Port);
    }
    if user.trim().is_empty() || user.chars().any(char::is_control) {
        return Err(RequestError::User);
    }
    Ok(host.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn password() -> Credentials {
        Credentials::Password("hunter2".into())
    }

    #[test]
    fn cleans_the_host() {
        for (input, host) in [
            (" example.org ", "example.org"),
            ("[::1]", "::1"),
            ("::1", "::1"),
            ("192.0.2.1", "192.0.2.1"),
        ] {
            let request = ConnectRequest::new(input, 22, "me", password()).unwrap();
            assert_eq!(request.host(), host);
        }
    }

    #[test]
    fn rejects_unusable_details() {
        let error = |host, port, user| {
            ConnectRequest::new(host, port, user, password())
                .map(|_| ())
                .unwrap_err()
        };
        for host in ["", "  ", "[]", "a b", "a\nb"] {
            assert_eq!(error(host, 22, "me"), RequestError::Host, "{host:?}");
        }
        assert_eq!(error("host", 0, "me"), RequestError::Port);
        for user in ["", " ", "a\0b"] {
            assert_eq!(error("host", 22, user), RequestError::User, "{user:?}");
        }
        let no_file = Credentials::PrivateKey {
            path: PathBuf::new(),
            passphrase: None,
        };
        assert_eq!(
            ConnectRequest::new("host", 22, "me", no_file).unwrap_err(),
            RequestError::KeyFile
        );
    }

    #[test]
    fn debug_output_hides_secrets() {
        let key = Credentials::PrivateKey {
            path: "id_ed25519".into(),
            passphrase: Some("hunter2".into()),
        };
        for credentials in [password(), key] {
            let request = ConnectRequest::new("host", 22, "me", credentials).unwrap();
            let text = format!("{request:?}");
            assert!(!text.contains("hunter2"), "{text}");
        }
    }
}
