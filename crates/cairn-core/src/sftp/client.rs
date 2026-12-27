//! Single requests to the server.

use std::sync::Arc;

use russh_sftp::client::error::Error as ProtocolError;
use russh_sftp::client::rawsession::{Limits, PendingWrite};
use russh_sftp::client::{Config, RawSftpSession};
use russh_sftp::protocol::{FileAttributes, Handle, OpenFlags, SftpHandle, SftpString, StatusCode};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::runtime;
use tokio::task::JoinHandle;

use super::listing::Collector;
use super::{EntryKind, Folder, RemotePath, SftpError};

/// How long the server may take for one answer. It counts from sending, so on a
/// slow line it includes the way there. Dead connections are noticed earlier.
const REQUEST_TIMEOUT_SECONDS: u64 = 90;
/// How long starting may take. Some servers never answer to it.
const START_TIMEOUT_SECONDS: u64 = 20;
/// The largest answer that is accepted.
const MAX_PACKET_BYTES: u32 = 256 * 1024;

/// How much of a file one request carries. Every server takes this much.
pub(super) const CHUNK_BYTES: u32 = 32 * 1024;

const POSIX_RENAME: &str = "posix-rename@openssh.com";
const LIMITS: &str = "limits@openssh.com";

/// The files of a server, through a channel of their own.
#[derive(Clone)]
pub(super) struct Client {
    raw: Arc<RawSftpSession>,
    /// The server can replace a file in one step.
    replaces: bool,
}

impl Client {
    /// Starts the protocol on a channel.
    pub(super) async fn start<S>(stream: S) -> Result<Self, SftpError>
    where
        S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
    {
        let config = Config {
            max_packet_len: MAX_PACKET_BYTES,
            request_timeout_secs: START_TIMEOUT_SECONDS,
            ..Config::default()
        };
        let mut raw = RawSftpSession::new_with_config(stream, config);
        let start = |error| match error {
            ProtocolError::Timeout => SftpError::TimedOut,
            _ => SftpError::NotOffered,
        };
        let version = raw.init().await.map_err(start)?;
        let has = |name: &str| version.extensions.get(name).is_some_and(|v| v == "1");
        if has(LIMITS) {
            let limits = Limits::from(raw.limits().await.map_err(start)?);
            // Only the number of open files matters: no request is larger than
            // what every server has to take.
            raw.set_limits(Limits {
                open_handles: limits.open_handles,
                ..Limits::default()
            });
        }
        raw.set_timeout(REQUEST_TIMEOUT_SECONDS);
        Ok(Self {
            raw: Arc::new(raw),
            replaces: has(POSIX_RENAME),
        })
    }

    /// The folder that the server starts in, which is the user's home.
    pub(super) async fn home(&self) -> Result<RemotePath, SftpError> {
        self.real_path(b".", ".").await
    }

    /// The path without links and without `..`.
    pub(super) async fn resolve(&self, path: &RemotePath) -> Result<RemotePath, SftpError> {
        self.real_path(path.as_bytes(), path).await
    }

    async fn real_path(&self, path: &[u8], shown: impl ToString) -> Result<RemotePath, SftpError> {
        let answer = self.raw.realpath(path).await;
        let answer = answer.map_err(|error| SftpError::about(shown, error))?;
        answer
            .files
            .into_iter()
            .next()
            .and_then(|file| RemotePath::new(file.filename.into_bytes()))
            .ok_or(SftpError::Nonsense)
    }

    /// What is in the folder `path`.
    pub(super) async fn list(&self, path: &RemotePath) -> Result<Folder, SftpError> {
        let failed = |error| SftpError::about(path, error);
        let (session, folder) = (Arc::clone(&self.raw), raw(path));
        let opened = self.opened(async move { session.opendir(folder).await });
        let handle = opened.await.map_err(failed)?;
        let mut collector = Collector::new(path.clone());
        loop {
            match self.raw.readdir(handle.get()).await {
                // An empty answer would let a server keep us here for ever.
                Ok(names) if names.files.is_empty() => return Err(SftpError::Nonsense),
                Ok(names) => {
                    if !collector.add(names.files) {
                        break;
                    }
                }
                Err(ProtocolError::Status(status)) if status.status_code == StatusCode::Eof => {
                    break;
                }
                Err(error) => return Err(failed(error)),
            }
        }
        // The listing is complete, whatever the server says to this.
        let _ = handle.close().await;
        Ok(collector.finish())
    }

