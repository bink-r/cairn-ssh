//! Replacing files safely.
//!
//! The new contents are written to a temporary file next to the target and then
//! renamed over it, so the target is never seen half written.

use std::fs::{self, File, OpenOptions, TryLockError};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process;
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread::sleep;
use std::time::{Duration, Instant};

/// How much of the target's name goes into a temporary name, in bytes. This
/// leaves room for the rest within the 255 character limit of a file name.
const NAME_LIMIT: usize = 100;

/// New contents for a file, complete on disk next to it but not yet in its
/// place. Dropping it without a successful commit removes the temporary file.
#[derive(Debug)]
pub(crate) struct Replacement {
    temporary: PathBuf,
    target: PathBuf,
    committed: bool,
}

impl Replacement {
    /// Creates missing parent directories, writes `contents` to a new temporary
    /// file in the same directory, syncs and closes it.
    pub(crate) fn prepare(target: &Path, contents: &[u8]) -> io::Result<Self> {
        let directory = target.parent().unwrap_or(Path::new(""));
        fs::create_dir_all(directory)?;
        let (temporary, mut file) = create_temporary(directory, target)?;
        // From here on, dropping this removes the temporary file.
        let replacement = Self {
            temporary,
            target: target.to_path_buf(),
            committed: false,
        };

        let written = file.write_all(contents).and_then(|()| file.sync_all());
        // Windows cannot remove an open file, so close it before any cleanup.
        drop(file);
        written?;
        Ok(replacement)
    }

    /// Puts the contents in place of the target in one step.
    pub(crate) fn commit(mut self) -> io::Result<()> {
        fs::rename(&self.temporary, &self.target)?;
        self.committed = true;
        Ok(())
    }
}

impl Drop for Replacement {
    fn drop(&mut self) {
        if !self.committed {
            // Whatever made the caller give up matters more than a failed
            // cleanup.
            let _ = fs::remove_file(&self.temporary);
        }
    }
}

/// How often a lock that is taken is tried again.
const LOCK_RETRY: Duration = Duration::from_millis(20);

/// The right to change a file, held by one copy of Cairn at a time. It is a lock
/// on a file with `.lock` added to the name, which stays behind. The operating
/// system releases the lock when this is dropped, also after a crash.
#[derive(Debug)]
pub(crate) struct FileLock {
    _file: File,
}

/// Why a [`FileLock`] could not be taken.
#[derive(Debug)]
pub(crate) enum LockError {
    /// Someone else has it and does not let go.
    Busy,
    /// The file for the lock could not be made.
    Io(io::Error),
}

impl FileLock {
    /// Waits up to `timeout` for the lock of `target`. Creates missing parent
    /// directories.
    pub(crate) fn acquire(target: &Path, timeout: Duration) -> Result<Self, LockError> {
        let mut path = target.to_path_buf().into_os_string();
        path.push(".lock");
        let path = PathBuf::from(path);
        if let Some(directory) = path.parent() {
            fs::create_dir_all(directory).map_err(LockError::Io)?;
        }
        let file = OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(&path)
            .map_err(LockError::Io)?;

        let started = Instant::now();
        loop {
            match file.try_lock() {
                Ok(()) => return Ok(Self { _file: file }),
                Err(TryLockError::WouldBlock) if started.elapsed() < timeout => sleep(LOCK_RETRY),
                Err(TryLockError::WouldBlock) => return Err(LockError::Busy),
                Err(TryLockError::Error(source)) => return Err(LockError::Io(source)),
            }
        }
    }
}

/// Creates the file at `path`, or returns `None` if the name is taken.
pub(crate) fn create_new(path: &Path) -> io::Result<Option<File>> {
    match OpenOptions::new().write(true).create_new(true).open(path) {
        Ok(file) => Ok(Some(file)),
        // Windows reports a directory of that name as access denied.
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists || path.is_dir() => Ok(None),
        Err(error) => Err(error),
    }
}

