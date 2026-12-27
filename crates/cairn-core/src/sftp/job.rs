//! Carrying out transfers: finding out what there is, asking, and copying.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use russh_sftp::protocol::FileAttributes;
use tokio::sync::watch;
use tokio::task::spawn_blocking;

use super::client::Client;
use super::copy::{Kept, Placed, RemotePart, download};
use super::name::readable_path;
use super::transfer::{Board, Order};
use super::{
    Answer, EntryKind, LocalName, Note, Question, RemoteName, RemotePath, SftpError, TransferId,
    TransferState,
};

/// How many files and folders one transfer can have.
const MAX_ITEMS: usize = 100_000;
/// How deep folders can lie in each other.
const MAX_DEPTH: usize = 64;

/// Why a transfer does not go on.
enum Stop {
    Canceled,
    Failed(SftpError),
}

impl From<SftpError> for Stop {
    fn from(error: SftpError) -> Self {
        Stop::Failed(error)
    }
}

type Result<T, E = Stop> = std::result::Result<T, E>;

/// Something to copy, with what is in it.
struct Item<P> {
    source: P,
    name: RemoteName,
    content: Content<P>,
}

enum Content<P> {
    File {
        size: Option<u64>,
        modified: Option<SystemTime>,
    },
    Folder(Vec<Item<P>>),
}

/// Counts what is found, so that it stays within the limits.
#[derive(Default)]
struct Count {
    items: usize,
    files: usize,
    bytes: u64,
}

impl Count {
    fn folder(&mut self, depth: usize, path: impl ToString) -> Result<(), SftpError> {
        self.item(&path)?;
        if depth >= MAX_DEPTH {
            return Err(SftpError::TooMuch {
                path: path.to_string(),
            });
        }
        Ok(())
    }

    fn file(&mut self, size: Option<u64>, path: impl ToString) -> Result<(), SftpError> {
        self.item(&path)?;
        self.files += 1;
        self.bytes = self.bytes.saturating_add(size.unwrap_or(0));
        Ok(())
    }

    fn item(&mut self, path: &impl ToString) -> Result<(), SftpError> {
        self.items += 1;
        if self.items > MAX_ITEMS {
            return Err(SftpError::TooMuch {
                path: path.to_string(),
            });
        }
        Ok(())
    }
}

/// Carries out the transfers of `board` one after the other, until the files of
/// the server are lost. Returns why. `uploaded` is told about every folder on the
/// server that has something new in it.
pub(super) async fn work(
    board: &Board,
    client: &Client,
    uploaded: impl Fn(&RemotePath),
) -> SftpError {
    loop {
        let (id, order, canceled) = board.next().await;
        let mut job = Job {
            board,
            client,
            id,
            canceled,
            files_left: 0,
            is_single: true,
            exists: None,
            renames_all: false,
            skips_names: false,
        };
        let changed = match &order {
            Order::Upload { folder, .. } => Some(folder.clone()),
            Order::Download { .. } => None,
        };
        let result = job.run(order).await;
        let lost = match &result {
            Err(Stop::Failed(error)) if error.is_final() => Some(error.clone()),
            _ => None,
        };
        board.update(id, |view| {
            view.state = match result {
                Ok(()) => TransferState::Done,
                Err(Stop::Canceled) => TransferState::Canceled,
                Err(Stop::Failed(error)) => TransferState::Failed(error.into()),
            };
        });
        if let Some(error) = lost {
            return error;
        }
        if let Some(folder) = changed {
            uploaded(&folder);
        }
    }
}

struct Job<'a> {
    board: &'a Board,
    client: &'a Client,
    id: TransferId,
    canceled: watch::Receiver<bool>,
    /// Files after the one that is being copied.
    files_left: usize,
    /// The user chose one file, so what is wrong with it is wrong with all.
    is_single: bool,
    /// What to do with every file that exists: replace it, or leave it out.
    exists: Option<bool>,
    /// Use the suggestion for every name that cannot be used.
    renames_all: bool,
    /// Leave out every file whose name cannot be used.
    skips_names: bool,
}

/// What the user decided about a file.
enum Decision {
    Copy,
    Skip,
}