    /// What is at `path` itself, also if it is a link. `None` if nothing is.
    pub(super) async fn look(
        &self,
        path: &RemotePath,
    ) -> Result<Option<(EntryKind, FileAttributes)>, SftpError> {
        found(
            path,
            self.raw.lstat(raw(path)).await.map(|answer| answer.attrs),
        )
    }

    /// What is at the end of the links at `path`. `None` if nothing is.
    pub(super) async fn look_behind(
        &self,
        path: &RemotePath,
    ) -> Result<Option<(EntryKind, FileAttributes)>, SftpError> {
        let answer = self.raw.stat(raw(path)).await;
        found(path, answer.map(|answer| answer.attrs))
    }

    /// Opens a file to read it. Also returns the size that the server announces.
    pub(super) async fn read(
        &self,
        path: &RemotePath,
    ) -> Result<(OpenHandle, Option<u64>), SftpError> {
        let failed = |error| SftpError::about(path, error);
        let handle = self.open(path, OpenFlags::READ).await.map_err(failed)?;
        let attributes = self.raw.fstat(handle.get()).await.map_err(failed)?.attrs;
        Ok((handle, attributes.size))
    }

    /// Creates a file to write it. Fails if there is something at `path`.
    pub(super) async fn create(&self, path: &RemotePath) -> Result<OpenHandle, SftpError> {
        let flags = OpenFlags::WRITE | OpenFlags::CREATE | OpenFlags::EXCLUDE;
        let opened = self.open(path, flags).await;
        opened.map_err(|error| SftpError::about(path, error))
    }

    async fn open(&self, path: &RemotePath, flags: OpenFlags) -> Result<OpenHandle, ProtocolError> {
        let (session, path) = (Arc::clone(&self.raw), raw(path));
        self.opened(async move { session.open(path, flags, FileAttributes::empty()).await })
            .await
    }

    /// Sends a request that opens something. If nobody waits for the answer any
    /// more, it is closed as soon as it is open.
    async fn opened(
        &self,
        request: impl Future<Output = Result<Handle, ProtocolError>> + Send + 'static,
    ) -> Result<OpenHandle, ProtocolError> {
        let session = Arc::clone(&self.raw);
        let task = tokio::spawn(async move {
            let handle = request.await?.handle;
            Ok(OpenHandle::new(&session, handle))
        });
        task.await
            .unwrap_or_else(|error| Err(ProtocolError::UnexpectedBehavior(error.to_string())))
    }

    /// Puts the file `from` in the place of the file `to`.
    pub(super) async fn replace(
        &self,
        from: &RemotePath,
        to: &RemotePath,
    ) -> Result<(), SftpError> {
        if self.replaces {
            let replaced = self.raw.posix_rename(raw(from), raw(to)).await;
            return replaced
                .map(drop)
                .map_err(|error| SftpError::about(to, error));
        }
        // There is a moment without the file, but no way around it here.
        self.delete_file(to).await?;
        self.rename(from, to).await
    }

    pub(super) async fn make_folder(&self, path: &RemotePath) -> Result<(), SftpError> {
        let made = self.raw.mkdir(raw(path), FileAttributes::empty()).await;
        self.or_exists(path, made.map(drop)).await
    }

    /// Gives something another name. Never replaces anything.
    pub(super) async fn rename(&self, from: &RemotePath, to: &RemotePath) -> Result<(), SftpError> {
        // Not every server refuses this by itself.
        if self.look(to).await?.is_some() {
            return Err(SftpError::Exists {
                path: to.to_string(),
            });
        }
        let renamed = self.raw.rename(raw(from), raw(to)).await;
        renamed
            .map(drop)
            .map_err(|error| SftpError::about(from, error))
    }

    /// Deletes a file, a link, or an empty folder.
    pub(super) async fn delete(&self, path: &RemotePath) -> Result<(), SftpError> {
        let Some((kind, _)) = self.look(path).await? else {
            return Err(SftpError::NotFound {
                path: path.to_string(),
            });
        };
        if kind != EntryKind::Folder {
            return self.delete_file(path).await;
        }
        let deleted = self.raw.rmdir(raw(path)).await;
        deleted.map(drop).map_err(|error| {
            match SftpError::about(path, error) {
                // The protocol has no code for a folder that is not empty.
                SftpError::Refused { path, .. } => SftpError::FolderInUse { path },
                other => other,
            }
        })
    }

