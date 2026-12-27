//! Copying one file.
//!
//! Data goes to a temporary file next to the target, which only gets its real name
//! once it is complete. So there is never half a file under the real name.

use std::collections::VecDeque;
use std::fs::{self, File};
use std::hash::{BuildHasher, RandomState};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use russh_sftp::client::error::Error as ProtocolError;
use russh_sftp::protocol::{FileAttributes, StatusCode};
use tokio::task::spawn_blocking;
use tokio::time::{Instant, timeout};

use super::client::{CHUNK_BYTES, Client, OpenHandle};
use super::pace::Pace;
use super::{RemoteName, RemotePath, SftpError};
use crate::files::{create_new, create_temporary};

/// How much is read from or written to the local disk at once.
const BLOCK_BYTES: usize = 256 * 1024;
/// How long removing a temporary file on the server may take.
const CLEANUP_TIMEOUT: Duration = Duration::from_secs(5);

/// Whether a file got its real name.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Placed {
    Yes,
    /// Something has the name already, and nothing was changed.
    Taken,
}

/// Whether a file that takes the place of another still belongs to the same.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Kept {
    All,
    /// Another user owns it, and maybe another group.
    NotOwner,
    /// Only the group is another one.
    NotGroup,
}

/// Told about every number of bytes that has been copied.
pub(super) type Report<'a> = &'a (dyn Fn(u64) + Send + Sync);

/// Runs something that waits for the local disk.
async fn on_disk<T: Send + 'static>(
    path: &Path,
    work: impl FnOnce() -> io::Result<T> + Send + 'static,
) -> Result<T, SftpError> {
    spawn_blocking(work)
        .await
        .unwrap_or_else(|error| Err(io::Error::other(error)))
        .map_err(|error| SftpError::local(path, error))
}

/// A file on this computer that is not complete, or has no real name yet. It is
/// removed when dropped.
#[derive(Debug)]
pub(super) struct LocalPart {
    temporary: PathBuf,
    file: Option<File>,
    target: PathBuf,
}

impl LocalPart {
    async fn create(target: &Path) -> Result<Self, SftpError> {
        let target = target.to_owned();
        on_disk(&target.clone(), move || {
            let folder = target.parent().unwrap_or(Path::new(""));
            let (temporary, file) = create_temporary(folder, &target)?;
            Ok(Self {
                temporary,
                file: Some(file),
                target,
            })
        })
        .await
    }

    async fn write(mut self, data: Vec<u8>) -> Result<Self, SftpError> {
        on_disk(&self.target.clone(), move || {
            if let Some(file) = &mut self.file {
                file.write_all(&data)?;
            }
            Ok(self)
        })
        .await
    }

    /// Gives the file its real name. With `replace`, a file that has it is gone
    /// afterwards. Returns the part if the name is taken.
    pub(super) async fn place(
        mut self,
        target: &Path,
        replace: bool,
    ) -> Result<(Placed, Option<Self>), SftpError> {
        let target = target.to_owned();
        on_disk(&target.clone(), move || {
            if let Some(file) = self.file.take() {
                // Windows cannot rename an open file.
                file.sync_all()?;
            }
            // Takes the name first, so that a file that appears just now is not
            // replaced.
            if !replace && create_new(&target)?.is_none() {
                return Ok((Placed::Taken, Some(self)));
            }
            fs::rename(&self.temporary, &target).inspect_err(|_| {
                if !replace {
                    let _ = fs::remove_file(&target);
                }
            })?;
            // Nothing is left to remove.
            drop(std::mem::take(&mut self.temporary));
            Ok((Placed::Yes, None))
        })
        .await
    }
}

impl Drop for LocalPart {
    fn drop(&mut self) {
        // Windows cannot remove an open file.
        drop(self.file.take());
        if !self.temporary.as_os_str().is_empty() {
            let _ = fs::remove_file(&self.temporary);
        }
    }
}

