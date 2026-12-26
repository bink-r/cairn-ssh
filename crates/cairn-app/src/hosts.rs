//! The saved hosts: loading and changing `hosts.toml`.
//!
//! Nothing here depends on the UI. The file is written only for an explicit
//! choice of the user, and never while it cannot be read.

use std::path::Path;

use cairn_core::hosts::{HostDetails, HostId, HostProfile, HostStore};
use cairn_core::secrets::SecretId;

use crate::errors::sentence;

const HOSTS_FILE: &str = "hosts.toml";

/// The saved hosts as last read, and why they cannot be changed, if so.
pub struct Hosts {
    store: HostStore,
    list: Vec<HostProfile>,
    problem: Option<String>,
}

impl Hosts {
    /// Reads the hosts in `config_dir`. Nothing is written.
    pub fn load(config_dir: &Path) -> Self {
        let mut hosts = Self {
            store: HostStore::new(config_dir.join(HOSTS_FILE)),
            list: Vec::new(),
            problem: None,
        };
        hosts.reload();
        hosts
    }

    /// Reads the file again. If that fails, the hosts read before are kept and
    /// nothing is changed until it works.
    pub fn reload(&mut self) {
        match self.store.load() {
            Ok(list) => {
                self.list = list;
                self.problem = None;
            }
            Err(error) => self.problem = Some(format!("{}.", sentence(&error))),
        }
    }

    /// The hosts in the order of the file.
    pub fn list(&self) -> &[HostProfile] {
        &self.list
    }

    /// The host with this id.
    pub fn get(&self, id: &HostId) -> Option<&HostProfile> {
        self.list.iter().find(|host| host.id() == id)
    }

    /// Why the file cannot be used, if it cannot.
    pub fn problem(&self) -> Option<&str> {
        self.problem.as_deref()
    }

    /// Saves a new host.
    pub fn add(&mut self, details: HostDetails) -> Result<HostProfile, String> {
        self.writable()?;
        let result = self.store.add(details);
        self.reload();
        result.map_err(|error| format!("{}.", sentence(&error)))
    }

    /// Changes a saved host. Also returns the secrets that it no longer uses,
    /// which should be deleted.
    pub fn update(
        &mut self,
        id: &HostId,
        details: HostDetails,
    ) -> Result<(HostProfile, Vec<SecretId>), String> {
        // Read first: another copy of Cairn may have changed the host, and the
        // secrets of what is in the file now are the ones to delete.
        self.reload();
        self.writable()?;
        let old = self.get(id).cloned();
        let result = self.store.update(id, details);
        self.reload();
        let new = result.map_err(|error| format!("{}.", sentence(&error)))?;
        let orphaned = old.map_or_else(Vec::new, |old| SecretId::orphaned(&old, Some(&new)));
        Ok((new, orphaned))
    }

    /// Removes a saved host. Returns the secrets that should be deleted.
    pub fn remove(&mut self, id: &HostId) -> Result<Vec<SecretId>, String> {
        self.reload();
        self.writable()?;
        let old = self.get(id).cloned();
        let result = self.store.remove(id);
        self.reload();
        result.map_err(|error| format!("{}.", sentence(&error)))?;
        Ok(old.map_or_else(Vec::new, |old| SecretId::orphaned(&old, None)))
    }

    fn writable(&self) -> Result<(), String> {
        match &self.problem {
            Some(problem) => Err(problem.clone()),
            None => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use cairn_core::hosts::HostLogin;

    use super::*;

    fn details(host: &str) -> HostDetails {
        HostDetails::new("", host, 22, "me", HostLogin::Password).unwrap()
    }

    #[test]
    fn loading_writes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let hosts = Hosts::load(dir.path());

        assert!(hosts.list().is_empty());
        assert_eq!(hosts.problem(), None);
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
    }

    #[test]
    fn changes_report_the_secrets_that_are_no_longer_used() {
        let dir = tempfile::tempdir().unwrap();
        let mut hosts = Hosts::load(dir.path());
        let first = hosts.add(details("a.example")).unwrap();

        let (same, orphaned) = hosts.update(first.id(), details("a.example")).unwrap();
        assert!(!orphaned.contains(&SecretId::of(&same)));

        let (moved, orphaned) = hosts.update(first.id(), details("b.example")).unwrap();
        assert!(orphaned.contains(&SecretId::of(&same)));
        assert!(!orphaned.contains(&SecretId::of(&moved)));

        let orphaned = hosts.remove(moved.id()).unwrap();
        assert!(orphaned.contains(&SecretId::of(&moved)));
        assert!(hosts.list().is_empty());
    }

    #[test]
    fn a_broken_file_is_never_written() {
        let dir = tempfile::tempdir().unwrap();
        let mut hosts = Hosts::load(dir.path());
        let first = hosts.add(details("a.example")).unwrap();
        let path = dir.path().join(HOSTS_FILE);
        std::fs::write(&path, "schema = [").unwrap();

        // The file broke after it was read.
        assert!(hosts.remove(first.id()).is_err());
        assert!(hosts.update(first.id(), details("b.example")).is_err());
        assert!(hosts.add(details("c.example")).is_err());
        assert!(hosts.problem().is_some());
        assert_eq!(hosts.list().len(), 1);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "schema = [");

        std::fs::write(&path, "schema = 1\n").unwrap();
        hosts.reload();
        assert_eq!(hosts.problem(), None);
        assert!(hosts.add(details("c.example")).is_ok());
    }
}