impl Job<'_> {
    async fn run(&mut self, order: Order) -> Result<()> {
        match order {
            Order::Upload { sources, folder } => {
                let (items, count, notes) = self.unless_canceled(find_local(sources)).await?;
                self.begin(&items, &count, notes);
                for item in &items {
                    self.upload(item, &folder).await?;
                }
            }
            Order::Download { sources, folder } => {
                let mut count = Count::default();
                let mut notes = Vec::new();
                let mut items = Vec::new();
                for source in sources {
                    let found = find_remote(self.client, source, &mut count, &mut notes);
                    items.push(self.unless_canceled(found).await?);
                }
                self.begin(&items, &count, notes);
                for item in &items {
                    self.download(item, &folder).await?;
                }
            }
        }
        Ok(())
    }

    fn begin<P>(&mut self, items: &[Item<P>], count: &Count, notes: Vec<Note>) {
        self.files_left = count.files;
        self.is_single = matches!(
            items,
            [Item {
                content: Content::File { .. },
                ..
            }]
        );
        self.board.update(self.id, |view| {
            view.files = count.files;
            view.bytes = count.bytes;
            view.state = TransferState::Running;
        });
        for note in notes {
            self.board.note(self.id, note);
        }
    }

    async fn unless_canceled<T, E>(&self, work: impl Future<Output = Result<T, E>>) -> Result<T>
    where
        Stop: From<E>,
    {
        let mut canceled = self.canceled.clone();
        tokio::select! {
            biased;
            _ = canceled.wait_for(|canceled| *canceled) => Err(Stop::Canceled),
            result = work => Ok(result?),
        }
    }

    async fn ask(&self, question: Question) -> Result<Answer> {
        let answer = async { Ok::<_, Stop>(self.board.ask(self.id, question).await) };
        match self.unless_canceled(answer).await? {
            None | Some(Answer::Cancel) => Err(Stop::Canceled),
            Some(answer) => Ok(answer),
        }
    }

    /// Copies one file with `copy`, and keeps the count. A file that cannot be
    /// copied does not stop the others.
    fn settle(&self, size: Option<u64>, before: u64, result: Result<Decision>) -> Result<()> {
        let forget = |view: &mut super::Transfer| {
            view.bytes_done = before;
            view.bytes = view.bytes.saturating_sub(size.unwrap_or(0));
            view.files = view.files.saturating_sub(1);
        };
        match result {
            Ok(Decision::Copy) => self.board.update(self.id, |view| view.files_done += 1),
            Ok(Decision::Skip) => self.board.update(self.id, forget),
            Err(Stop::Failed(error)) if !self.is_single && !ends_everything(&error) => {
                self.board.update(self.id, forget);
                self.board.note(self.id, Note::Failed(error));
            }
            Err(stop) => return Err(stop),
        }
        Ok(())
    }

    fn bytes_done(&self) -> u64 {
        let mut bytes = 0;
        // Does not call the front end, unlike `update`.
        self.board.look(self.id, |view| bytes = view.bytes_done);
        bytes
    }

    /// Whether to replace a file that exists.
    async fn may_replace(&mut self, question: impl FnOnce(bool) -> Question) -> Result<bool> {
        if let Some(replace) = self.exists {
            return Ok(replace);
        }
        let (replace, for_all) = match self.ask(question(self.files_left > 0)).await? {
            Answer::Replace { for_all } => (true, for_all),
            Answer::Skip { for_all } => (false, for_all),
            // Makes no sense here. Not replacing is always right.
            Answer::SaveAs { .. } | Answer::Cancel => return Err(Stop::Canceled),
        };
        if for_all {
            self.exists = Some(replace);
        }
        Ok(replace)
    }

    // Boxed, because folders lie in folders.
    fn upload<'b>(
        &'b mut self,
        item: &'b Item<PathBuf>,
        folder: &'b RemotePath,
    ) -> std::pin::Pin<Box<dyn Future<Output = Result<()>> + Send + 'b>> {
        Box::pin(async move {
            let target = folder.join(&item.name);
            match &item.content {
                Content::File { size, modified } => {
                    self.files_left = self.files_left.saturating_sub(1);
                    let before = self.bytes_done();
                    let new = (*size, *modified);
                    let result = self.upload_file(&item.source, target, new).await;
                    self.settle(*size, before, result)
                }
                Content::Folder(items) => {
                    let made = self.make_remote_folder(&target);
                    if !self.folder_made(self.unless_canceled(made).await, items)? {
                        return Ok(());
                    }
                    for item in items {
                        self.upload(item, &target).await?;
                    }
                    Ok(())
                }
            }
        })
    }

    async fn make_remote_folder(&self, path: &RemotePath) -> Result<(), SftpError> {
        match self.client.look_behind(path).await? {
            Some((EntryKind::Folder, _)) => Ok(()),
            // Something else has the name, which this will say.
            _ => self.client.make_folder(path).await,
        }
    }

    /// Whether what is in the folder can be copied. If not, it is left out.
    fn folder_made<P>(&mut self, made: Result<()>, items: &[Item<P>]) -> Result<bool> {
        let error = match made {
            Ok(()) => return Ok(true),
            Err(Stop::Failed(error)) if !ends_everything(&error) => error,
            Err(stop) => return Err(stop),
        };
        let mut left_out = Count::default();
        add_up(items, &mut left_out);
        self.files_left = self.files_left.saturating_sub(left_out.files);
        self.board.update(self.id, |view| {
            view.files = view.files.saturating_sub(left_out.files);
            view.bytes = view.bytes.saturating_sub(left_out.bytes);
        });
        self.board.note(self.id, Note::Failed(error));
        Ok(false)
    }

    async fn upload_file(
        &mut self,
        source: &Path,
        mut target: RemotePath,
        new: Facts,
    ) -> Result<Decision> {
        let mut old = None;
        let mut replace = false;
        if let Some((kind, attributes)) = self.unless_canceled(self.client.look(&target)).await? {
            if kind == EntryKind::Folder {
                return Err(Stop::Failed(SftpError::Exists {
                    path: target.to_string(),
                }));
            }
            if !self.may_replace_remote(&target, &attributes, new).await? {
                return Ok(Decision::Skip);
            }
            replace = true;
            if kind == EntryKind::Link {
                // The link stays, and what it points to is replaced.
                target = self.unless_canceled(self.client.resolve(&target)).await?;
            }
            let behind = self.unless_canceled(self.client.look_behind(&target));
            old = behind.await?.map(|(_, attributes)| attributes);
        }

        let (Some(folder), Some(name)) = (target.parent(), target.name()) else {
            return Err(Stop::Failed(SftpError::Nonsense));
        };
        let part = RemotePart::new(self.client, &folder, &name);
        let report = |bytes| self.board.progress(self.id, bytes);
        let copied = self
            .unless_canceled(part.upload(source, old.as_ref(), &report))
            .await;
        let result = match copied {
            Ok(kept) => {
                let placed = self.place_remote(&part, &target, replace, new).await;
                if matches!(placed, Ok(Decision::Copy)) && kept != Kept::All {
                    let note = Note::Owner {
                        path: target.to_string(),
                        has_owner: kept == Kept::NotGroup,
                    };
                    self.board.note(self.id, note);
                }
                placed
            }
            Err(stop) => Err(stop),
        };
        if !matches!(result, Ok(Decision::Copy))
            && let Some(path) = part.discard().await
        {
            self.board.note(self.id, Note::LeftBehind(path));
        }
        result
    }

    async fn place_remote(
        &mut self,
        part: &RemotePart,
        target: &RemotePath,
        mut replace: bool,
        new: Facts,
    ) -> Result<Decision> {
        loop {
            // Not to be interrupted: afterwards nobody could tell what is where.
            if part.place(target, replace).await? == Placed::Yes {
                return Ok(Decision::Copy);
            }
            // It appeared while the file was copied.
            let old = self.client.look(target).await?;
            let attributes = old.map(|(_, attributes)| attributes).unwrap_or_default();
            if !self.may_replace_remote(target, &attributes, new).await? {
                return Ok(Decision::Skip);
            }
            replace = true;
        }
    }

    async fn may_replace_remote(
        &mut self,
        target: &RemotePath,
        old: &FileAttributes,
        new: Facts,
    ) -> Result<bool> {
        let question = |has_more| Question::Exists {
            place: target.to_string(),
            old: (old.size, old.mtime.map(time)),
            new,
            has_more,
        };
        self.may_replace(question).await
    }

    fn download<'b>(
        &'b mut self,
        item: &'b Item<RemotePath>,
        folder: &'b Path,
    ) -> std::pin::Pin<Box<dyn Future<Output = Result<()>> + Send + 'b>> {
        Box::pin(async move {
            match &item.content {
                Content::File { size, modified } => {
                    self.files_left = self.files_left.saturating_sub(1);
                    let before = self.bytes_done();
                    let result = match self.local_name(&item.name).await? {
                        Some(name) => {
                            let target = folder.join(name.as_str());
                            let new = (*size, *modified);
                            self.download_file(&item.source, &target, new).await
                        }
                        None => Ok(Decision::Skip),
                    };
                    self.settle(*size, before, result)
                }
                Content::Folder(items) => {
                    let Some(name) = self.local_name(&item.name).await? else {
                        let mut left_out = Count::default();
                        add_up(items, &mut left_out);
                        self.files_left = self.files_left.saturating_sub(left_out.files);
                        self.board.update(self.id, |view| {
                            view.files = view.files.saturating_sub(left_out.files);
                            view.bytes = view.bytes.saturating_sub(left_out.bytes);
                        });
                        return Ok(());
                    };
                    let target = folder.join(name.as_str());
                    let made = self
                        .unless_canceled(make_local_folder(target.clone()))
                        .await;
                    if !self.folder_made(made, items)? {
                        return Ok(());
                    }
                    for item in items {
                        self.download(item, &target).await?;
                    }
                    Ok(())
                }
            }
        })
    }

    /// The name that a file gets here. `None` if it is left out.
    async fn local_name(&mut self, name: &RemoteName) -> Result<Option<LocalName>> {
        if let Some(name) = name.local() {
            return Ok(Some(name));
        }
        let suggestion = name.local_suggestion();
        if self.renames_all {
            return Ok(Some(suggestion));
        }
        if self.skips_names {
            return Ok(None);
        }
        let question = Question::UnusableName {
            name: name.to_string(),
            suggestion,
            has_more: self.files_left > 0,
        };
        match self.ask(question).await? {
            Answer::SaveAs { name, for_all } => {
                self.renames_all = for_all;
                Ok(Some(name))
            }
            Answer::Skip { for_all } => {
                self.skips_names = for_all;
                Ok(None)
            }
            Answer::Replace { .. } | Answer::Cancel => Err(Stop::Canceled),
        }
    }

    async fn download_file(
        &mut self,
        source: &RemotePath,
        target: &Path,
        new: Facts,
    ) -> Result<Decision> {
        let mut replace = false;
        if let Some(old) = self.unless_canceled(look_here(target.to_owned())).await? {
            if !self.may_replace_local(target, old, new).await? {
                return Ok(Decision::Skip);
            }
            replace = true;
        }
        let report = |bytes| self.board.progress(self.id, bytes);
        let mut part = self
            .unless_canceled(download(self.client, source, target, &report))
            .await?;
        loop {
            let (placed, same) = part.place(target, replace).await?;
            let Some(same) = same.filter(|_| placed == Placed::Taken) else {
                return Ok(Decision::Copy);
            };
            part = same;
            let old = look_here(target.to_owned()).await?.unwrap_or_default();
            if !self.may_replace_local(target, old, new).await? {
                return Ok(Decision::Skip);
            }
            replace = true;
        }
    }

    async fn may_replace_local(&mut self, target: &Path, old: Facts, new: Facts) -> Result<bool> {
        let question = |has_more| Question::Exists {
            place: readable_path(target),
            old,
            new,
            has_more,
        };
        self.may_replace(question).await
    }
}

