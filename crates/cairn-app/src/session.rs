//! A session of the app: where it stands, and how to reach it.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use cairn_core::hosts::HostProfile;
use cairn_core::local::LocalError;
use cairn_core::secrets::SecretError;
use cairn_core::session::{
    CloseReason, HostKeyQuestion, SecretQuestion, Session, SessionId, SessionManager, SessionState,
    Trust,
};
use cairn_core::sftp::{
    Answer as FileAnswer, Files, FilesView, Question, RemotePath, Transfer, TransferId,
};
use cairn_core::ssh::{ConnectError, ConnectRequest, SecretString};

use crate::errors::{describe, sentence};
use crate::terminal_view::TerminalHost;

/// Where a session stands, as far as the screen cares.
#[derive(Debug, Clone, PartialEq)]
pub enum Phase {
    /// Reaching the server.
    Connecting,
    /// The user has to say whether this is the right server.
    Confirm(Arc<HostKeyQuestion>),
    /// Proving who the user is.
    LoggingIn,
    /// The user has to enter a password or passphrase.
    AskSecret(Arc<SecretQuestion>),
    /// The shell is running.
    Connected,
    /// The shell is gone, but files are still being copied. Holds what happened.
    Finishing(String),
    /// The connection was lost, and Cairn connects again at `until`.
    Waiting { reason: String, until: Instant },
    /// The shell is gone and its output can still be read. Holds what happened.
    Over(String),
    /// There never was a shell. Holds the reason.
    Failed(String),
    /// The user ended the session.
    ByUser,
}

/// What the user answered to a host key question.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Answer {
    /// Do not connect.
    Cancel,
    /// Connect, trusting the key this far.
    Trust(Trust),
}

impl From<SessionState> for Phase {
    fn from(state: SessionState) -> Self {
        match state {
            SessionState::Connecting => Phase::Connecting,
            SessionState::ConfirmHostKey(question) => Phase::Confirm(question),
            SessionState::LoggingIn => Phase::LoggingIn,
            SessionState::AskSecret(question) => Phase::AskSecret(question),
            SessionState::Connected => Phase::Connected,
            SessionState::Finishing { status, was_killed } => Phase::Finishing(format!(
                "{} The connection stays until all files are copied.",
                ended(status, was_killed)
            )),
            SessionState::Waiting(waiting) => Phase::Waiting {
                reason: format!("Connection lost: {}.", describe(&*waiting.error)),
                until: waiting.until,
            },
            SessionState::Closed(reason) => match reason {
                CloseReason::ByUser => Phase::ByUser,
                CloseReason::Exited { status, was_killed } => {
                    Phase::Over(ended(status, was_killed))
                }
                // The user said so; there is nothing to report.
                CloseReason::Failed(error) if matches!(*error, ConnectError::LoginCanceled) => {
                    Phase::ByUser
                }
                CloseReason::Failed(error) => {
                    Phase::Failed(with_advice(format!("{}.", sentence(&*error)), &error))
                }
                CloseReason::Lost(error) => {
                    Phase::Over(format!("Connection lost: {}.", describe(&*error)))
                }
                CloseReason::NotStarted(error) => {
                    Phase::Failed(format!("{}{}", sentence(&*error), advice(&error)))
                }
                CloseReason::NotRestored(error) => {
                    let what = format!("Could not connect again: {}.", describe(&*error));
                    Phase::Over(with_advice(what, &error))
                }
            },
        }
    }
}

/// What to do about a shell on this computer that does not start.
fn advice(error: &LocalError) -> &'static str {
    match error {
        LocalError::Missing => ". Repair Windows, or install PowerShell 7.",
        LocalError::Start(_) => ". Check that your shell is installed and can be started.",
        LocalError::Stopped => ". Try again.",
    }
}

fn with_advice(mut what: String, error: &ConnectError) -> String {
    if let Some(advice) = error.advice() {
        what.push(' ');
        what.push_str(advice);
    }
    what
}

/// What to say about a shell that ended.
fn ended(status: Option<u32>, was_killed: bool) -> String {
    match status {
        _ if was_killed => "The shell was killed.".to_owned(),
        None | Some(0) => "The shell ended.".to_owned(),
        Some(status) => format!("The shell ended with status {status}."),
    }
}

