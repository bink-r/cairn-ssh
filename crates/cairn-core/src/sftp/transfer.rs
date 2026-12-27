//! Transfers as a front end sees them, and the queue they wait in.

use std::collections::VecDeque;
use std::fmt;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, SystemTime};

use tokio::sync::{Notify, oneshot, watch};
use tokio::time::Instant;

use super::name::readable_path;
use super::{LocalName, RemotePath, SftpError};

/// The least time between two calls to the front end for progress.
const PROGRESS_INTERVAL: Duration = Duration::from_millis(100);
/// How far back the speed looks.
const SPEED_WINDOW: Duration = Duration::from_secs(3);
/// The most notes that are kept of one transfer.
const MAX_NOTES: usize = 100;

/// Identifies a transfer within its session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TransferId(u64);

/// For front ends that show transfers of their own, for example in tests.
impl From<u64> for TransferId {
    fn from(number: u64) -> Self {
        Self(number)
    }
}

/// Where a transfer goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    /// To the server.
    Upload,
    /// To this computer.
    Download,
}

/// Where a transfer stands.
#[derive(Debug, Clone)]
pub enum TransferState {
    /// Others come first.
    Waiting,
    /// Finding out what there is to copy.
    Preparing,
    /// Copying.
    Running,
    /// Waiting for [`Files::answer`](super::Files::answer).
    Asking(Arc<Question>),
    /// Everything was copied, apart from what the notes say.
    Done,
    /// The user stopped it.
    Canceled,
    /// It did not work.
    Failed(Arc<SftpError>),
}

impl TransferState {
    /// Whether nothing more is going to happen.
    pub fn is_over(&self) -> bool {
        matches!(self, Self::Done | Self::Canceled | Self::Failed(_))
    }
}

/// Something that is copied because the user asked for it once: a file, a
/// folder, or several of them.
#[derive(Debug, Clone)]
pub struct Transfer {
    /// Tells it from others.
    pub id: TransferId,
    /// Where it goes.
    pub direction: Direction,
    /// What is copied, ready to be shown.
    pub name: String,
    /// Where it stands.
    pub state: TransferState,
    /// How many files are done.
    pub files_done: usize,
    /// How many files there are, as far as is known.
    pub files: usize,
    /// How many bytes have been copied.
    pub bytes_done: u64,
    /// How many bytes there are, as far as is known. A server can be wrong about
    /// it.
    pub bytes: u64,
    /// Bytes for each second, once that can be told.
    pub speed: Option<u64>,
    /// How long it will still take at this speed.
    pub time_left: Option<Duration>,
    /// What was left out or did not work.
    pub notes: Vec<Arc<Note>>,
    /// How many notes there are besides those.
    pub more_notes: usize,
}

/// Something about a transfer that the user should know.
#[derive(Debug, Clone)]
pub enum Note {
    /// A symbolic link in a folder was not copied.
    LinkSkipped(String),
    /// A device, a socket, or a pipe was not copied.
    SpecialSkipped(String),
    /// A name on this computer that cannot be sent.
    NameSkipped(PathBuf),
    /// One of several files could not be copied.
    Failed(SftpError),
    /// A temporary file is still on the server.
    LeftBehind(RemotePath),
    /// A file was replaced, and the server did not let it keep its owner or group.
    Owner {
        /// Where, ready to be shown.
        path: String,
        /// Only the group is another one.
        has_owner: bool,
    },
}

impl fmt::Display for Note {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Note::LinkSkipped(path) => write!(f, "the link {path} was left out"),
            Note::SpecialSkipped(path) => {
                write!(f, "{path} was left out: it is neither a file nor a folder")
            }
            Note::NameSkipped(path) => {
                write!(
                    f,
                    "{} was left out because of its name",
                    readable_path(path)
                )
            }
            Note::Failed(error) => {
                write!(f, "{error}")?;
                let mut source = std::error::Error::source(error);
                while let Some(cause) = source {
                    write!(f, ": {cause}")?;
                    source = cause.source();
                }
                Ok(())
            }
            Note::LeftBehind(path) => {
                write!(f, "the temporary file {path} is still on the server")
            }
            Note::Owner {
                path,
                has_owner: false,
            } => write!(
                f,
                "{path} now belongs to you, because the server does not let you keep its owner"
            ),
            Note::Owner {
                path,
                has_owner: true,
            } => write!(
                f,
                "{path} has another group now, because the server does not let you keep the old one"
            ),
        }
    }
}