/// The size and the time of the last change.
type Facts = (Option<u64>, Option<SystemTime>);

fn time(seconds: u32) -> SystemTime {
    UNIX_EPOCH + Duration::from_secs(seconds.into())
}

/// Whether what went wrong with one file goes wrong with all others too.
fn ends_everything(error: &SftpError) -> bool {
    let is_full = |source: &io::Error| {
        matches!(
            source.kind(),
            io::ErrorKind::StorageFull
                | io::ErrorKind::QuotaExceeded
                | io::ErrorKind::ReadOnlyFilesystem
        )
    };
    match error {
        SftpError::Local { source, .. } => is_full(source),
        error => error.is_final(),
    }
}

fn add_up<P>(items: &[Item<P>], count: &mut Count) {
    for item in items {
        match &item.content {
            Content::File { size, .. } => {
                count.files += 1;
                count.bytes = count.bytes.saturating_add(size.unwrap_or(0));
            }
            Content::Folder(items) => add_up(items, count),
        }
    }
}

async fn on_disk<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, SftpError> + Send + 'static,
) -> Result<T, SftpError> {
    spawn_blocking(work)
        .await
        .unwrap_or_else(|error| Err(SftpError::local("", io::Error::other(error))))
}

/// What is at `path` on this computer. A folder there is an error, because a file
/// cannot take its place.
async fn look_here(path: PathBuf) -> Result<Option<Facts>, SftpError> {
    on_disk(move || match fs::symlink_metadata(&path) {
        Ok(found) if found.is_dir() => {
            Err(SftpError::local(path, io::ErrorKind::IsADirectory.into()))
        }
        Ok(found) => Ok(Some((Some(found.len()), found.modified().ok()))),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(SftpError::local(path, error)),
    })
    .await
}