/// What the files panel needs from a session: the methods of [`Files`], with the
/// same meaning. None of them waits.
pub trait FilesHost {
    fn view(&self) -> FilesView;
    fn transfers(&self) -> Vec<Transfer>;
    fn active_transfers(&self) -> usize;
    fn open(&self);
    fn go(&self, path: RemotePath);
    fn go_to_typed(&self, text: &str);
    fn go_up(&self);
    fn reload(&self);
    fn make_folder(&self, parent: &RemotePath, name: &str);
    fn rename(&self, path: &RemotePath, name: &str);
    fn delete(&self, paths: Vec<RemotePath>);
    fn upload(&self, sources: Vec<PathBuf>, folder: &RemotePath);
    fn download(&self, sources: Vec<RemotePath>, folder: &Path);
    fn cancel(&self, id: TransferId);
    fn answer(&self, id: TransferId, question: &Arc<Question>, answer: FileAnswer);
    fn clear_finished(&self);
    fn dismiss_problem(&self);
}

impl FilesHost for Files {
    fn view(&self) -> FilesView {
        Files::view(self)
    }

    fn transfers(&self) -> Vec<Transfer> {
        Files::transfers(self)
    }

    fn active_transfers(&self) -> usize {
        Files::active_transfers(self)
    }

    fn open(&self) {
        Files::open(self);
    }

    fn go(&self, path: RemotePath) {
        Files::go(self, path);
    }

    fn go_to_typed(&self, text: &str) {
        Files::go_to_typed(self, text);
    }

    fn go_up(&self) {
        Files::go_up(self);
    }

    fn reload(&self) {
        Files::reload(self);
    }

    fn make_folder(&self, parent: &RemotePath, name: &str) {
        Files::make_folder(self, parent, name);
    }

    fn rename(&self, path: &RemotePath, name: &str) {
        Files::rename(self, path, name);
    }

    fn delete(&self, paths: Vec<RemotePath>) {
        Files::delete(self, paths);
    }

    fn upload(&self, sources: Vec<PathBuf>, folder: &RemotePath) {
        Files::upload(self, sources, folder);
    }

    fn download(&self, sources: Vec<RemotePath>, folder: &Path) {
        Files::download(self, sources, folder);
    }

    fn cancel(&self, id: TransferId) {
        Files::cancel(self, id);
    }

    fn answer(&self, id: TransferId, question: &Arc<Question>, answer: FileAnswer) {
        Files::answer(self, id, question, answer);
    }

    fn clear_finished(&self) {
        Files::clear_finished(self);
    }

    fn dismiss_problem(&self) {
        Files::dismiss_problem(self);
    }
}

/// How the app reaches a session.
pub enum Handle {
    /// A session of the manager.
    Live(SessionId),
    /// A stand-in without a server.
    #[cfg(test)]
    Fake(std::sync::Arc<fake::FakeSession>),
}

/// The name of a tab with a shell on this computer.
const LOCAL_NAME: &str = "Local terminal";

/// A session that the app has open.
pub struct Active {
    pub handle: Handle,
    /// The shell is on this computer. The host, the port, and the user mean nothing
    /// then.
    pub is_local: bool,
    pub host: String,
    pub port: u16,
    pub user: String,
    /// Read once per frame, so that a frame shows one state.
    pub phase: Phase,
    /// How many shells there were. Read together with the phase.
    pub shells: usize,
    /// The saved host this is a session with, as it was when it was opened.
    pub saved: Option<HostProfile>,
}

impl Active {
    pub fn new(handle: Handle, host: &str, port: u16, user: &str) -> Self {
        Self {
            handle,
            is_local: false,
            host: host.to_owned(),
            port,
            user: user.to_owned(),
            phase: Phase::Connecting,
            shells: 0,
            saved: None,
        }
    }

    /// A session with a shell on this computer.
    pub fn local(handle: Handle) -> Self {
        Self {
            is_local: true,
            ..Self::new(handle, "", 0, "")
        }
    }