/// Copies a file from the server into a temporary file next to `target`.
pub(super) async fn download(
    client: &Client,
    path: &RemotePath,
    target: &Path,
    report: Report<'_>,
) -> Result<LocalPart, SftpError> {
    let failed = |error| SftpError::about(path, error);
    let (handle, announced) = client.read(path).await?;
    let announced = announced.unwrap_or(0);
    let mut part = LocalPart::create(target).await?;

    let mut pace = Pace::new();
    let mut under_way = VecDeque::new();
    let mut asked_bytes = 0;
    let mut next = 0;
    let mut block = Vec::with_capacity(BLOCK_BYTES);
    let ask = |offset: u64, length: u32| {
        (
            offset,
            length,
            Instant::now(),
            handle.read_at(offset, length),
        )
    };
    let end = loop {
        // Past the announced end, one request at a time finds the real one.
        while under_way.is_empty()
            || (next < announced && asked_bytes + u64::from(CHUNK_BYTES) <= pace.allowed())
        {
            under_way.push_back(ask(next, CHUNK_BYTES));
            next += u64::from(CHUNK_BYTES);
            asked_bytes += u64::from(CHUNK_BYTES);
        }
        let Some((offset, length, asked, answer)) = under_way.pop_front() else {
            break next;
        };
        let data = match answer.wait().await {
            Err(ProtocolError::Status(status)) if status.status_code == StatusCode::Eof => {
                break offset;
            }
            answer => answer.map_err(failed)?,
        };
        let received = data.len() as u64;
        if received == 0 || received > length.into() {
            return Err(SftpError::Nonsense);
        }
        asked_bytes -= received;
        pace.answered(received, asked.elapsed());
        let missing = length - data.len() as u32;
        if missing > 0 {
            // It may be the end, or the server gives less at a time.
            under_way.push_front(ask(offset + received, missing));
        }
        block.extend_from_slice(&data);
        report(received);
        if block.len() >= BLOCK_BYTES {
            let full = std::mem::replace(&mut block, Vec::with_capacity(BLOCK_BYTES));
            part = part.write(full).await?;
        }
    };
    if end < announced {
        return Err(SftpError::CutOff {
            path: path.to_string(),
        });
    }
    part = part.write(block).await?;
    drop(under_way);
    // Everything is here, whatever the server says to this.
    let _ = handle.close().await;
    Ok(part)
}

/// A file on the server that is not complete, or has no real name yet. Call
/// [`RemotePart::discard`] if it is not placed.
pub(super) struct RemotePart {
    client: Client,
    temporary: RemotePath,
}

impl RemotePart {
    /// Chooses a temporary name in `folder` for a file called `name`. Nothing is
    /// created yet.
    pub(super) fn new(client: &Client, folder: &RemotePath, name: &RemoteName) -> Self {
        let number = RandomState::new().hash_one(std::time::SystemTime::now());
        // Servers allow 255 bytes for a name.
        let kept = name.as_bytes().get(..200).unwrap_or(name.as_bytes());
        let name = [b".", kept, format!(".{number:016x}.part").as_bytes()].concat();
        let temporary = match RemoteName::new(name) {
            Some(name) => folder.join(&name),
            // Not possible: neither part holds a slash or a null byte.
            None => folder.clone(),
        };
        Self {
            client: client.clone(),
            temporary,
        }
    }

    /// Creates the file and copies the local file `source` into it. `old` is the file
    /// that it takes the place of: it gets the same owner, group, and permissions, as
    /// far as the server allows.
    pub(super) async fn upload(
        &self,
        source: &Path,
        old: Option<&FileAttributes>,
        report: Report<'_>,
    ) -> Result<Kept, SftpError> {
        let path = source.to_owned();
        let mut file = on_disk(source, move || File::open(path)).await?;
        let handle = self.client.create(&self.temporary).await?;
        let failed = |error| SftpError::about(&self.temporary, error);
        // Before there is anything in it that not everybody may read.
        let kept = match old {
            Some(old) => take_over(&handle, old).await,
            None => Kept::All,
        };

        let mut pace = Pace::new();
        let mut under_way = VecDeque::new();
        let mut waiting_bytes = 0;
        let mut offset = 0;
        loop {
            let (block, same) = on_disk(source, move || {
                let mut block = Vec::with_capacity(BLOCK_BYTES);
                (&mut file)
                    .take(BLOCK_BYTES as u64)
                    .read_to_end(&mut block)?;
                Ok((block, file))
            })
            .await?;
            file = same;
            if block.is_empty() {
                break;
            }
            for chunk in block.chunks(CHUNK_BYTES as usize) {
                let size = chunk.len() as u64;
                while waiting_bytes + size > pace.allowed() {
                    let Some(oldest) = under_way.pop_front() else {
                        break;
                    };
                    waiting_bytes -= confirm(oldest, &mut pace, report).await.map_err(failed)?;
                }
                let sent = handle.write_at(offset, chunk).map_err(failed)?;
                under_way.push_back((size, Instant::now(), sent));
                waiting_bytes += size;
                offset += size;
            }
        }
        while let Some(oldest) = under_way.pop_front() {
            confirm(oldest, &mut pace, report).await.map_err(failed)?;
        }
        self.finish(handle, offset).await?;
        Ok(kept)
    }

