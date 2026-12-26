//! The files of a session as a front end sees them: where the user is, and what
//! is there. The work is done by a task, so nothing here waits for the network.

use std::collections::VecDeque;
use std::convert::Infallible;
use std::future::pending;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use tokio::io::{AsyncRead, AsyncWrite};
use tokio::sync::mpsc;

use super::client::Client;
use super::transfer::{Board, Order};
use super::{
    Answer, Folder, Question, RemoteName, RemotePath, SftpError, Transfer, TransferId, job,
};

/// Called when there is something new to show.
type Wake = Arc<dyn Fn() + Send + Sync>;

/// Whether the files of the server can be used.
#[derive(Debug, Clone, Default)]
pub enum FilesState {
    /// Nobody asked for them, or the session is over.
    #[default]
    Closed,
    /// The server is asked for them.
    Opening,
    /// They can be used.
    Open,
    /// They cannot be used. [`Files::open`] tries again.
    Failed(Arc<SftpError>),
}

/// What to show. Cheap to copy.
#[derive(Debug, Clone, Default)]
pub struct FilesView {
    /// Whether the files can be used.
    pub state: FilesState,
    /// The folder that the user is in, once there is one.
    pub folder: Option<Arc<Folder>>,
    /// The server is working on something other than a transfer.
    pub is_busy: bool,
    /// Why the last thing did not work, until it is dismissed or something else
    /// works.
    pub problem: Option<Arc<SftpError>>,
}

/// The front end's side of the files of a session.
pub struct Files {
    shared: Arc<Shared>,
    commands: mpsc::UnboundedSender<Command>,
}

/// The side of the task.
pub(crate) struct Service {
    shared: Arc<Shared>,
    commands: mpsc::UnboundedReceiver<Command>,
    /// For what the task wants to be done after what the user asked for.
    again: mpsc::WeakUnboundedSender<Command>,
}

/// Follows the transfers of a session from outside of [`Service::run`].
pub(crate) struct Watch(Arc<Shared>);

impl Watch {
    /// Whether any transfer is not over.
    pub(crate) fn is_active(&self) -> bool {
        self.0.transfers.active() > 0
    }

    /// Waits until every transfer is over.
    pub(crate) async fn idle(&self) {
        self.0.transfers.idle().await;
    }

    pub(crate) fn cancel_all(&self) {
        self.0.transfers.cancel_all();
    }

    /// The connection is gone.
    pub(crate) fn end(&self) {
        self.0.transfers.fail_all(&SftpError::Disconnected);
        self.0.update(|view| {
            let was_open = matches!(view.state, FilesState::Opening | FilesState::Open);
            self.0.is_wanted.store(was_open, Ordering::Relaxed);
            view.state = FilesState::Closed;
            view.is_busy = false;
        });
    }
}

struct Shared {
    view: Mutex<FilesView>,
    transfers: Board,
    /// The files were open when the connection was lost.
    is_wanted: AtomicBool,
    wake: Wake,
}

#[derive(Debug)]
enum Command {
    Open,
    Go(RemotePath),
    GoTyped(String),
    Reload,
    MakeFolder(RemotePath),
    Rename(RemotePath, RemotePath),
    Delete(Vec<RemotePath>),
}

impl Command {
    /// Whether it only leads to another place, so that the next one makes it
    /// pointless.
    fn is_walk(&self) -> bool {
        matches!(self, Command::Go(_) | Command::GoTyped(_) | Command::Reload)
    }
}

/// The two sides of the files of one session.
pub(crate) fn channel(wake: Wake) -> (Files, Service) {
    let shared = Arc::new(Shared {
        view: Mutex::default(),
        transfers: Board::new(Arc::clone(&wake)),
        is_wanted: AtomicBool::new(false),
        wake,
    });
    let (sender, receiver) = mpsc::unbounded_channel();
    let files = Files {
        shared: Arc::clone(&shared),
        commands: sender,
    };
    let service = Service {
        shared,
        commands: receiver,
        again: files.commands.downgrade(),
    };
    (files, service)
}

impl Files {
    /// What to show now.
    pub fn view(&self) -> FilesView {
        self.shared.view().clone()
    }

    /// Asks the server for its files, unless that was done already. It starts in
    /// the home folder, or where the user was before the files were lost.
    pub fn open(&self) {
        {
            let mut view = self.shared.view();
            if matches!(view.state, FilesState::Opening | FilesState::Open) {
                return;
            }
            view.state = FilesState::Opening;
            view.problem = None;
        }
        self.send(Command::Open);
    }

    /// Goes to a folder.
    pub fn go(&self, path: RemotePath) {
        self.send(Command::Go(path));
    }

    /// Goes to what the user typed: an absolute path, one from the folder on
    /// screen, or one from home with `~`.
    pub fn go_to_typed(&self, text: &str) {
        self.send(Command::GoTyped(text.to_owned()));
    }