    /// The name of the saved host, or the address if it is not a saved one.
    pub fn label(&self) -> String {
        match &self.saved {
            Some(host) => host.details().label(),
            None => self.name(),
        }
    }

    /// `user@host`, with the port if it is not the usual one.
    pub fn name(&self) -> String {
        if self.is_local {
            return LOCAL_NAME.to_owned();
        }
        let Self {
            user, host, port, ..
        } = self;
        match port {
            22 => format!("{user}@{host}"),
            _ if host.contains(':') => format!("{user}@[{host}]:{port}"),
            _ => format!("{user}@{host}:{port}"),
        }
    }

    /// Reads the state of the session again.
    pub fn update(&mut self, manager: &SessionManager) {
        match &self.handle {
            Handle::Live(id) => {
                if let Some(session) = manager.get(id) {
                    self.phase = session.state().into();
                    self.shells = session.shells();
                }
            }
            #[cfg(test)]
            Handle::Fake(fake) => {
                self.phase = fake.phase();
                self.shells = fake.shells();
            }
        }
    }

    /// Whether `request` is for the same user on the same server.
    pub fn is_at(&self, request: &ConnectRequest) -> bool {
        !self.is_local
            && (request.host(), request.port(), request.user())
                == (&self.host, self.port, &self.user)
    }

    /// Whether the terminal has something to read.
    pub fn has_text(&self) -> bool {
        self.shells > 0
            || matches!(
                self.phase,
                Phase::Connected | Phase::Finishing(_) | Phase::Over(_)
            )
    }

    /// Starts another shell in the same terminal, once the session is over.
    pub fn connect_again(&mut self, manager: &SessionManager, request: ConnectRequest) {
        match &self.handle {
            Handle::Live(id) => {
                if let Some(session) = manager.get(id) {
                    session.connect_again(request);
                }
            }
            #[cfg(test)]
            Handle::Fake(fake) => fake.connect_again(&request),
        }
        self.update(manager);
    }

    /// Starts another shell on this computer in the same terminal, once the session is
    /// over.
    pub fn open_again(&mut self, manager: &SessionManager) {
        match &self.handle {
            Handle::Live(id) => {
                if let Some(session) = manager.get(id) {
                    session.open_again();
                }
            }
            #[cfg(test)]
            Handle::Fake(fake) => fake.record_wish("open again"),
        }
        self.update(manager);
    }

    /// Does not wait any longer for the next attempt to connect.
    pub fn connect_now(&self, manager: &SessionManager) {
        match &self.handle {
            Handle::Live(id) => {
                if let Some(session) = manager.get(id) {
                    session.connect_now();
                }
            }
            #[cfg(test)]
            Handle::Fake(fake) => fake.record_wish("now"),
        }
    }

    /// Does not connect again, and keeps the text.
    pub fn stop_connecting(&self, manager: &SessionManager) {
        match &self.handle {
            Handle::Live(id) => {
                if let Some(session) = manager.get(id) {
                    session.disconnect();
                }
            }
            #[cfg(test)]
            Handle::Fake(fake) => fake.record_wish("stop"),
        }
    }

    /// Tells the session whether it is on screen.
    pub fn set_shown(&self, manager: &SessionManager, shown: bool) {
        match &self.handle {
            Handle::Live(id) => {
                if let Some(session) = manager.get(id) {
                    session.set_shown(shown);
                }
            }
            #[cfg(test)]
            Handle::Fake(fake) => fake.set_shown(shown),
        }
    }

    /// Whether there was output while the session was not on screen.
    pub fn has_unseen_output(&self, manager: &SessionManager) -> bool {
        match &self.handle {
            Handle::Live(id) => manager.get(id).is_some_and(Session::has_unseen_output),
            #[cfg(test)]
            Handle::Fake(fake) => fake.has_unseen_output(),
        }
    }

    /// Why the last secret could not be saved, once.
    pub fn take_save_problem(&self, manager: &SessionManager) -> Option<SecretError> {
        match &self.handle {
            Handle::Live(id) => manager.get(id).and_then(Session::take_save_problem),
            #[cfg(test)]
            Handle::Fake(fake) => fake.take_save_problem(),
        }
    }

