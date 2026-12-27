//! Keeps the commands of all servers, in memory and on disk.

use std::collections::HashMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use secrecy::zeroize::Zeroizing;
use tokio::sync::Mutex as AsyncMutex;
use tokio::task::spawn_blocking;

use super::file::{self, FileKey};
use super::{Change, CommandOptions, CommandsError, HostCommands, Known};
use crate::files::{FileLock, LockError, Replacement};
use crate::hosts::HostId;
use crate::secrets::{SecretId, Vault};

const EXTENSION: &str = "commands";

/// How long another copy of Cairn may keep a file to itself.
const LOCK_TIMEOUT: Duration = Duration::from_secs(1);

/// A file that is larger was not written by Cairn.
const MAX_FILE_BYTES: u64 = 32 * 1024 * 1024;

/// The commands of all servers.
pub(crate) struct Commands {
    /// Where the files are. `None` keeps everything in memory.
    dir: Option<PathBuf>,
    vault: Arc<Vault>,
    options: Mutex<CommandOptions>,
    hosts: Mutex<HashMap<HostId, Arc<HostCommands>>>,
    /// The key, once it was needed. Whoever reads, writes, or deletes files holds
    /// this, so that these never cross each other.
    disk: AsyncMutex<Option<FileKey>>,
    problem: Mutex<Option<Arc<CommandsError>>>,
}

impl Commands {
    pub(crate) fn new(dir: Option<PathBuf>, vault: Arc<Vault>) -> Self {
        Self {
            dir,
            vault,
            options: Mutex::default(),
            hosts: Mutex::default(),
            disk: AsyncMutex::default(),
            problem: Mutex::default(),
        }
    }

    pub(crate) fn options(&self) -> CommandOptions {
        *lock(&self.options)
    }

    pub(crate) fn set_options(&self, options: CommandOptions) {
        *lock(&self.options) = options;
    }

    /// Why commands are not kept after Cairn closes, if they are not.
    pub(crate) fn problem(&self) -> Option<Arc<CommandsError>> {
        lock(&self.problem).clone()
    }

    /// The commands of a server, and whether they were not used before, in which
    /// case [`Commands::load`] has to be called.
    pub(crate) fn of(&self, host: Option<&HostId>) -> (Arc<HostCommands>, bool) {
        let Some(host) = host else {
            return (Arc::new(HostCommands::new(None)), false);
        };
        let mut hosts = lock(&self.hosts);
        if let Some(known) = hosts.get(host) {
            return (Arc::clone(known), false);
        }
        let new = Arc::new(HostCommands::new(Some(host.clone())));
        hosts.insert(host.clone(), Arc::clone(&new));
        (new, true)
    }

    fn path(&self, host: &HostId) -> Option<PathBuf> {
        // An id has only digits and letters.
        Some(self.dir.as_ref()?.join(format!("{host}.{EXTENSION}")))
    }

    /// Adds what is on disk to what is known.
    pub(crate) async fn load(&self, host: &HostCommands) {
        let (Some(id), Some(path)) = (&host.id, host.id.as_ref().and_then(|id| self.path(id)))
        else {
            return;
        };
        let mut key = self.disk.lock().await;
        if !path.is_file() {
            // Without commands nobody needs the keychain.
            return;
        }
        let forgotten = host.known().forgotten;
        let result = match self.key(&mut key, false).await {
            Ok(Some(key)) => {
                let id = id.clone();
                blocking(move || read_clean(&path, &id, &key)).await
            }
            // The key is gone, so nobody can ever read this file.
            Ok(None) => Err(CommandsError::Damaged),
            Err(error) => Err(error),
        };
        if let Some(Some(on_disk)) = self.report(result) {
            replace(host, forgotten, on_disk, 0);
        }
    }