async fn make_local_folder(path: PathBuf) -> Result<(), SftpError> {
    on_disk(move || match fs::create_dir(&path) {
        Err(_) if path.is_dir() => Ok(()),
        made => made.map_err(|error| SftpError::local(path, error)),
    })
    .await
}

type Found = (Vec<Item<PathBuf>>, Count, Vec<Note>);

/// Everything that the user chose on this computer.
async fn find_local(sources: Vec<PathBuf>) -> Result<Found, SftpError> {
    on_disk(move || {
        let mut count = Count::default();
        let mut notes = Vec::new();
        let mut items = Vec::new();
        for source in sources {
            // What the user chose is followed if it is a link. What is in it is
            // not.
            let found = fs::metadata(&source);
            let found = found.map_err(|error| SftpError::local(&source, error))?;
            items.extend(local_item(source, &found, 0, &mut count, &mut notes)?);
        }
        Ok((items, count, notes))
    })
    .await
}

fn local_item(
    source: PathBuf,
    found: &fs::Metadata,
    depth: usize,
    count: &mut Count,
    notes: &mut Vec<Note>,
) -> Result<Option<Item<PathBuf>>, SftpError> {
    let name = source.file_name().and_then(|name| name.to_str());
    let Some(name) = name.and_then(RemoteName::new) else {
        notes.push(Note::NameSkipped(source));
        return Ok(None);
    };
    let content = if found.is_file() {
        count.file(Some(found.len()), readable_path(&source))?;
        Content::File {
            size: Some(found.len()),
            modified: found.modified().ok(),
        }
    } else if found.is_dir() {
        count.folder(depth, readable_path(&source))?;
        let failed = |error| SftpError::local(&source, error);
        let mut items = Vec::new();
        for entry in fs::read_dir(&source).map_err(failed)? {
            let path = entry.map_err(failed)?.path();
            let found = fs::symlink_metadata(&path);
            let found = found.map_err(|error| SftpError::local(&path, error))?;
            if found.is_symlink() {
                notes.push(Note::LinkSkipped(readable_path(&path)));
                continue;
            }
            items.extend(local_item(path, &found, depth + 1, count, notes)?);
        }
        Content::Folder(items)
    } else {
        notes.push(Note::SpecialSkipped(readable_path(&source)));
        return Ok(None);
    };
    Ok(Some(Item {
        source,
        name,
        content,
    }))
}