    /// Answers the question for a password or passphrase that is on screen.
    /// `None` refuses it.
    pub fn answer_secret(
        &mut self,
        manager: &SessionManager,
        answer: Option<(SecretString, bool)>,
    ) {
        let Phase::AskSecret(question) = &self.phase else {
            return;
        };
        match &self.handle {
            Handle::Live(id) => {
                let Some(session) = manager.get(id) else {
                    return;
                };
                match answer {
                    Some((secret, save)) => session.answer_secret(question, secret, save),
                    None => session.refuse_secret(question),
                }
            }
            #[cfg(test)]
            Handle::Fake(fake) => fake.answer_secret(answer.map(|(_, save)| save)),
        }
        // The core leaves the question at once; so does the screen.
        self.phase = Phase::LoggingIn;
    }

    /// The terminal and the way to the shell.
    pub fn terminal_host<'a>(
        &'a self,
        manager: &'a SessionManager,
    ) -> Option<&'a dyn TerminalHost> {
        match &self.handle {
            Handle::Live(id) => manager
                .get(id)
                .map(|session: &Session| session as &dyn TerminalHost),
            #[cfg(test)]
            Handle::Fake(fake) => Some(&**fake),
        }
    }

    /// The files of the server.
    pub fn files<'a>(&'a self, manager: &'a SessionManager) -> Option<&'a dyn FilesHost> {
        match &self.handle {
            Handle::Live(id) => manager
                .get(id)
                .map(|session| session.files() as &dyn FilesHost),
            #[cfg(test)]
            Handle::Fake(fake) => Some(&fake.files),
        }
    }

    /// Answers the host key question that is on screen.
    pub fn decide(&mut self, manager: &SessionManager, answer: Answer) {
        let Phase::Confirm(question) = &self.phase else {
            return;
        };
        match &self.handle {
            Handle::Live(id) => {
                let Some(session) = manager.get(id) else {
                    return;
                };
                match answer {
                    // Accepts exactly the key that was shown.
                    Answer::Trust(trust) => session.accept_host_key(question, trust),
                    Answer::Cancel => session.reject_host_key(),
                }
            }
            #[cfg(test)]
            Handle::Fake(fake) => fake.decide(answer),
        }
        // The core leaves the question at once; so does the screen.
        self.phase = Phase::Connecting;
    }

    /// Disconnects and forgets the session.
    pub fn end(self, manager: &mut SessionManager) {
        match self.handle {
            Handle::Live(id) => manager.remove(&id),
            #[cfg(test)]
            Handle::Fake(_) => {}
        }
    }
}

#[cfg(test)]
pub mod fake {
    //! A session without a server, around a real terminal.

    use std::path::{Path, PathBuf};
    use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

    use cairn_core::secrets::SecretError;
    use cairn_core::sftp::{
        Answer as FileAnswer, FilesState, FilesView, Question, RemotePath, Transfer, TransferId,
        TransferState,
    };
    use cairn_core::ssh::ConnectRequest;
    use cairn_core::suggest::{LineHint, Take};
    use cairn_core::terminal::{Palette, Terminal, TerminalSize};
    use cairn_core::theme::Theme;

    use super::{Answer, FilesHost, Phase};
    use crate::terminal_view::TerminalHost;

    /// Something that the app asked of the files.
    #[derive(Debug, Clone, PartialEq)]
    pub enum Call {
        Open,
        Go(RemotePath),
        GoTyped(String),
        GoUp,
        Reload,
        MakeFolder(RemotePath, String),
        Rename(RemotePath, String),
        Delete(Vec<RemotePath>),
        Upload(Vec<PathBuf>, RemotePath),
        Download(Vec<RemotePath>, PathBuf),
        Cancel(TransferId),
        Answer(TransferId, FileAnswer),
        ClearFinished,
        DismissProblem,
    }

    /// Files without a server. Tests set what is shown, and every call is
    /// recorded.
    #[derive(Default)]
    pub struct FakeFiles {
        view: Mutex<FilesView>,
        transfers: Mutex<Vec<Transfer>>,
        calls: Mutex<Vec<Call>>,
    }

