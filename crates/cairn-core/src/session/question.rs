//! What a session may ask the user.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::known_hosts::{Doubt, KnownHostsError};
use crate::secrets::{SecretError, SecretKind};
use crate::ssh::HostKey;

/// How far the user trusts a host key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Trust {
    /// For this connection only.
    Once,
    /// From now on. It is saved, in place of any other key of this server.
    Save,
}

/// A host key that the user has to decide about.
#[derive(Debug, Clone)]
pub struct HostKeyQuestion {
    key: HostKey,
    doubt: Doubt,
    problem: Option<Arc<KnownHostsError>>,
}

impl HostKeyQuestion {
    /// Describes a question. A session makes its own; this one can only be shown,
    /// for example in a test of a front end.
    pub fn new(key: HostKey, doubt: Doubt, problem: Option<Arc<KnownHostsError>>) -> Self {
        Self {
            key,
            doubt,
            problem,
        }
    }

    /// The key the server presents.
    pub fn key(&self) -> &HostKey {
        &self.key
    }

    /// Why this is a question. [`Doubt::is_change`] tells a changed key from a
    /// new server.
    pub fn doubt(&self) -> &Doubt {
        &self.doubt
    }

    /// Why the last answer could not be saved, if that is why the question is
    /// asked again.
    pub fn problem(&self) -> Option<&KnownHostsError> {
        self.problem.as_deref()
    }

    /// Whether the user can answer with `trust`. A changed key cannot be trusted
    /// just once, and only be saved if the old one can be replaced.
    pub fn allows(&self, trust: Trust) -> bool {
        match trust {
            Trust::Once => !self.doubt.is_change(),
            Trust::Save => self.doubt.is_replaceable(),
        }
    }

    /// Whether both ask the same thing.
    pub(super) fn is_same(&self, other: &HostKeyQuestion) -> bool {
        self.key == other.key && self.doubt == other.doubt
    }
}

/// The same question asked again after a failed save is another one.
impl PartialEq for HostKeyQuestion {
    fn eq(&self, other: &Self) -> bool {
        let same_problem = match (&self.problem, &other.problem) {
            (None, None) => true,
            (Some(own), Some(other)) => Arc::ptr_eq(own, other),
            _ => false,
        };
        same_problem && self.is_same(other)
    }
}

/// Why the user is asked for a password or passphrase.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AskReason {
    /// None is saved for this host.
    NotSaved,
    /// The last one was wrong, whether it was saved or entered.
    Rejected,
}

/// A password or passphrase that is needed to log in to a saved host.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SecretQuestion {
    kind: SecretKind,
    key_file: Option<PathBuf>,
    reason: AskReason,
    was_saved: bool,
    unavailable: Option<SecretError>,
}

impl SecretQuestion {
    /// Describes a question. A session makes its own; this one can only be shown,
    /// for example in a test of a front end.
    pub fn new(
        kind: SecretKind,
        key_file: Option<PathBuf>,
        reason: AskReason,
        was_saved: bool,
        unavailable: Option<SecretError>,
    ) -> Self {
        Self {
            kind,
            key_file,
            reason,
            was_saved,
            unavailable,
        }
    }

    /// Whether a password or a passphrase is needed.
    pub fn kind(&self) -> SecretKind {
        self.kind
    }

    /// The key file that the passphrase is for.
    pub fn key_file(&self) -> Option<&Path> {
        self.key_file.as_deref()
    }

    /// Why this is asked.
    pub fn reason(&self) -> &AskReason {
        &self.reason
    }

    /// Whether the user has saved one before, and so probably wants to save this
    /// one as well.
    pub fn was_saved(&self) -> bool {
        self.was_saved
    }

    /// Why nothing can be saved, if that is so.
    pub fn unavailable(&self) -> Option<&SecretError> {
        self.unavailable.as_ref()
    }
}