    /// Goes to the folder above.
    pub fn go_up(&self) {
        let above = self.view().folder.and_then(|folder| folder.path.parent());
        if let Some(above) = above {
            self.go(above);
        }
    }

    /// Reads the folder again.
    pub fn reload(&self) {
        self.send(Command::Reload);
    }

    /// Makes a folder called `name` in `parent`.
    pub fn make_folder(&self, parent: &RemotePath, name: &str) {
        if let Some(name) = self.name(name) {
            self.send(Command::MakeFolder(parent.join(&name)));
        }
    }

    /// Gives what is at `path` another name in the same folder. Never replaces
    /// anything.
    pub fn rename(&self, path: &RemotePath, name: &str) {
        let Some(name) = self.name(name) else {
            return;
        };
        if let Some(parent) = path.parent() {
            self.send(Command::Rename(path.clone(), parent.join(&name)));
        }
    }

    /// Deletes files, links, and empty folders. There is no way back, so ask the
    /// user first.
    pub fn delete(&self, paths: Vec<RemotePath>) {
        self.send(Command::Delete(paths));
    }

    /// Copies files and folders of this computer into `folder`. Only pass what the
    /// user chose.
    pub fn upload(&self, sources: Vec<PathBuf>, folder: &RemotePath) {
        if !sources.is_empty() {
            self.shared.transfers.add(Order::Upload {
                sources,
                folder: folder.clone(),
            });
        }
    }

    /// Copies files and folders from the server into `folder`.
    pub fn download(&self, sources: Vec<RemotePath>, folder: &Path) {
        if !sources.is_empty() {
            self.shared.transfers.add(Order::Download {
                sources,
                folder: folder.to_owned(),
            });
        }
    }

    /// All transfers, in the order in which they were asked for.
    pub fn transfers(&self) -> Vec<Transfer> {
        self.shared.transfers.view()
    }

    /// How many transfers are not over.
    pub fn active_transfers(&self) -> usize {
        self.shared.transfers.active()
    }

    /// Stops a transfer. What is copied completely stays.
    pub fn cancel(&self, id: TransferId) {
        self.shared.transfers.cancel(id);
    }

    /// Answers the question of a transfer. Does nothing if it is not waiting for
    /// an answer to exactly this question.
    pub fn answer(&self, id: TransferId, question: &Arc<Question>, answer: Answer) {
        self.shared.transfers.answer(id, question, answer);
    }

    /// Forgets the transfers that are over.
    pub fn clear_finished(&self) {
        self.shared.transfers.clear_finished();
    }

    /// Tells whether the session is on screen. Progress calls the front end only
    /// then. Questions and the end of a transfer always do.
    pub(crate) fn set_shown(&self, shown: bool) {
        self.shared.transfers.set_shown(shown);
    }

    /// Forgets [`FilesView::problem`].
    pub fn dismiss_problem(&self) {
        self.shared.view().problem = None;
    }

    /// The name that the user typed, or a problem to show.
    fn name(&self, text: &str) -> Option<RemoteName> {
        let name = Some(text)
            .filter(|text| !text.trim().is_empty())
            .and_then(RemoteName::new);
        if name.is_none() {
            self.shared.fail(SftpError::InvalidName);
        }
        name
    }

    fn send(&self, command: Command) {
        // Fails only if the session is over.
        let _ = self.commands.send(command);
    }
}

impl Shared {
    fn view(&self) -> MutexGuard<'_, FilesView> {
        self.view.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn update(&self, change: impl FnOnce(&mut FilesView)) {
        change(&mut self.view());
        (self.wake)();
    }

    fn fail(&self, error: SftpError) {
        self.update(|view| view.problem = Some(Arc::new(error)));
    }
}