    impl FakeFiles {
        pub fn set_view(&self, view: FilesView) {
            *lock(&self.view) = view;
        }

        pub fn set_transfers(&self, transfers: Vec<Transfer>) {
            *lock(&self.transfers) = transfers;
        }

        /// What was asked for since the last call.
        pub fn take_calls(&self) -> Vec<Call> {
            std::mem::take(&mut *lock(&self.calls))
        }

        fn record(&self, call: Call) {
            lock(&self.calls).push(call);
        }
    }

    impl FilesHost for FakeFiles {
        fn view(&self) -> FilesView {
            lock(&self.view).clone()
        }

        fn transfers(&self) -> Vec<Transfer> {
            lock(&self.transfers).clone()
        }

        fn active_transfers(&self) -> usize {
            let transfers = lock(&self.transfers);
            transfers
                .iter()
                .filter(|transfer| !transfer.state.is_over())
                .count()
        }

        /// Like the core, the files are being opened at once.
        fn open(&self) {
            self.record(Call::Open);
            let mut view = lock(&self.view);
            if !matches!(view.state, FilesState::Open) {
                view.state = FilesState::Opening;
            }
        }

        fn go(&self, path: RemotePath) {
            self.record(Call::Go(path));
        }

        fn go_to_typed(&self, text: &str) {
            self.record(Call::GoTyped(text.to_owned()));
        }

        fn go_up(&self) {
            self.record(Call::GoUp);
        }

        fn reload(&self) {
            self.record(Call::Reload);
        }

        fn make_folder(&self, parent: &RemotePath, name: &str) {
            self.record(Call::MakeFolder(parent.clone(), name.to_owned()));
        }

        fn rename(&self, path: &RemotePath, name: &str) {
            self.record(Call::Rename(path.clone(), name.to_owned()));
        }

        fn delete(&self, paths: Vec<RemotePath>) {
            self.record(Call::Delete(paths));
        }

        fn upload(&self, sources: Vec<PathBuf>, folder: &RemotePath) {
            self.record(Call::Upload(sources, folder.clone()));
        }

        fn download(&self, sources: Vec<RemotePath>, folder: &Path) {
            self.record(Call::Download(sources, folder.to_owned()));
        }

        fn cancel(&self, id: TransferId) {
            self.record(Call::Cancel(id));
        }

        /// Like the core, the question is gone at once.
        fn answer(&self, id: TransferId, question: &Arc<Question>, answer: FileAnswer) {
            let mut transfers = lock(&self.transfers);
            let asking = transfers.iter_mut().find(|transfer| {
                transfer.id == id
                    && matches!(&transfer.state, TransferState::Asking(open)
                        if Arc::ptr_eq(open, question))
            });
            if let Some(transfer) = asking {
                transfer.state = TransferState::Running;
                self.record(Call::Answer(id, answer));
            }
        }

        fn clear_finished(&self) {
            self.record(Call::ClearFinished);
            lock(&self.transfers).retain(|transfer| !transfer.state.is_over());
        }

        fn dismiss_problem(&self) {
            self.record(Call::DismissProblem);
            lock(&self.view).problem = None;
        }
    }

    pub struct FakeSession {
        pub files: FakeFiles,
        terminal: Mutex<Terminal>,
        sent: Mutex<Vec<Vec<u8>>>,
        resizes: Mutex<Vec<TerminalSize>>,
        /// What is shown at the prompt.
        pub hint: Mutex<LineHint>,
        decisions: Mutex<Vec<Answer>>,
        phase: Mutex<Phase>,
        shells: Mutex<usize>,
        /// What was asked for about connecting again.
        wishes: Mutex<Vec<String>>,
        /// One entry per answered question: whether to save, or `None` for a
        /// refusal.
        secrets: Mutex<Vec<Option<bool>>>,
        save_problem: Mutex<Option<SecretError>>,
        /// Whether it is on screen, and whether there was output while it was not.
        shown: Mutex<(bool, bool)>,
    }

    fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
        mutex.lock().unwrap_or_else(PoisonError::into_inner)
    }

    impl FakeSession {
        pub fn new(phase: Phase) -> Self {
            let theme = Theme::dark().unwrap();
            let palette = Palette::from(&theme.color.terminal);
            Self {
                files: FakeFiles::default(),
                terminal: Mutex::new(Terminal::new(TerminalSize::default(), 1000, palette)),
                sent: Mutex::default(),
                resizes: Mutex::default(),
                hint: Mutex::default(),
                decisions: Mutex::default(),
                shells: Mutex::new(usize::from(phase == Phase::Connected)),
                wishes: Mutex::default(),
                phase: Mutex::new(phase),
                secrets: Mutex::default(),
                save_problem: Mutex::default(),
                shown: Mutex::new((true, false)),
            }
        }

        /// Output from the pretended server.
        pub fn output(&self, bytes: &[u8]) {
            lock(&self.terminal).advance(bytes);
            let (shown, unseen) = &mut *lock(&self.shown);
            *unseen = !*shown;
        }

        pub fn set_shown(&self, shown: bool) {
            let (is_shown, unseen) = &mut *lock(&self.shown);
            *is_shown = shown;
            *unseen &= !shown;
        }

        pub fn is_shown(&self) -> bool {
            lock(&self.shown).0
        }

        pub fn has_unseen_output(&self) -> bool {
            lock(&self.shown).1
        }

        /// What was sent to the shell since the last call, joined.
        pub fn take_sent(&self) -> Vec<u8> {
            std::mem::take(&mut *lock(&self.sent)).concat()
        }

        pub fn resizes(&self) -> Vec<TerminalSize> {
            lock(&self.resizes).clone()
        }

        pub fn decisions(&self) -> Vec<Answer> {
            lock(&self.decisions).clone()
        }

        /// Records the answer and, like the core, leaves the question at once.
        pub fn decide(&self, answer: Answer) {
            lock(&self.decisions).push(answer);
            self.set_phase(Phase::Connecting);
        }

        pub fn secret_answers(&self) -> Vec<Option<bool>> {
            lock(&self.secrets).clone()
        }

        /// Records the answer and, like the core, leaves the question at once.
        pub fn answer_secret(&self, save: Option<bool>) {
            lock(&self.secrets).push(save);
            self.set_phase(Phase::LoggingIn);
        }

        pub fn fail_to_save(&self, problem: SecretError) {
            *lock(&self.save_problem) = Some(problem);
        }

        pub fn take_save_problem(&self) -> Option<SecretError> {
            lock(&self.save_problem).take()
        }

        pub fn phase(&self) -> Phase {
            lock(&self.phase).clone()
        }

        /// Every time that it is connected there is another shell.
        pub fn set_phase(&self, phase: Phase) {
            let mut current = lock(&self.phase);
            if phase == Phase::Connected && *current != phase {
                *lock(&self.shells) += 1;
            }
            *current = phase;
        }

        pub fn shells(&self) -> usize {
            *lock(&self.shells)
        }

        pub fn record_wish(&self, wish: &str) {
            lock(&self.wishes).push(wish.to_owned());
        }

        /// What was asked for since the last call.
        pub fn take_wishes(&self) -> Vec<String> {
            std::mem::take(&mut *lock(&self.wishes))
        }

        pub fn connect_again(&self, request: &ConnectRequest) {
            self.record_wish(&format!("again {}@{}", request.user(), request.host()));
            self.set_phase(Phase::Connecting);
        }
    }

    impl TerminalHost for FakeSession {
        fn terminal(&self) -> MutexGuard<'_, Terminal> {
            lock(&self.terminal)
        }

        fn send(&self, input: Vec<u8>) {
            lock(&self.sent).push(input);
        }

        fn resize(&self, size: TerminalSize) {
            lock(&self.resizes).push(size);
            lock(&self.terminal).resize(size);
        }

        fn line_hint(&self) -> LineHint {
            lock(&self.hint).clone()
        }

        fn take_suggestion(&self, take: Take) -> bool {
            let suggestion = lock(&self.hint).suggestion.take();
            let has_any = suggestion.is_some();
            if let Some(text) = suggestion {
                lock(&self.sent).push(format!("{take:?}:{text}").into_bytes());
            }
            has_any
        }
    }
}