    /// Writes what has changed. It may be called at any time.
    pub(crate) async fn save(&self, host: &HostCommands) {
        let (Some(id), Some(path)) = (&host.id, host.id.as_ref().and_then(|id| self.path(id)))
        else {
            return;
        };
        let mut key = self.disk.lock().await;
        let (changes, forgotten) = {
            let known = host.known();
            (known.changes.clone(), known.forgotten)
        };
        if changes.is_empty() {
            return;
        }
        let result = match self.key(&mut key, true).await {
            Ok(Some(key)) => {
                let (id, changes) = (id.clone(), changes.clone());
                blocking(move || merge(&path, &id, &key, &changes)).await
            }
            Ok(None) => return,
            Err(error) => Err(error),
        };
        if let Some(on_disk) = self.report(result) {
            replace(host, forgotten, on_disk, changes.len());
        }
    }

    /// Whether something would be lost if Cairn closed now.
    pub(crate) fn has_changes(&self) -> bool {
        let mut hosts = lock(&self.hosts);
        hosts
            .values_mut()
            .any(|host| !host.known().changes.is_empty())
    }

    /// Writes everything that has changed, before Cairn closes.
    pub(crate) async fn save_all(&self) {
        let hosts: Vec<_> = lock(&self.hosts).values().cloned().collect();
        for host in hosts {
            self.save(&host).await;
        }
    }

    /// Forgets the commands of one server at once. [`Commands::delete`] does the
    /// same on disk.
    pub(crate) fn forget(&self, host: &HostId) {
        if let Some(known) = lock(&self.hosts).get(host) {
            known.forget();
        }
    }

    /// Deletes the file of a server.
    pub(crate) async fn delete(&self, host: &HostId) {
        let Some(path) = self.path(host) else {
            return;
        };
        let _disk = self.disk.lock().await;
        self.report(blocking(move || remove(&path)).await);
    }

    /// Forgets the commands of all servers at once. [`Commands::delete_all`] does
    /// the same on disk.
    pub(crate) fn forget_all(&self) {
        for host in lock(&self.hosts).values() {
            host.forget();
        }
    }

    /// Deletes all files, and their key.
    pub(crate) async fn delete_all(&self) {
        let Some(dir) = self.dir.clone() else {
            return;
        };
        let mut key = self.disk.lock().await;
        let result = blocking(move || remove_all(&dir)).await;
        if self.report(result).is_some() {
            // Anything that is left somewhere, such as in a backup, is useless
            // without it.
            *key = None;
            let deleted = self.vault.delete(&SecretId::of_commands()).await;
            self.report(deleted.map_err(CommandsError::Key));
        }
    }

    /// The key, from memory or from the keychain. With `create`, a new one is made
    /// if there is none.
    async fn key(
        &self,
        known: &mut Option<FileKey>,
        create: bool,
    ) -> Result<Option<FileKey>, CommandsError> {
        if let Some(key) = known {
            return Ok(Some(key.clone()));
        }
        let id = SecretId::of_commands();
        let saved = self.vault.read(&id).await.map_err(CommandsError::Key)?;
        let key = match saved.and_then(FileKey::from_text) {
            Some(key) => key,
            None if create => {
                let key = FileKey::random()?;
                let text = key.text().clone();
                self.vault
                    .write(&id, text)
                    .await
                    .map_err(CommandsError::Key)?;
                key
            }
            None => return Ok(None),
        };
        *known = Some(key.clone());
        Ok(Some(key))
    }

    /// Notes how it went, for the settings screen.
    fn report<T>(&self, result: Result<T, CommandsError>) -> Option<T> {
        match result {
            Ok(value) => {
                *lock(&self.problem) = None;
                Some(value)
            }
            Err(error) => {
                *lock(&self.problem) = Some(Arc::new(error));
                None
            }
        }
    }
}