/// Something that a transfer has to know before it goes on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Question {
    /// There is a file with this name already.
    Exists {
        /// Where, ready to be shown.
        place: String,
        /// Its size and the time of its last change, as far as is known.
        old: (Option<u64>, Option<SystemTime>),
        /// The same of the file that would take its place.
        new: (Option<u64>, Option<SystemTime>),
        /// Whether more files are coming, so that "for all" makes sense.
        has_more: bool,
    },
    /// A name from the server cannot be used on this computer.
    UnusableName {
        /// The name, ready to be shown.
        name: String,
        /// A name that can be used instead.
        suggestion: LocalName,
        /// Whether more files are coming, so that "for all" makes sense.
        has_more: bool,
    },
}

/// What the user says to a [`Question`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Answer {
    /// Replace the file that exists.
    Replace {
        /// Also all that come later in this transfer.
        for_all: bool,
    },
    /// Leave this file out.
    Skip {
        /// Also all later ones with the same question.
        for_all: bool,
    },
    /// Use this name instead.
    SaveAs {
        /// The name.
        name: LocalName,
        /// Use what is suggested for all later ones.
        for_all: bool,
    },
    /// Stop the transfer.
    Cancel,
}

/// What the user asked for.
#[derive(Debug, Clone)]
pub(super) enum Order {
    Upload {
        sources: Vec<PathBuf>,
        folder: RemotePath,
    },
    Download {
        sources: Vec<RemotePath>,
        folder: PathBuf,
    },
}

impl Order {
    fn direction(&self) -> Direction {
        match self {
            Order::Upload { .. } => Direction::Upload,
            Order::Download { .. } => Direction::Download,
        }
    }

    fn name(&self) -> String {
        let (count, first) = match self {
            Order::Upload { sources, .. } => {
                let name = sources.first().and_then(|path| path.file_name());
                let text = name.map(|name| name.to_string_lossy().into_owned());
                (sources.len(), text)
            }
            Order::Download { sources, .. } => {
                let name = sources.first().and_then(RemotePath::name);
                (sources.len(), name.map(|name| name.to_string()))
            }
        };
        match (count, first) {
            (1, Some(name)) => super::name::readable(name.as_bytes()),
            (count, _) => format!("{count} items"),
        }
    }
}

/// Measures the speed of the last few seconds.
#[derive(Debug, Default)]
struct Meter(VecDeque<(Instant, u64)>);

impl Meter {
    fn add(&mut self, now: Instant, bytes: u64) {
        let is_due = self
            .0
            .back()
            .is_none_or(|(last, _)| now - *last >= Duration::from_millis(200));
        if is_due {
            self.0.push_back((now, bytes));
        }
        while self.0.len() > 2
            && self
                .0
                .get(1)
                .is_some_and(|(at, _)| now - *at >= SPEED_WINDOW)
        {
            self.0.pop_front();
        }
    }

    fn speed(&self, now: Instant, bytes: u64) -> Option<u64> {
        let (start, before) = self.0.front()?;
        let passed = (now - *start).as_secs_f64();
        (passed >= 0.5).then(|| (bytes.saturating_sub(*before) as f64 / passed) as u64)
    }
}

struct Entry {
    view: Transfer,
    /// Taken when it begins.
    order: Option<Order>,
    cancel: watch::Sender<bool>,
    answer: Option<oneshot::Sender<Answer>>,
    meter: Meter,
}

/// All transfers of a session.
pub(super) struct Board {
    state: Mutex<State>,
    /// Something was added or is over.
    changed: Notify,
    wake: Arc<dyn Fn() + Send + Sync>,
}

struct State {
    entries: Vec<Entry>,
    started: u64,
    shown: bool,
    woken_at: Option<Instant>,
}