    pub(super) async fn delete_file(&self, path: &RemotePath) -> Result<(), SftpError> {
        let deleted = self.raw.remove(raw(path)).await;
        deleted
            .map(drop)
            .map_err(|error| SftpError::about(path, error))
    }

    /// The protocol has no code for something that exists already.
    async fn or_exists(
        &self,
        path: &RemotePath,
        result: Result<(), ProtocolError>,
    ) -> Result<(), SftpError> {
        let Err(error) = result else {
            return Ok(());
        };
        let error = SftpError::about(path, error);
        if matches!(error, SftpError::Refused { .. }) && self.look(path).await?.is_some() {
            return Err(SftpError::Exists {
                path: path.to_string(),
            });
        }
        Err(error)
    }
}

fn raw(path: &RemotePath) -> SftpString {
    SftpString::from(path.as_bytes())
}

fn found(
    path: &RemotePath,
    answer: Result<FileAttributes, ProtocolError>,
) -> Result<Option<(EntryKind, FileAttributes)>, SftpError> {
    match answer {
        Ok(attributes) => Ok(Some((EntryKind::of(&attributes), attributes))),
        Err(error) => match SftpError::about(path, error) {
            SftpError::NotFound { .. } => Ok(None),
            error => Err(error),
        },
    }
}

/// Something that is open on the server. It is closed when dropped, so that a
/// request that is given up does not leave it open.
pub(super) struct OpenHandle {
    raw: Arc<RawSftpSession>,
    handle: Option<SftpHandle>,
}

impl OpenHandle {
    fn new(raw: &Arc<RawSftpSession>, handle: SftpHandle) -> Self {
        Self {
            raw: Arc::clone(raw),
            handle: Some(handle),
        }
    }

    fn get(&self) -> SftpHandle {
        self.handle.clone().unwrap_or_default()
    }

    /// Reads up to `length` bytes, which may be fewer.
    pub(super) fn read_at(&self, offset: u64, length: u32) -> Answer<Vec<u8>> {
        let (raw, handle) = (Arc::clone(&self.raw), self.get());
        // A task, so that it is sent at once and not when someone waits for it.
        Answer(tokio::spawn(async move {
            let answer = raw.read(handle, offset, length).await;
            answer.map(|answer| answer.data)
        }))
    }

    /// Queues bytes to be written.
    pub(super) fn write_at(&self, offset: u64, data: &[u8]) -> Result<PendingWrite, ProtocolError> {
        self.raw.write_nowait(self.get(), offset, data)
    }

    pub(super) async fn size(&self) -> Result<Option<u64>, ProtocolError> {
        Ok(self.raw.fstat(self.get()).await?.attrs.size)
    }

    /// The numbers of the owner and the group, if the server tells them.
    pub(super) async fn owner(&self) -> Option<(u32, u32)> {
        let attributes = self.raw.fstat(self.get()).await.ok()?.attrs;
        attributes.uid.zip(attributes.gid)
    }

    pub(super) async fn set_owner(&self, user: u32, group: u32) -> Result<(), ProtocolError> {
        let attributes = FileAttributes {
            uid: Some(user),
            gid: Some(group),
            ..FileAttributes::empty()
        };
        self.raw.fsetstat(self.get(), attributes).await.map(drop)
    }

    pub(super) async fn set_mode(&self, mode: u32) -> Result<(), ProtocolError> {
        let attributes = FileAttributes {
            permissions: Some(mode),
            ..FileAttributes::empty()
        };
        self.raw.fsetstat(self.get(), attributes).await.map(drop)
    }

    pub(super) async fn close(mut self) -> Result<(), ProtocolError> {
        match self.handle.take() {
            Some(handle) => self.raw.close(handle).await.map(drop),
            None => Ok(()),
        }
    }
}

impl Drop for OpenHandle {
    fn drop(&mut self) {
        if let Some(handle) = self.handle.take()
            && let Ok(runtime) = runtime::Handle::try_current()
        {
            let raw = Arc::clone(&self.raw);
            runtime.spawn(async move { raw.close(handle).await });
        }
    }
}

/// An answer that is on its way. It is given up when dropped.
pub(super) struct Answer<T>(JoinHandle<Result<T, ProtocolError>>);

impl<T> Answer<T> {
    pub(super) async fn wait(mut self) -> Result<T, ProtocolError> {
        (&mut self.0)
            .await
            .unwrap_or_else(|error| Err(ProtocolError::UnexpectedBehavior(error.to_string())))
    }
}

impl<T> Drop for Answer<T> {
    fn drop(&mut self) {
        self.0.abort();
    }
}