/// Puts what is on disk in place of what is known, and does the newer changes again.
/// The first `written` changes are on disk.
pub(super) fn replace(host: &HostCommands, forgotten: u64, on_disk: Known, written: usize) {
    let mut known = host.known();
    if known.forgotten != forgotten {
        return;
    }
    let written = written.min(known.changes.len());
    let newer = known.changes.split_off(written);
    *known = Known {
        forgotten,
        ..on_disk
    };
    for change in newer {
        known.apply(&change);
        known.changes.push(change);
    }
}

async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, CommandsError> + Send + 'static,
) -> Result<T, CommandsError> {
    spawn_blocking(work)
        .await
        .unwrap_or_else(|error| Err(CommandsError::Write(io::Error::other(error.to_string()))))
}

/// Reads the file, and writes it again without what may not be remembered. A newer
/// version of Cairn recognizes more secrets than the one that wrote it.
fn read_clean(path: &Path, host: &HostId, key: &FileKey) -> Result<Option<Known>, CommandsError> {
    match read(path, host, key)? {
        Some((_, true)) => merge(path, host, key, &[]).map(Some),
        Some((known, false)) => Ok(Some(known)),
        None => Ok(None),
    }
}

/// What is in the file, and whether something in it may not be remembered.
fn read(path: &Path, host: &HostId, key: &FileKey) -> Result<Option<(Known, bool)>, CommandsError> {
    let file = match fs::metadata(path) {
        Ok(data) if data.len() > MAX_FILE_BYTES => return Err(CommandsError::Damaged),
        _ => match fs::read(path) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(CommandsError::Read(error)),
        },
    };
    let text = file::open(key, host.as_str(), &file)?;
    let mut known = Known::default();
    let mut has_refused = false;
    for line in text.lines() {
        if let Some(command) = line.strip_prefix("c ") {
            has_refused |= !known.apply(&Change::Add(command.to_owned()));
        } else if let Some(name) = line.strip_prefix("n ") {
            known.apply(&Change::Learn(name.to_owned()));
        }
    }
    Ok(Some((known, has_refused)))
}

/// Makes `changes` in the file. Another copy of Cairn may have changed it too.
fn merge(
    path: &Path,
    host: &HostId,
    key: &FileKey,
    changes: &[Change],
) -> Result<Known, CommandsError> {
    let _lock = lock_file(path)?;
    let mut known = match read(path, host, key) {
        Ok(found) => found.map(|(known, _)| known).unwrap_or_default(),
        // Nobody can read it any more, so nothing is lost.
        Err(CommandsError::Damaged) => Known::default(),
        Err(error) => return Err(error),
    };
    for change in changes {
        known.apply(change);
    }
    let mut text = Zeroizing::new(String::new());
    for command in known.history.iter() {
        text.push_str("c ");
        text.push_str(command);
        text.push('\n');
    }
    for name in &known.learned {
        text.push_str("n ");
        text.push_str(name);
        text.push('\n');
    }
    let sealed = file::seal(key, host.as_str(), &text)?;
    Replacement::prepare(path, &sealed)
        .and_then(Replacement::commit)
        .map_err(CommandsError::Write)?;
    Ok(known)
}

fn lock_file(path: &Path) -> Result<FileLock, CommandsError> {
    FileLock::acquire(path, LOCK_TIMEOUT).map_err(|error| {
        CommandsError::Write(match error {
            LockError::Busy => io::Error::other("another copy of Cairn is using them"),
            LockError::Io(source) => source,
        })
    })
}

fn remove(path: &Path) -> Result<(), CommandsError> {
    match fs::remove_file(path) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(CommandsError::Write(error)),
        _ => Ok(()),
    }
}

fn remove_all(dir: &Path) -> Result<(), CommandsError> {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(CommandsError::Write(error)),
    };
    for entry in entries {
        let path = entry.map_err(CommandsError::Write)?.path();
        // The files for the locks stay, because another copy of Cairn may hold one.
        if path.extension().is_some_and(|end| end == EXTENSION) {
            remove(&path)?;
        }
    }
    Ok(())
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}