    async fn finish(&self, handle: OpenHandle, sent: u64) -> Result<(), SftpError> {
        let failed = |error| SftpError::about(&self.temporary, error);
        let arrived = handle.size().await.map_err(failed)?;
        // A server reports a full disk or quota here at the latest.
        handle.close().await.map_err(failed)?;
        if arrived.is_some_and(|size| size != sent) {
            return Err(SftpError::CutOff {
                path: self.temporary.to_string(),
            });
        }
        Ok(())
    }

    /// Gives the file its real name.
    pub(super) async fn place(
        &self,
        target: &RemotePath,
        replace: bool,
    ) -> Result<Placed, SftpError> {
        if replace {
            self.client.replace(&self.temporary, target).await?;
            return Ok(Placed::Yes);
        }
        match self.client.rename(&self.temporary, target).await {
            Ok(()) => Ok(Placed::Yes),
            Err(SftpError::Exists { .. }) => Ok(Placed::Taken),
            // It may have appeared after `rename` has looked.
            Err(SftpError::Refused { .. }) if self.client.look(target).await?.is_some() => {
                Ok(Placed::Taken)
            }
            Err(error) => Err(error),
        }
    }

    /// Removes the file. Returns where it is if that did not work.
    pub(super) async fn discard(self) -> Option<RemotePath> {
        let deleted = timeout(CLEANUP_TIMEOUT, self.client.delete_file(&self.temporary)).await;
        match deleted {
            Ok(Ok(()) | Err(SftpError::NotFound { .. })) => None,
            _ => Some(self.temporary),
        }
    }
}

/// Gives a new file the owner, the group, and the permissions of `old`. Usually only
/// root may give a file to somebody else, and others only to a group of their own.
async fn take_over(file: &OpenHandle, old: &FileAttributes) -> Kept {
    let mut mode = old.permissions.map(|mode| mode & 0o777);
    let mut kept = Kept::All;
    if let Some((user, group)) = old.uid.zip(old.gid) {
        let mut now = file.owner().await;
        if now != Some((user, group)) {
            // What came of it is looked up, whatever the server says.
            let _ = file.set_owner(user, group).await;
            now = file.owner().await;
        }
        if let Some((own, other)) = now
            && own != user
            && other != group
        {
            let _ = file.set_owner(own, group).await;
            now = file.owner().await;
        }
        let has_group = now.is_some_and(|(_, now)| now == group);
        if !has_group {
            mode = mode.map(for_another_group);
        }
        kept = match now {
            Some((now, _)) if now == user && has_group => Kept::All,
            Some((now, _)) if now == user => Kept::NotGroup,
            _ => Kept::NotOwner,
        };
    }
    if let Some(mode) = mode {
        // Better than nothing: a server may not allow it.
        let _ = file.set_mode(mode).await;
    }
    kept
}

/// The permissions if the file is now for another group. That one may do no more than
/// everybody else, because the rights were not meant for it.
fn for_another_group(mode: u32) -> u32 {
    let everybody = mode & 0o007;
    (mode & 0o707) | (mode & (everybody << 3))
}

type Sent = (u64, Instant, russh_sftp::client::rawsession::PendingWrite);

/// Waits until the server has written it. Returns how much it was.
async fn confirm(
    (size, asked, sent): Sent,
    pace: &mut Pace,
    report: Report<'_>,
) -> Result<u64, ProtocolError> {
    sent.await?;
    pace.answered(size, asked.elapsed());
    report(size);
    Ok(size)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn another_group_gets_no_rights_of_the_old_one() {
        for (old, new) in [
            (0o640, 0o600),
            (0o644, 0o644),
            (0o664, 0o644),
            (0o770, 0o700),
            (0o775, 0o755),
            (0o777, 0o777),
            (0o604, 0o604),
        ] {
            assert_eq!(for_another_group(old), new, "{old:o}");
        }
    }
}