impl Board {
    pub(super) fn new(wake: Arc<dyn Fn() + Send + Sync>) -> Self {
        Self {
            state: Mutex::new(State {
                entries: Vec::new(),
                started: 0,
                shown: true,
                woken_at: None,
            }),
            changed: Notify::new(),
            wake,
        }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(super) fn set_shown(&self, shown: bool) {
        self.state().shown = shown;
    }

    pub(super) fn view(&self) -> Vec<Transfer> {
        let now = Instant::now();
        let state = self.state();
        let views = state.entries.iter().map(|entry| {
            let mut view = entry.view.clone();
            if matches!(view.state, TransferState::Running) {
                view.speed = entry.meter.speed(now, view.bytes_done);
                let left = view.bytes.saturating_sub(view.bytes_done);
                view.time_left = view
                    .speed
                    .filter(|speed| *speed > 0)
                    .map(|speed| Duration::from_secs(left / speed));
            }
            view
        });
        views.collect()
    }

    /// How many are not over.
    pub(super) fn active(&self) -> usize {
        let state = self.state();
        let is_active = |entry: &&Entry| !entry.view.state.is_over();
        state.entries.iter().filter(is_active).count()
    }

    pub(super) fn add(&self, order: Order) -> TransferId {
        let id = {
            let mut state = self.state();
            state.started += 1;
            let id = TransferId(state.started);
            state.entries.push(Entry {
                view: Transfer {
                    id,
                    direction: order.direction(),
                    name: order.name(),
                    state: TransferState::Waiting,
                    files_done: 0,
                    files: 0,
                    bytes_done: 0,
                    bytes: 0,
                    speed: None,
                    time_left: None,
                    notes: Vec::new(),
                    more_notes: 0,
                },
                order: Some(order),
                cancel: watch::channel(false).0,
                answer: None,
                meter: Meter::default(),
            });
            id
        };
        self.changed.notify_waiters();
        (self.wake)();
        id
    }

    pub(super) fn cancel(&self, id: TransferId) {
        self.cancel_where(|entry| entry.view.id == id);
    }

    pub(super) fn cancel_all(&self) {
        self.cancel_where(|_| true);
    }

    fn cancel_where(&self, is_meant: impl Fn(&Entry) -> bool) {
        for entry in &mut self.state().entries {
            if is_meant(entry) {
                entry.cancel.send_replace(true);
                if entry.order.take().is_some() {
                    // It had not begun.
                    entry.view.state = TransferState::Canceled;
                }
            }
        }
        self.changed.notify_waiters();
        (self.wake)();
    }

    pub(super) fn clear_finished(&self) {
        let is_active = |entry: &Entry| !entry.view.state.is_over();
        self.state().entries.retain(is_active);
    }

    /// Answers the question that `question` is. Does nothing if another one is
    /// open by now.
    pub(super) fn answer(&self, id: TransferId, question: &Arc<Question>, answer: Answer) {
        let mut state = self.state();
        let Some(entry) = state.entries.iter_mut().find(|entry| entry.view.id == id) else {
            return;
        };
        if !matches!(&entry.view.state, TransferState::Asking(open) if Arc::ptr_eq(open, question))
        {
            return;
        }
        if let Some(sender) = entry.answer.take() {
            // At once, so that a front end never shows an answered question.
            entry.view.state = TransferState::Running;
            let _ = sender.send(answer);
        }
    }

    /// Nothing works any more: all that is not over has failed.
    pub(super) fn fail_all(&self, error: &SftpError) {
        for entry in &mut self.state().entries {
            if !entry.view.state.is_over() {
                entry.order = None;
                entry.answer = None;
                entry.view.state = TransferState::Failed(Arc::new(error.clone()));
            }
        }
        self.changed.notify_waiters();
        (self.wake)();
    }

    /// Waits for the next transfer and takes it.
    pub(super) async fn next(&self) -> (TransferId, Order, watch::Receiver<bool>) {
        loop {
            let changed = self.changed.notified();
            tokio::pin!(changed);
            // Before looking, so that nothing is missed in between.
            changed.as_mut().enable();
            let taken = self.state().entries.iter_mut().find_map(|entry| {
                let order = entry.order.take()?;
                entry.view.state = TransferState::Preparing;
                Some((entry.view.id, order, entry.cancel.subscribe()))
            });
            if let Some(taken) = taken {
                (self.wake)();
                return taken;
            }
            changed.await;
        }
    }

    /// Waits until every transfer is over.
    pub(super) async fn idle(&self) {
        loop {
            let changed = self.changed.notified();
            tokio::pin!(changed);
            changed.as_mut().enable();
            if self.active() == 0 {
                return;
            }
            changed.await;
        }
    }

    fn with<T>(&self, id: TransferId, change: impl FnOnce(&mut Entry) -> T) -> Option<T> {
        let mut state = self.state();
        let entry = state.entries.iter_mut().find(|entry| entry.view.id == id)?;
        Some(change(entry))
    }

    pub(super) fn look(&self, id: TransferId, look: impl FnOnce(&Transfer)) {
        self.with(id, |entry| look(&entry.view));
    }

    /// Changes what is shown of a transfer.
    pub(super) fn update(&self, id: TransferId, change: impl FnOnce(&mut Transfer)) {
        self.with(id, |entry| {
            change(&mut entry.view);
            let bytes = entry.view.bytes_done;
            if matches!(entry.view.state, TransferState::Running) {
                entry.meter.add(Instant::now(), bytes);
            }
        });
        self.changed.notify_waiters();
        (self.wake)();
    }

    pub(super) fn note(&self, id: TransferId, note: Note) {
        self.update(id, |view| {
            if view.notes.len() < MAX_NOTES {
                view.notes.push(Arc::new(note));
            } else {
                view.more_notes += 1;
            }
        });
    }

    /// Counts bytes that were copied. Calls the front end now and then, if the
    /// session is on screen.
    pub(super) fn progress(&self, id: TransferId, bytes: u64) {
        let now = Instant::now();
        self.with(id, |entry| {
            entry.view.bytes_done += bytes;
            entry.meter.add(now, entry.view.bytes_done);
        });
        let is_due = {
            let mut state = self.state();
            let is_due = state.shown
                && state
                    .woken_at
                    .is_none_or(|woken_at| now - woken_at >= PROGRESS_INTERVAL);
            if is_due {
                state.woken_at = Some(now);
            }
            is_due
        };
        if is_due {
            (self.wake)();
        }
    }

    /// Asks the user and waits. `None` means that nobody will answer.
    pub(super) async fn ask(&self, id: TransferId, question: Question) -> Option<Answer> {
        let (sender, receiver) = oneshot::channel();
        self.with(id, |entry| {
            entry.answer = Some(sender);
            entry.view.state = TransferState::Asking(Arc::new(question));
        });
        (self.wake)();
        let answer = receiver.await.ok();
        self.with(id, |entry| {
            // The time that the user took does not count for the speed.
            entry.meter = Meter::default();
        });
        answer
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use tokio::time::sleep;

    use super::*;

    fn board() -> (Board, Arc<AtomicUsize>, TransferId) {
        let calls = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&calls);
        let board = Board::new(Arc::new(move || {
            counter.fetch_add(1, Ordering::Relaxed);
        }));
        let id = board.add(Order::Upload {
            sources: vec!["a".into()],
            folder: RemotePath::new("/").unwrap(),
        });
        board.update(id, |view| {
            view.state = TransferState::Running;
            view.bytes = 10_000;
        });
        calls.store(0, Ordering::Relaxed);
        (board, calls, id)
    }

    #[tokio::test(start_paused = true)]
    async fn progress_wakes_now_and_then_and_never_while_hidden() {
        let (board, calls, id) = board();
        // Ten seconds with a thousand chunks.
        for shown in [true, false] {
            board.set_shown(shown);
            for _ in 0..1000 {
                board.progress(id, 1);
                sleep(Duration::from_millis(10)).await;
            }
            let calls = calls.swap(0, Ordering::Relaxed);
            if shown {
                assert!((80..=101).contains(&calls), "{calls}");
            } else {
                assert_eq!(calls, 0);
            }
        }
        assert_eq!(board.view()[0].bytes_done, 2000);
    }

    #[tokio::test(start_paused = true)]
    async fn the_speed_is_that_of_the_last_seconds() {
        let (board, _, id) = board();
        assert_eq!(board.view()[0].speed, None);
        for (each, expected) in [(100, 1000), (10, 100)] {
            for _ in 0..50 {
                sleep(Duration::from_millis(100)).await;
                board.progress(id, each);
            }
            let view = &board.view()[0];
            let speed = view.speed.unwrap();
            assert!(speed.abs_diff(expected) <= expected / 10, "{speed}");
            let left = view.time_left.unwrap().as_secs();
            assert!(
                left.abs_diff((10_000 - view.bytes_done) / expected) <= 5,
                "{left}"
            );
        }
    }
}
