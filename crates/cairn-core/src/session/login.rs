//! Logging in, with secrets from the keychain or from the user.

use std::path::PathBuf;

use secrecy::SecretString;

use super::{AskReason, SecretQuestion, Shared};
use crate::hosts::HostLogin;
use crate::secrets::{SecretError, SecretId, SecretKind, Vault};
use crate::ssh::{ConnectError, Connection, Credentials, Login, load_key};

/// Credentials after everything that needs no server and no secret.
pub(super) enum Prepared {
    /// Nothing is missing.
    Ready(Login),
    /// The password of a saved host is needed.
    Password(SecretId),
    /// The key file of a saved host is encrypted.
    EncryptedKey { path: PathBuf, id: SecretId },
}

impl Prepared {
    /// Reads the key file, if there is one, so that a wrong path shows before
    /// anything is contacted.
    pub(super) async fn new(credentials: Credentials) -> Result<Self, ConnectError> {
        match credentials {
            Credentials::Password(password) => Ok(Self::Ready(Login::Password(password))),
            Credentials::PrivateKey { path, passphrase } => load_key(path, passphrase)
                .await
                .map(Login::Key)
                .map(Self::Ready),
            Credentials::Saved(profile) => {
                let id = SecretId::of(&profile);
                match profile.details().login() {
                    HostLogin::Password => Ok(Self::Password(id)),
                    HostLogin::Key { path } => match load_key(path.clone(), None).await {
                        Ok(key) => Ok(Self::Ready(Login::Key(key))),
                        Err(ConnectError::PassphraseRequired { path }) => {
                            Ok(Self::EncryptedKey { path, id })
                        }
                        Err(error) => Err(error),
                    },
                }
            }
        }
    }

    /// Logs in. Secrets are fetched only now, after the host key was accepted,
    /// and asked for again as long as they are wrong.
    pub(super) async fn log_in(
        self,
        shared: &Shared,
        vault: &Vault,
        connection: &mut Connection,
        user: &str,
    ) -> Result<(), ConnectError> {
        let Some(offered) = connection.offered(user).await? else {
            return Ok(());
        };
        match self {
            Self::Ready(login) => connection.log_in(user, &offered, &login).await,
            Self::Password(id) => {
                offered.password()?;
                let mut secrets = Secrets::new(shared, vault, id, None);
                loop {
                    let login = Login::Password(secrets.next(connection).await?);
                    match connection.log_in(user, &offered, &login).await {
                        Err(ConnectError::PasswordRejected) => secrets.rejected(),
                        Err(error) => return Err(error),
                        Ok(()) => {
                            secrets.accepted().await;
                            return Ok(());
                        }
                    }
                }
            }
            Self::EncryptedKey { path, id } => {
                offered.key()?;
                let mut secrets = Secrets::new(shared, vault, id, Some(path.clone()));
                let key = loop {
                    let passphrase = secrets.next(connection).await?;
                    match load_key(path.clone(), Some(passphrase)).await {
                        Ok(key) => break key,
                        Err(
                            ConnectError::WrongPassphrase { .. }
                            | ConnectError::PassphraseRequired { .. },
                        ) => secrets.rejected(),
                        Err(error) => return Err(error),
                    }
                };
                connection.log_in(user, &offered, &Login::Key(key)).await?;
                secrets.accepted().await;
                Ok(())
            }
        }
    }
}

/// Finds the secret for one login: first in the keychain, then by asking.
struct Secrets<'a> {
    shared: &'a Shared,
    vault: &'a Vault,
    id: SecretId,
    key_file: Option<PathBuf>,
    looked_up: bool,
    was_saved: bool,
    was_rejected: bool,
    unavailable: Option<SecretError>,
    /// What the user has just entered and wants to save.
    to_save: Option<SecretString>,
}

impl<'a> Secrets<'a> {
    fn new(shared: &'a Shared, vault: &'a Vault, id: SecretId, key_file: Option<PathBuf>) -> Self {
        Self {
            shared,
            vault,
            id,
            key_file,
            looked_up: false,
            was_saved: false,
            was_rejected: false,
            unavailable: None,
            to_save: None,
        }
    }

    /// The next secret to try.
    async fn next(&mut self, connection: &Connection) -> Result<SecretString, ConnectError> {
        if !self.looked_up {
            self.looked_up = true;
            match self.vault.read(&self.id).await {
                Ok(Some(secret)) => {
                    self.was_saved = true;
                    return Ok(secret);
                }
                Ok(None) => {}
                Err(error) => self.unavailable = Some(error),
            }
        }

        let question = SecretQuestion::new(
            self.id.kind(),
            match self.id.kind() {
                SecretKind::Password => None,
                SecretKind::Passphrase => self.key_file.clone(),
            },
            if self.was_rejected {
                AskReason::Rejected
            } else {
                AskReason::NotSaved
            },
            self.was_saved,
            self.unavailable.clone(),
        );
        let answer = tokio::select! {
            answer = self.shared.ask_secret(question) => answer,
            () = connection.closed() => return Err(ConnectError::ClosedByServer),
        };
        let (secret, save) = answer.ok_or(ConnectError::LoginCanceled)?;
        self.to_save = (save && self.unavailable.is_none()).then(|| secret.clone());
        Ok(secret)
    }

    /// The last secret was wrong. It is not saved, and a saved one stays until a
    /// better one takes its place.
    fn rejected(&mut self) {
        self.was_rejected = true;
        self.to_save = None;
    }

    /// The login succeeded, so the secret is right.
    async fn accepted(self) {
        if let Some(secret) = self.to_save
            && let Err(problem) = self.vault.write(&self.id, secret).await
        {
            // The user is logged in; only saving did not work.
            self.shared.report_save_problem(problem);
        }
    }
}