/// Creates a new, empty temporary file for `target` in `directory`.
pub(crate) fn create_temporary(directory: &Path, target: &Path) -> io::Result<(PathBuf, File)> {
    static COUNTER: AtomicU64 = AtomicU64::new(0);

    let name = target.file_name().unwrap_or_default().to_string_lossy();
    let mut end = name.len().min(NAME_LIMIT);
    while !name.is_char_boundary(end) {
        end -= 1;
    }
    let name = &name[..end];

    loop {
        // The process id separates running processes, the counter separates
        // saves within one. A leftover with the same name is skipped.
        let number = COUNTER.fetch_add(1, Ordering::Relaxed);
        let path = directory.join(format!(".{name}-{}-{number}.tmp", process::id()));
        if let Some(file) = create_new(&path)? {
            return Ok((path, file));
        }
    }
}

#[cfg(test)]
mod tests {
    use std::thread;

    use super::*;

    fn names(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }

    fn replace(target: &Path, contents: &[u8]) -> io::Result<()> {
        Replacement::prepare(target, contents)?.commit()
    }

    #[test]
    fn creates_directories() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("a").join("b").join("file");
        replace(&target, b"new").unwrap();
        assert_eq!(fs::read(target).unwrap(), b"new");
    }

    #[test]
    fn replaces_the_target_only_on_commit() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("file");
        fs::write(&target, "old").unwrap();

        let replacement = Replacement::prepare(&target, b"new").unwrap();
        assert_eq!(fs::read(&target).unwrap(), b"old");
        assert_eq!(fs::read(&replacement.temporary).unwrap(), b"new");

        replacement.commit().unwrap();
        assert_eq!(fs::read(&target).unwrap(), b"new");
        assert_eq!(names(dir.path()), ["file"]);
    }

    #[test]
    fn dropping_removes_the_temporary_file() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("file");
        fs::write(&target, "old").unwrap();

        drop(Replacement::prepare(&target, b"new").unwrap());
        assert_eq!(fs::read(&target).unwrap(), b"old");
        assert_eq!(names(dir.path()), ["file"]);
    }

    #[test]
    fn a_failed_commit_leaves_the_target_and_no_temporary_file() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("file");
        fs::create_dir(&target).unwrap();

        assert!(replace(&target, b"new").is_err());
        assert!(target.is_dir());
        assert_eq!(names(dir.path()), ["file"]);
    }

    #[test]
    fn temporary_names_are_unique_and_follow_the_target() {
        let dir = tempfile::tempdir().unwrap();
        let prepare = |name: &str| Replacement::prepare(&dir.path().join(name), b"").unwrap();
        let pending = [prepare("one"), prepare("one"), prepare("two")];

        let names = names(dir.path());
        assert_eq!(names.len(), pending.len());
        let prefix = format!(".one-{}-", process::id());
        assert_eq!(names.iter().filter(|n| n.starts_with(&prefix)).count(), 2);
    }

    #[test]
    fn replaces_a_target_with_a_very_long_name() {
        let dir = tempfile::tempdir().unwrap();
        // Two bytes each, so that shortening has to respect character borders.
        for name in ["s".repeat(253), format!("s{}", "é".repeat(120))] {
            let target = dir.path().join(name);
            replace(&target, b"new").unwrap();
            assert_eq!(fs::read(target).unwrap(), b"new");
        }
        assert_eq!(names(dir.path()).len(), 2);
    }

    #[test]
    fn concurrent_replacements_leave_one_complete_version() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("file");
        let versions: Vec<Vec<u8>> = (b'a'..=b'h').map(|byte| vec![byte; 64 * 1024]).collect();

        thread::scope(|scope| {
            for version in &versions {
                let target = &target;
                scope.spawn(move || {
                    for _ in 0..20 {
                        replace(target, version).unwrap();
                    }
                });
            }
        });

        assert!(versions.contains(&fs::read(&target).unwrap()));
        assert_eq!(names(dir.path()), ["file"]);
    }
}