impl Service {
    /// Does what the front end asks for, as long as it is polled. `connect` makes
    /// a new channel for files. When it runs once more, for another connection, it
    /// opens the files again if they were open, but does nothing that was asked for
    /// in between.
    pub(crate) async fn run<'c, S>(&mut self, connect: impl Fn() -> Opening<'c, S>) -> Infallible
    where
        S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
    {
        let mut is_wanted = self.shared.is_wanted.swap(false, Ordering::Relaxed);
        while let Ok(command) = self.commands.try_recv() {
            is_wanted |= matches!(command, Command::Open);
        }
        if self.shared.transfers.active() > 0 {
            self.shared.transfers.fail_all(&SftpError::Disconnected);
        }
        loop {
            if !std::mem::take(&mut is_wanted) {
                match self.commands.recv().await {
                    Some(Command::Open) => {}
                    // Left over from files that are gone.
                    Some(_) => continue,
                    None => pending().await,
                }
            }
            let shared = Arc::clone(&self.shared);
            shared.update(|view| view.state = FilesState::Opening);
            let there = shared.view().folder.as_ref().map(|here| here.path.clone());
            let error = match start(connect(), there).await {
                Ok((client, home, first)) => {
                    shared.update(|view| {
                        view.state = FilesState::Open;
                        match first {
                            Ok(folder) => view.folder = Some(Arc::new(folder)),
                            Err(error) => {
                                view.folder = Some(Arc::new(nothing_in(&home)));
                                view.problem = Some(Arc::new(error));
                            }
                        }
                    });
                    let again = self.again.clone();
                    let uploaded = |folder: &RemotePath| {
                        let here = shared.view().folder.clone();
                        if here.is_some_and(|here| here.path == *folder)
                            && let Some(again) = again.upgrade()
                        {
                            let _ = again.send(Command::Reload);
                        }
                    };
                    tokio::select! {
                        error = self.browse(&client, &home) => error,
                        error = job::work(&shared.transfers, &client, uploaded) => error,
                    }
                }
                Err(error) => error,
            };
            shared.transfers.fail_all(&error);
            shared.update(|view| {
                view.state = FilesState::Failed(Arc::new(error));
                view.is_busy = false;
            });
        }
    }

    pub(crate) fn watch(&self) -> Watch {
        Watch(Arc::clone(&self.shared))
    }

    /// Follows the user until the files are lost. Returns why.
    async fn browse(&mut self, client: &Client, home: &RemotePath) -> SftpError {
        let mut waiting = VecDeque::new();
        loop {
            let command = match waiting.pop_front() {
                Some(command) => command,
                None => match self.commands.recv().await {
                    Some(command) => command,
                    None => pending().await,
                },
            };
            let is_walk = command.is_walk();
            self.shared.update(|view| view.is_busy = true);
            let work = carry_out(&self.shared, client, home, command);
            tokio::pin!(work);
            let result = loop {
                tokio::select! {
                    result = &mut work => break Some(result),
                    // The user is on the way to somewhere else already.
                    Some(next) = self.commands.recv() => {
                        let replaces = is_walk && next.is_walk();
                        waiting.push_back(next);
                        if replaces {
                            break None;
                        }
                    }
                }
            };
            self.shared.update(|view| {
                view.is_busy = false;
                match &result {
                    Some(Ok(())) => view.problem = None,
                    Some(Err(error)) => view.problem = Some(Arc::new(error.clone())),
                    None => {}
                }
            });
            if let Some(Err(error)) = result
                && error.is_final()
            {
                return error;
            }
        }
    }
}

/// A channel for files that is being opened.
pub(crate) type Opening<'c, S> = Pin<Box<dyn Future<Output = Result<S, SftpError>> + Send + 'c>>;

type Started = (Client, RemotePath, Result<Folder, SftpError>);

/// Opens the files in the folder `there`, or at home if that cannot be read.
async fn start<S>(connect: Opening<'_, S>, there: Option<RemotePath>) -> Result<Started, SftpError>
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let client = Client::start(connect.await?).await?;
    let home = client.home().await?;
    if let Some(there) = there
        && let Ok(folder) = client.list(&there).await
    {
        return Ok((client, home, Ok(folder)));
    }
    let first = client.list(&home).await;
    Ok((client, home, first))
}

fn nothing_in(path: &RemotePath) -> Folder {
    Folder {
        path: path.clone(),
        entries: Vec::new(),
        is_cut_off: false,
        unusable: 0,
    }
}

async fn carry_out(
    shared: &Shared,
    client: &Client,
    home: &RemotePath,
    command: Command,
) -> Result<(), SftpError> {
    let here = || {
        let folder = shared.view().folder.clone();
        folder.map_or_else(|| home.clone(), |folder| folder.path.clone())
    };
    match command {
        // They are open.
        Command::Open => Ok(()),
        Command::Go(path) => show(shared, client, &path).await,
        Command::GoTyped(text) => {
            let path = here().typed(&text, home).ok_or(SftpError::InvalidPath)?;
            let path = client.resolve(&path).await?;
            show(shared, client, &path).await
        }
        Command::Reload => show(shared, client, &here()).await,
        Command::MakeFolder(path) => {
            client.make_folder(&path).await?;
            show(shared, client, &here()).await
        }
        Command::Rename(from, to) => {
            if from != to {
                client.rename(&from, &to).await?;
            }
            show(shared, client, &here()).await
        }
        Command::Delete(paths) => {
            let mut result = Ok(());
            for path in paths {
                result = client.delete(&path).await;
                if result.is_err() {
                    break;
                }
            }
            // Also shows what was deleted before something went wrong.
            let shown = show(shared, client, &here()).await;
            result.and(shown)
        }
    }
}

async fn show(shared: &Shared, client: &Client, path: &RemotePath) -> Result<(), SftpError> {
    let folder = Arc::new(client.list(path).await?);
    shared.update(|view| view.folder = Some(folder));
    Ok(())
}
