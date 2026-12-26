//! A server in memory. It behaves like OpenSSH, unless it is told to misbehave.

use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use russh_sftp::protocol::{
    Attrs, Data, File, FileAttributes, FileMode, Handle, Name, OpenFlags, Packet, SftpHandle,
    SftpString, Status, StatusCode, Version,
};
use russh_sftp::server::{self, Handler, StatusReply};
use tokio::io::{DuplexStream, copy_bidirectional, duplex};
use tokio::task::JoinHandle;

pub(crate) const HOME: &str = "/home/me";
pub(crate) const TIME: u32 = 1_700_000_000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Node {
    Folder,
    File(Vec<u8>),
    Link(Vec<u8>),
    Pipe,
}

/// How a server can misbehave.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Mischief {
    /// Folders never end.
    EndlessFolders,
    /// Folders never end and have nothing in them.
    EmptyAnswers,
    /// One name in each folder is huge.
    HugeNames,
    /// Requests of this kind are not answered until the server behaves.
    Silent(&'static str),
    /// Requests of this kind are refused.
    Refuse(&'static str, StatusCode),
    /// The size that is announced is wrong by this much.
    WrongSize(i64),
    /// No request reads more than this many bytes.
    ShortReads(usize),
    /// The files cannot take more than this many bytes.
    FullDisk(usize),
    /// Without the extensions of OpenSSH.
    Plain,
}

#[derive(Default)]
struct State {
    nodes: BTreeMap<Vec<u8>, Node>,
    modes: HashMap<Vec<u8>, u32>,
    handles: HashMap<Vec<u8>, Open>,
    opened: u32,
    most_open: usize,
    mischief: Vec<Mischief>,
    log: Vec<String>,
}

struct Open {
    path: Vec<u8>,
    listing: Vec<File>,
}

/// The server's disk, to prepare and look at.
#[derive(Clone, Default)]
pub(crate) struct Disk(Arc<Mutex<State>>);

/// The network between the client and the server.
pub(crate) struct Line(JoinHandle<()>);

impl Line {
    /// Breaks the connection.
    pub(crate) fn cut(&self) {
        self.0.abort();
    }
}

impl Disk {
    pub(crate) fn new() -> Self {
        let disk = Self::default();
        for path in ["/", "/home", HOME] {
            disk.put(path, Node::Folder);
        }
        disk
    }

    pub(crate) fn with(self, mischief: Mischief) -> Self {
        self.state().mischief.push(mischief);
        self
    }

    pub(crate) fn behave(&self) {
        self.state().mischief.clear();
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn put(&self, path: impl AsRef<[u8]>, node: Node) {
        self.state().nodes.insert(path.as_ref().to_vec(), node);
    }

    pub(crate) fn file(&self, path: impl AsRef<[u8]>, content: &[u8]) {
        self.put(path, Node::File(content.to_vec()));
    }

    pub(crate) fn get(&self, path: impl AsRef<[u8]>) -> Option<Node> {
        self.state().nodes.get(path.as_ref()).cloned()
    }

    /// Everything below home, as text.
    pub(crate) fn names(&self) -> Vec<String> {
        let start = format!("{HOME}/").into_bytes();
        let state = self.state();
        let paths = state.nodes.keys().filter(|path| path.starts_with(&start));
        paths
            .map(|path| String::from_utf8_lossy(&path[start.len()..]).into_owned())
            .collect()
    }

    pub(crate) fn mode(&self, path: &str) -> Option<u32> {
        self.state().modes.get(path.as_bytes()).copied()
    }

    pub(crate) fn set_mode(&self, path: &str, mode: u32) {
        self.state().modes.insert(path.as_bytes().to_vec(), mode);
    }

    /// How many requests there were since the last [`Disk::take_log`].
    pub(crate) fn requests(&self) -> usize {
        self.state().log.len()
    }

    pub(crate) fn most_open(&self) -> usize {
        self.state().most_open
    }

    /// The requests since the last call.
    pub(crate) fn take_log(&self) -> Vec<String> {
        std::mem::take(&mut self.state().log)
    }

    pub(crate) fn open_handles(&self) -> usize {
        self.state().handles.len()
    }

    /// Starts a server for this disk.
    pub(crate) fn connect(&self) -> (DuplexStream, Line) {
        let (client, mut near) = duplex(64 * 1024);
        let (mut far, server) = duplex(64 * 1024);
        let line = tokio::spawn(async move {
            let _ = copy_bidirectional(&mut near, &mut far).await;
        });
        let disk = self.clone();
        tokio::spawn(server::run(server, disk));
        (client, Line(line))
    }
}

type Answer<T> = Result<T, StatusReply>;

fn refuse<T>(code: StatusCode) -> Answer<T> {
    Err(code.into())
}

fn ok(id: u32) -> Status {
    Status {
        id,
        status_code: StatusCode::Ok,
        error_message: String::new(),
        language_tag: String::new(),
    }
}

/// Removes `.`, `..`, and double slashes.
fn normal(path: &[u8]) -> Vec<u8> {
    let mut parts: Vec<&[u8]> = Vec::new();
    let base = if path.starts_with(b"/") {
        b""
    } else {
        HOME.as_bytes()
    };
    for part in base.split(|b| *b == b'/').chain(path.split(|b| *b == b'/')) {
        match part {
            b"" | b"." => {}
            b".." => drop(parts.pop()),
            part => parts.push(part),
        }
    }
    [b"/", parts.join(&b'/').as_slice()].concat()
}

fn parent(path: &[u8]) -> Vec<u8> {
    normal(&[path, b"/.."].concat())
}

impl State {
    fn has(&self, mischief: Mischief) -> bool {
        self.mischief.contains(&mischief)
    }

    fn follow(&self, path: &[u8]) -> Vec<u8> {
        let mut done = Vec::new();
        for part in normal(path)
            .split(|b| *b == b'/')
            .filter(|part| !part.is_empty())
        {
            done.push(b'/');
            done.extend_from_slice(part);
            for _ in 0..8 {
                let Some(Node::Link(target)) = self.nodes.get(&done) else {
                    break;
                };
                let base = if target.starts_with(b"/") {
                    Vec::new()
                } else {
                    parent(&done)
                };
                done = normal(&[base.as_slice(), b"/", target].concat());
            }
        }
        normal(&[b"/", done.as_slice()].concat())
    }

    fn attributes(&self, path: &[u8]) -> Option<FileAttributes> {
        let node = self.nodes.get(path)?;
        let (mode, size) = match node {
            Node::Folder => (FileMode::DIR, 4096),
            Node::File(content) => (FileMode::REG, content.len()),
            Node::Link(target) => (FileMode::LNK, target.len()),
            Node::Pipe => (FileMode::FIFO, 0),
        };
        let mut size = size as u64;
        for mischief in &self.mischief {
            if let (Mischief::WrongSize(by), Node::File(_)) = (mischief, node) {
                size = size.saturating_add_signed(*by);
            }
        }
        let permissions = self.modes.get(path).copied().unwrap_or(0o644);
        Some(FileAttributes {
            size: Some(size),
            permissions: Some(mode.bits() | permissions),
            mtime: Some(TIME),
            atime: Some(TIME),
            ..FileAttributes::empty()
        })
    }

    fn children(&self, path: &[u8]) -> Vec<Vec<u8>> {
        let below = |child: &Vec<u8>| child.as_slice() != b"/" && parent(child) == path;
        self.nodes
            .keys()
            .filter(|child| below(child))
            .cloned()
            .collect()
    }

    fn open(&mut self, path: Vec<u8>, listing: Vec<File>) -> SftpHandle {
        self.opened += 1;
        // Not text, as with OpenSSH.
        let handle = [&[0, 0xff], self.opened.to_be_bytes().as_slice()].concat();
        self.handles.insert(handle.clone(), Open { path, listing });
        self.most_open = self.most_open.max(self.handles.len());
        handle.into()
    }

    fn content(&mut self, handle: &SftpHandle) -> Answer<(&mut Vec<u8>, Vec<u8>)> {
        let Some(open) = self.handles.get(handle.as_ref()) else {
            return refuse(StatusCode::Failure);
        };
        let path = open.path.clone();
        match self.nodes.get_mut(&path) {
            Some(Node::File(content)) => Ok((content, path)),
            _ => refuse(StatusCode::Failure),
        }
    }
}

impl Disk {
    /// Notes the request, and misbehaves if it has to.
    async fn begin(&self, kind: &'static str, path: &[u8]) -> Answer<()> {
        let mischief = {
            let mut state = self.state();
            let shown = String::from_utf8_lossy(path).into_owned();
            state
                .log
                .push(format!("{kind} {shown}").trim_end().to_owned());
            state.mischief.clone()
        };
        for mischief in mischief {
            match mischief {
                Mischief::Silent(what) if what == kind => {
                    while self.state().has(mischief) {
                        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
                    }
                }
                Mischief::Refuse(what, code) if what == kind => return refuse(code),
                _ => {}
            }
        }
        Ok(())
    }
}

impl Handler for Disk {
    type Error = StatusReply;

    fn unimplemented(&self) -> Self::Error {
        StatusCode::OpUnsupported.into()
    }

    async fn init(&mut self, _: u32, _: HashMap<String, String>) -> Answer<Version> {
        self.begin("init", b"").await?;
        let mut version = Version::new();
        if !self.state().has(Mischief::Plain) {
            let name = "posix-rename@openssh.com".to_owned();
            version.extensions.insert(name, "1".to_owned());
        }
        Ok(version)
    }

    async fn realpath(&mut self, id: u32, path: SftpString) -> Answer<Name> {
        self.begin("realpath", &path).await?;
        let state = self.state();
        let path = state.follow(&path);
        Ok(Name {
            id,
            files: vec![File::dummy(path)],
        })
    }

    async fn opendir(&mut self, id: u32, path: SftpString) -> Answer<Handle> {
        self.begin("opendir", &path).await?;
        let mut state = self.state();
        let path = state.follow(&path);
        match state.nodes.get(&path) {
            None => return refuse(StatusCode::NoSuchFile),
            Some(Node::Folder) => {}
            Some(_) => return refuse(StatusCode::Failure),
        }
        let mut listing: Vec<File> = [".", ".."].map(File::dummy).into();
        for child in state.children(&path) {
            let name = child.rsplit(|b| *b == b'/').next().unwrap_or_default();
            let attributes = state.attributes(&child).unwrap_or_default();
            listing.push(File::new(name, attributes));
        }
        let handle = state.open(path, listing);
        Ok(Handle { id, handle })
    }

    async fn readdir(&mut self, id: u32, handle: SftpHandle) -> Answer<Name> {
        self.begin("readdir", b"").await?;
        let mut state = self.state();
        let files = if state.has(Mischief::EmptyAnswers) {
            Vec::new()
        } else if state.has(Mischief::EndlessFolders) {
            (0..500).map(|n| File::dummy(format!("file-{n}"))).collect()
        } else if state.has(Mischief::HugeNames) {
            vec![File::dummy("x".repeat(200_000))]
        } else {
            let Some(open) = state.handles.get_mut(handle.as_ref()) else {
                return refuse(StatusCode::Failure);
            };
            if open.listing.is_empty() {
                return refuse(StatusCode::Eof);
            }
            let count = open.listing.len().min(100);
            open.listing.drain(..count).collect()
        };
        Ok(Name { id, files })
    }

    async fn close(&mut self, id: u32, handle: SftpHandle) -> Answer<Status> {
        self.begin("close", b"").await?;
        match self.state().handles.remove(handle.as_ref()) {
            Some(_) => Ok(ok(id)),
            None => refuse(StatusCode::Failure),
        }
    }

    async fn lstat(&mut self, id: u32, path: SftpString) -> Answer<Attrs> {
        self.begin("lstat", &path).await?;
        let attributes = self.state().attributes(&normal(&path));
        let attrs = attributes.ok_or(StatusReply::new(StatusCode::NoSuchFile))?;
        Ok(Attrs { id, attrs })
    }

    async fn stat(&mut self, id: u32, path: SftpString) -> Answer<Attrs> {
        self.begin("stat", &path).await?;
        let state = self.state();
        let attributes = state.attributes(&state.follow(&path));
        let attrs = attributes.ok_or(StatusReply::new(StatusCode::NoSuchFile))?;
        Ok(Attrs { id, attrs })
    }

    async fn fstat(&mut self, id: u32, handle: SftpHandle) -> Answer<Attrs> {
        self.begin("fstat", b"").await?;
        let mut state = self.state();
        let (_, path) = state.content(&handle)?;
        let attrs = state.attributes(&path).unwrap_or_default();
        Ok(Attrs { id, attrs })
    }

    async fn fsetstat(
        &mut self,
        id: u32,
        handle: SftpHandle,
        attrs: FileAttributes,
    ) -> Answer<Status> {
        self.begin("fsetstat", b"").await?;
        let mut state = self.state();
        let (_, path) = state.content(&handle)?;
        if let Some(mode) = attrs.permissions {
            state.modes.insert(path, mode & 0o7777);
        }
        Ok(ok(id))
    }

    async fn mkdir(&mut self, id: u32, path: SftpString, _: FileAttributes) -> Answer<Status> {
        self.begin("mkdir", &path).await?;
        let mut state = self.state();
        let path = normal(&path);
        if state.nodes.contains_key(&path) {
            return refuse(StatusCode::Failure);
        }
        if state.nodes.get(&state.follow(&parent(&path))) != Some(&Node::Folder) {
            return refuse(StatusCode::NoSuchFile);
        }
        state.nodes.insert(path, Node::Folder);
        Ok(ok(id))
    }

    async fn rmdir(&mut self, id: u32, path: SftpString) -> Answer<Status> {
        self.begin("rmdir", &path).await?;
        let mut state = self.state();
        let path = normal(&path);
        if state.nodes.get(&path) != Some(&Node::Folder) || !state.children(&path).is_empty() {
            return refuse(StatusCode::Failure);
        }
        state.nodes.remove(&path);
        Ok(ok(id))
    }

    async fn remove(&mut self, id: u32, path: SftpString) -> Answer<Status> {
        self.begin("remove", &path).await?;
        let mut state = self.state();
        let path = normal(&path);
        match state.nodes.get(&path) {
            None => refuse(StatusCode::NoSuchFile),
            Some(Node::Folder) => refuse(StatusCode::Failure),
            Some(_) => {
                state.nodes.remove(&path);
                Ok(ok(id))
            }
        }
    }

    async fn rename(&mut self, id: u32, old: SftpString, new: SftpString) -> Answer<Status> {
        self.begin("rename", &old).await?;
        let mut state = self.state();
        if state.nodes.contains_key(&normal(&new)) {
            return refuse(StatusCode::Failure);
        }
        state.move_node(&old, &new)?;
        Ok(ok(id))
    }

    async fn extended(&mut self, id: u32, request: String, data: Vec<u8>) -> Answer<Packet> {
        self.begin("extended", request.as_bytes()).await?;
        if request != "posix-rename@openssh.com" || self.state().has(Mischief::Plain) {
            return refuse(StatusCode::OpUnsupported);
        }
        let mut rest = data.as_slice();
        let mut next = || {
            let (length, after) = rest.split_at(4);
            let length = u32::from_be_bytes(length.try_into().unwrap()) as usize;
            let (text, after) = after.split_at(length);
            rest = after;
            text.to_vec()
        };
        let (old, new) = (next(), next());
        self.state().move_node(&old, &new)?;
        Ok(Packet::Status(ok(id)))
    }

    async fn open(
        &mut self,
        id: u32,
        path: SftpString,
        flags: OpenFlags,
        _: FileAttributes,
    ) -> Answer<Handle> {
        self.begin("open", &path).await?;
        let mut state = self.state();
        let path = state.follow(&path);
        let exists = state.nodes.contains_key(&path);
        if exists && flags.contains(OpenFlags::EXCLUDE) {
            return refuse(StatusCode::Failure);
        }
        if !exists {
            if !flags.contains(OpenFlags::CREATE) || !state.nodes.contains_key(&parent(&path)) {
                return refuse(StatusCode::NoSuchFile);
            }
            state.nodes.insert(path.clone(), Node::File(Vec::new()));
        }
        let handle = state.open(path, Vec::new());
        Ok(Handle { id, handle })
    }

    async fn read(
        &mut self,
        id: u32,
        handle: SftpHandle,
        offset: u64,
        length: u32,
    ) -> Answer<Data> {
        self.begin("read", b"").await?;
        let mut state = self.state();
        let mut length = length as usize;
        for mischief in &state.mischief {
            if let Mischief::ShortReads(most) = mischief {
                length = length.min(*most);
            }
        }
        let (content, _) = state.content(&handle)?;
        let start = content.len().min(offset as usize);
        let end = content.len().min(start + length);
        if start == end {
            return refuse(StatusCode::Eof);
        }
        Ok(Data {
            id,
            data: content[start..end].to_vec(),
        })
    }

    async fn write(
        &mut self,
        id: u32,
        handle: SftpHandle,
        offset: u64,
        data: Vec<u8>,
    ) -> Answer<Status> {
        self.begin("write", b"").await?;
        let mut state = self.state();
        let end = offset as usize + data.len();
        let is_full = state
            .mischief
            .iter()
            .any(|mischief| matches!(mischief, Mischief::FullDisk(room) if end > *room));
        if is_full {
            return Err(StatusCode::Failure.with_message("No space left on device"));
        }
        let (content, _) = state.content(&handle)?;
        if content.len() < end {
            content.resize(end, 0);
        }
        content[offset as usize..end].copy_from_slice(&data);
        Ok(ok(id))
    }
}

impl State {
    fn move_node(&mut self, old: &[u8], new: &[u8]) -> Answer<()> {
        let (old, new) = (normal(old), normal(new));
        let Some(node) = self.nodes.remove(&old) else {
            return refuse(StatusCode::NoSuchFile);
        };
        let below = [old.as_slice(), b"/"].concat();
        let children: Vec<Vec<u8>> = self
            .nodes
            .keys()
            .filter(|path| path.starts_with(&below))
            .cloned()
            .collect();
        for child in children {
            if let Some(node) = self.nodes.remove(&child) {
                let moved = [new.as_slice(), &child[old.len()..]].concat();
                self.nodes.insert(moved, node);
            }
        }
        // The file brings its own mode along.
        match self.modes.remove(&old) {
            Some(mode) => self.modes.insert(new.clone(), mode),
            None => self.modes.remove(&new),
        };
        self.nodes.insert(new, node);
        Ok(())
    }
}