/// Something that the user chose on the server, with all that is in it.
async fn find_remote(
    client: &Client,
    source: RemotePath,
    count: &mut Count,
    notes: &mut Vec<Note>,
) -> Result<Item<RemotePath>, SftpError> {
    let shown = source.to_string();
    let Some(name) = source.name() else {
        return Err(SftpError::NotCopyable { path: shown });
    };
    let content = match client.look_behind(&source).await? {
        None => return Err(SftpError::NotFound { path: shown }),
        Some((EntryKind::File, attributes)) => {
            count.file(attributes.size, &shown)?;
            Content::File {
                size: attributes.size,
                modified: attributes.mtime.map(time),
            }
        }
        Some((EntryKind::Folder, _)) => {
            Content::Folder(remote_items(client, source.clone(), 0, count, notes).await?)
        }
        Some(_) => return Err(SftpError::NotCopyable { path: shown }),
    };
    Ok(Item {
        source,
        name,
        content,
    })
}

type Items<'a> =
    std::pin::Pin<Box<dyn Future<Output = Result<Vec<Item<RemotePath>>, SftpError>> + Send + 'a>>;

fn remote_items<'a>(
    client: &'a Client,
    path: RemotePath,
    depth: usize,
    count: &'a mut Count,
    notes: &'a mut Vec<Note>,
) -> Items<'a> {
    Box::pin(async move {
        count.folder(depth, &path)?;
        let folder = client.list(&path).await?;
        if folder.is_cut_off {
            return Err(SftpError::TooMuch {
                path: path.to_string(),
            });
        }
        let mut items = Vec::new();
        for entry in folder.entries {
            let source = path.join(&entry.name);
            let content = match entry.kind {
                EntryKind::File => {
                    count.file(entry.size, &source)?;
                    Content::File {
                        size: entry.size,
                        modified: entry.modified,
                    }
                }
                EntryKind::Folder => Content::Folder(
                    remote_items(client, source.clone(), depth + 1, count, notes).await?,
                ),
                EntryKind::Link => {
                    notes.push(Note::LinkSkipped(source.to_string()));
                    continue;
                }
                EntryKind::Other => {
                    notes.push(Note::SpecialSkipped(source.to_string()));
                    continue;
                }
            };
            items.push(Item {
                source,
                name: entry.name,
                content,
            });
        }
        Ok(items)
    })
}
