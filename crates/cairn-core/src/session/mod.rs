//! Running sessions. Each session is a task with its own terminal; the front
//! end talks to it through a [`Session`] and never waits for the network.

mod attempts;
#[cfg(feature = "local-shell")]
mod local;
mod login;
mod question;
mod task;

use std::collections::HashMap;
use std::fmt;
use std::io;
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use tokio::runtime::{Builder, Runtime};
use tokio::sync::{Notify, mpsc, oneshot, watch};

pub use question::{AskReason, HostKeyQuestion, SecretQuestion, Trust};

use crate::hosts::HostId;
use crate::known_hosts::KnownHosts;
#[cfg(feature = "local-shell")]
use crate::local::{LocalError, LocalShell};
use crate::secrets::{SecretError, SecretId, SecretStatus, SecretStore, Vault};
use crate::sftp::{self, Files};
use crate::ssh::{ConnectError, ConnectRequest, Credentials, SecretString};
use crate::suggest::{CommandOptions, Commands, CommandsError, Guide, LineHint, Take};
use crate::terminal::{CommandLine, Palette, Terminal, TerminalSize};

/// How long ending the app may wait for transfers.
const STOP_TIMEOUT: Duration = Duration::from_secs(3);

/// How long commands are collected before they are written to disk together.
const SAVE_DELAY: Duration = Duration::from_secs(1);

/// Called from any thread when a session has something new to show. A session
/// that is not on screen calls it less often, see [`Session::set_shown`].
pub type Wake = Arc<dyn Fn() + Send + Sync>;

/// Identifies a session for as long as the app runs.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct SessionId(String);

impl fmt::Display for SessionId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// The terminal a session starts with.
#[derive(Debug, Clone)]
pub struct TerminalOptions {
    /// The visible size.
    pub size: TerminalSize,
    /// How many lines are kept after they scroll out of view.
    pub scrollback: usize,
    /// The colors.
    pub palette: Palette,
}

/// What a session is doing.
#[derive(Debug, Clone)]
pub enum SessionState {
    /// Reaching the server.
    Connecting,
    /// Waiting for [`Session::accept_host_key`] or [`Session::reject_host_key`].
    ConfirmHostKey(Arc<HostKeyQuestion>),
    /// Proving who the user is.
    LoggingIn,
    /// Waiting for [`Session::answer_secret`]. The server may end the connection
    /// if this takes minutes.
    AskSecret(Arc<SecretQuestion>),
    /// The shell is running.
    Connected,
    /// The shell has ended, and the connection stays until the transfers of
    /// [`Session::files`] are done.
    Finishing {
        /// The exit status, if the server sent one.
        status: Option<u32>,
        /// As in [`CloseReason::Exited`].
        was_killed: bool,
    },
    /// The connection was lost. Cairn connects again by itself, which it only does
    /// for saved hosts. [`Session::connect_now`] does not wait, and
    /// [`Session::disconnect`] stops it.
    Waiting(Waiting),
    /// The session is over. Its terminal can still be read, and
    /// [`Session::connect_again`] starts another shell in it.
    Closed(CloseReason),
}

/// The time until Cairn connects again.
#[derive(Debug, Clone)]
pub struct Waiting {
    /// Why there is no connection now.
    pub error: Arc<ConnectError>,
    /// When the next attempt starts.
    pub until: Instant,
}

/// Why a session is over.
#[derive(Debug, Clone)]
pub enum CloseReason {
    /// The user disconnected.
    ByUser,
    /// The shell ended.
    Exited {
        /// The exit status, if the server sent one.
        status: Option<u32>,
        /// Another program, or the server, ended it with a signal.
        was_killed: bool,
    },
    /// The session never got as far as a shell.
    Failed(Arc<ConnectError>),
    /// The connection broke while the shell was running.
    Lost(Arc<ConnectError>),
    /// There was a shell before, but no new one could be started.
    NotRestored(Arc<ConnectError>),
    /// The shell on this computer did not start.
    #[cfg(feature = "local-shell")]
    NotStarted(Arc<LocalError>),
}

/// How a session that is over starts another shell.
enum Again {
    /// Takes the next connection.
    Server(mpsc::UnboundedSender<ConnectRequest>),
    #[cfg(feature = "local-shell")]
    Local(mpsc::UnboundedSender<()>),
}

/// Starts sessions and keeps track of them.
pub struct SessionManager {
    /// Taken only when the manager is dropped.
    runtime: Option<Runtime>,
    sessions: HashMap<SessionId, Session>,
    started: u64,
    known_hosts: Arc<KnownHosts>,
    vault: Arc<Vault>,
    commands: Arc<Commands>,
    wake: Wake,
}

impl SessionManager {
    /// Prepares the background threads. `known_hosts` decides which servers are
    /// trusted without a question. `secrets` keeps the passwords of saved hosts.
    /// `wake` should return quickly.
    ///
    /// # Errors
    ///
    /// Fails if the operating system cannot provide the threads.
    pub fn new(
        known_hosts: KnownHosts,
        secrets: Arc<dyn SecretStore>,
        wake: Wake,
    ) -> io::Result<Self> {
        let runtime = Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("cairn-session")
            .enable_all()
            .build()?;
        let vault = Arc::new(Vault::new(secrets));
        Ok(Self {
            runtime: Some(runtime),
            sessions: HashMap::new(),
            started: 0,
            known_hosts: Arc::new(known_hosts),
            commands: Arc::new(Commands::new(None, Arc::clone(&vault))),
            vault,
            wake,
        })
    }

    /// Remembers the commands of saved hosts in `dir`, encrypted. Without this they
    /// are forgotten when the manager is dropped. Call it before opening sessions.
    #[must_use]
    pub fn remember_commands_in(mut self, dir: PathBuf) -> Self {
        self.commands = Arc::new(Commands::new(Some(dir), Arc::clone(&self.vault)));
        self
    }

    /// Changes what is suggested and remembered. Whether fish is started matters for
    /// shells that start after this.
    pub fn set_command_options(&self, options: CommandOptions) {
        self.commands.set_options(options);
    }

    /// Why commands are forgotten when Cairn closes, although they should not be.
    pub fn commands_problem(&self) -> Option<Arc<CommandsError>> {
        self.commands.problem()
    }

    /// Forgets the commands of a saved host, also on disk.
    /// [`SessionManager::commands_problem`] tells if that did not work.
    pub fn forget_commands(&self, host: &HostId) {
        self.commands.forget(host);
        let host = host.clone();
        self.with_commands(|commands| async move { commands.delete(&host).await });
    }

    /// Forgets the commands of all hosts, also on disk, and their key.
    pub fn forget_all_commands(&self) {
        self.commands.forget_all();
        self.with_commands(|commands| async move { commands.delete_all().await });
    }

    fn with_commands<F: Future<Output = ()> + Send + 'static>(
        &self,
        work: impl FnOnce(Arc<Commands>) -> F,
    ) {
        if let Some(runtime) = &self.runtime {
            let work = work(Arc::clone(&self.commands));
            let wake = Arc::clone(&self.wake);
            runtime.spawn(async move {
                work.await;
                wake();
            });
        }
    }

    /// Writes the last commands. Cairn does not wait long for that.
    fn save_commands(&self) {
        let Some(runtime) = self
            .runtime
            .as_ref()
            .filter(|_| self.commands.has_changes())
        else {
            return;
        };
        let (done, is_done) = std::sync::mpsc::channel();
        let commands = Arc::clone(&self.commands);
        runtime.spawn(async move {
            commands.save_all().await;
            let _ = done.send(());
        });
        let _ = is_done.recv_timeout(STOP_TIMEOUT);
    }

    /// Starts connecting and returns at once.
    pub fn open(&mut self, request: ConnectRequest, options: TerminalOptions) -> SessionId {
        self.started += 1;
        let id = SessionId(format!("session-{}", self.started));

        let (input, inputs) = mpsc::unbounded_channel();
        let (size, sizes) = watch::channel(options.size);
        let (disconnect, disconnected) = watch::channel(false);
        let (again, requests) = mpsc::unbounded_channel();
        let host = match &request.credentials {
            Credentials::Saved(profile) => Some(profile.id()),
            _ => None,
        };
        let (known, is_new) = self.commands.of(host);
        if is_new {
            let known = Arc::clone(&known);
            self.with_commands(|commands| async move { commands.load(&known).await });
        }
        let shared = Arc::new(Shared::new(
            options,
            Arc::clone(&self.wake),
            Arc::clone(&self.commands),
            Guide::new(known),
        ));
        let (files, service) = sftp::channel(Arc::clone(&self.wake));
        let channels = task::Channels {
            replies: input.clone(),
            inputs,
            sizes,
            disconnected,
            requests,
            files: service,
        };
        if let Some(runtime) = &self.runtime {
            let known_hosts = Arc::clone(&self.known_hosts);
            runtime.spawn(task::run(
                Arc::clone(&shared),
                known_hosts,
                Arc::clone(&self.vault),
                request,
                channels,
            ));
        }

        let session = Session {
            shared,
            input,
            size,
            disconnect,
            again: Again::Server(again),
            files,
        };
        self.sessions.insert(id.clone(), session);
        id
    }

    /// Starts a shell on this computer and returns at once. The session has no host
    /// key, no login, and no files, and its commands are neither suggested nor
    /// remembered.
    #[cfg(feature = "local-shell")]
    pub fn open_local(&mut self, shell: LocalShell, options: TerminalOptions) -> SessionId {
        self.started += 1;
        let id = SessionId(format!("session-{}", self.started));

        let (input, inputs) = mpsc::unbounded_channel();
        let (size, sizes) = watch::channel(options.size);
        let (disconnect, disconnected) = watch::channel(false);
        let (again, requests) = mpsc::unbounded_channel();
        let (known, _) = self.commands.of(None);
        let shared = Arc::new(Shared::new(
            options,
            Arc::clone(&self.wake),
            Arc::clone(&self.commands),
            Guide::new(known),
        ));
        let (files, _) = sftp::channel(Arc::clone(&self.wake));
        let channels = local::Channels {
            replies: input.clone(),
            inputs,
            sizes,
            disconnected,
            requests,
        };
        if let Some(runtime) = &self.runtime {
            runtime.spawn(local::run(Arc::clone(&shared), shell, channels));
        }

        let session = Session {
            shared,
            input,
            size,
            disconnect,
            again: Again::Local(again),
            files,
        };
        self.sessions.insert(id.clone(), session);
        id
    }

    /// Whether a secret is saved, without waiting for the keychain. The first
    /// call for a secret starts looking; [`Wake`] is called when it is known.
    pub fn secret_status(&self, id: &SecretId) -> SecretStatus {
        self.vault.status(id).unwrap_or_else(|| {
            self.with_vault(id.clone(), |vault, id| async move {
                // The vault remembers the result, also a failure.
                let _ = vault.read(&id).await;
            });
            SecretStatus::Checking
        })
    }

    /// Makes [`SessionManager::secret_status`] look again if the last lookup
    /// failed, for example because the keychain was locked.
    pub fn retry_secret_status(&self, id: &SecretId) {
        self.vault.forget_failure(id);
    }

    /// Why secrets could not be deleted since the last call. Tell the user: a
    /// secret that they wanted gone may still be in the keychain.
    pub fn take_forget_problems(&self) -> Vec<SecretError> {
        self.vault.take_not_deleted()
    }

    /// Deletes secrets. [`SessionManager::secret_status`] and
    /// [`SessionManager::take_forget_problems`] tell how it went.
    pub fn forget_secrets(&self, ids: Vec<SecretId>) {
        for id in ids {
            self.with_vault(id, |vault, id| async move {
                let _ = vault.delete(&id).await;
            });
        }
    }

    fn with_vault<F: Future<Output = ()> + Send + 'static>(
        &self,
        id: SecretId,
        work: impl FnOnce(Arc<Vault>, SecretId) -> F + Send + 'static,
    ) {
        let Some(runtime) = &self.runtime else {
            return;
        };
        let work = work(Arc::clone(&self.vault), id);
        let wake = Arc::clone(&self.wake);
        runtime.spawn(async move {
            work.await;
            wake();
        });
    }

    /// Ends the sessions that still copy files, and waits a moment so that they can
    /// remove what is not complete.
    fn stop_transfers(&self) {
        let busy: Vec<&Session> = self
            .sessions
            .values()
            .filter(|session| session.files.active_transfers() > 0)
            .collect();
        for session in &busy {
            session.disconnect();
        }
        let deadline = Instant::now() + STOP_TIMEOUT;
        let is_busy = |session: &&Session| session.files.active_transfers() > 0;
        while busy.iter().any(is_busy) && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// The session with this id.
    pub fn get(&self, id: &SessionId) -> Option<&Session> {
        self.sessions.get(id)
    }

    /// Disconnects a session and forgets it.
    pub fn remove(&mut self, id: &SessionId) {
        if let Some(session) = self.sessions.remove(id) {
            session.disconnect();
        }
    }
}

impl Drop for SessionManager {
    fn drop(&mut self) {
        self.stop_transfers();
        self.save_commands();
        // The default would wait for tasks that do not end by themselves.
        // Their connections close with them.
        if let Some(runtime) = self.runtime.take() {
            runtime.shutdown_background();
        }
    }
}

/// The front end's side of a session. No method waits for the network.
pub struct Session {
    shared: Arc<Shared>,
    input: mpsc::UnboundedSender<Vec<u8>>,
    size: watch::Sender<TerminalSize>,
    disconnect: watch::Sender<bool>,
    again: Again,
    files: Files,
}

impl Session {
    /// What the session is doing now.
    pub fn state(&self) -> SessionState {
        self.shared.status().state.clone()
    }

    /// The terminal. Do not hold on to it: output waits meanwhile.
    pub fn terminal(&self) -> MutexGuard<'_, Terminal> {
        self.shared.terminal()
    }

    /// Continues connecting to the server that `question` is about. Does nothing
    /// if the session is not waiting for an answer to exactly this question, or
    /// if [`HostKeyQuestion::allows`] says that `trust` is no answer to it.
    pub fn accept_host_key(&self, question: &HostKeyQuestion, trust: Trust) {
        if question.allows(trust) {
            self.shared
                .answer(Some(trust), |shown| shown.is_same(question));
        }
    }

    /// Refuses the presented host key, which ends the session.
    pub fn reject_host_key(&self) {
        self.shared.answer(None, |_| true);
    }

    /// Answers `question` with a password or passphrase. It is saved if `save` is
    /// set and the login succeeds. Does nothing if the session is not waiting for
    /// an answer to exactly this question.
    pub fn answer_secret(&self, question: &Arc<SecretQuestion>, secret: SecretString, save: bool) {
        self.shared.answer_secret(question, Some((secret, save)));
    }

    /// Ends the login instead of answering `question`.
    pub fn refuse_secret(&self, question: &Arc<SecretQuestion>) {
        self.shared.answer_secret(question, None);
    }

    /// Why the last secret could not be saved, once.
    pub fn take_save_problem(&self) -> Option<SecretError> {
        self.shared.status().save_problem.take()
    }

    /// Tells whether the session is on screen, which it is at first. The output of
    /// a hidden session calls [`Wake`] only once until it is shown, so that a busy
    /// program that nobody sees costs no drawing. Questions and changes of
    /// [`Session::state`] always call it.
    ///
    /// Call this before drawing the terminal, so that the drawing has all output
    /// that came without a call.
    pub fn set_shown(&self, shown: bool) {
        self.shared.set_shown(shown);
        self.files.set_shown(shown);
    }

    /// Whether there was output since the session was hidden.
    pub fn has_unseen_output(&self) -> bool {
        self.shared.status().unseen_output
    }

    /// Sends bytes to the shell. They are dropped if none is running.
    pub fn send(&self, input: Vec<u8>) {
        if !input.is_empty() && matches!(self.shared.status().state, SessionState::Connected) {
            self.shared.terminal().before_input(&input);
            // Fails only if the session has just ended.
            let _ = self.input.send(input);
        }
    }

    /// What to show at the line that the user types. Nothing is suggested while the
    /// user looks back or has selected something.
    pub fn line_hint(&self) -> LineHint {
        self.typed_line()
            .map_or_else(LineHint::default, |(line, options)| {
                self.shared.guide().hint(&line, options)
            })
    }

    /// Types what [`Session::line_hint`] suggests, or its next word. It never presses
    /// Enter. Returns `false` if there is nothing to take.
    pub fn take_suggestion(&self, take: Take) -> bool {
        let text = self
            .typed_line()
            .and_then(|(line, options)| self.shared.guide().take(&line, options, take));
        match text {
            Some(text) => {
                self.send(text.into_bytes());
                true
            }
            None => false,
        }
    }

    fn typed_line(&self) -> Option<(CommandLine, CommandOptions)> {
        if !matches!(self.shared.status().state, SessionState::Connected) {
            return None;
        }
        let mut options = self.shared.commands.options();
        let terminal = self.shared.terminal();
        options.suggest &= !(terminal.is_scrolled_back() || terminal.has_selection());
        Some((terminal.command_line()?, options))
    }

    /// Changes the size of the terminal here and for the shell. With a shell on this
    /// computer it takes a moment, because both have to change together.
    pub fn resize(&self, size: TerminalSize) {
        let changed = self.size.send_if_modified(|current| {
            let changed = *current != size;
            *current = size;
            changed
        });
        if changed && !self.is_local() {
            self.terminal().resize(size);
        }
    }

    /// Whether the shell is one on this computer.
    fn is_local(&self) -> bool {
        #[cfg(feature = "local-shell")]
        let is_local = matches!(self.again, Again::Local(_));
        #[cfg(not(feature = "local-shell"))]
        let is_local = false;
        is_local
    }

    /// The files on the server. They can be opened once the shell is running.
    pub fn files(&self) -> &Files {
        &self.files
    }

    /// Ends the session. Its terminal can still be read. While it connects again,
    /// this only stops that, and [`SessionState::Closed`] keeps the older reason.
    pub fn disconnect(&self) {
        self.disconnect.send_replace(true);
    }

    /// How many shells there were, with the one that is running. Without any, the
    /// terminal has nothing to read. What is meant for one shell, such as a paste
    /// that waits for the user, must not go to the next.
    pub fn shells(&self) -> usize {
        self.shared.status().shells
    }

    /// Connects again once the session is over. The new shell gets the same
    /// terminal, below what is there. Everything is checked as for a new session,
    /// the host key first. Does nothing if the session is not over, or if it is on
    /// this computer.
    pub fn connect_again(&self, request: ConnectRequest) {
        match &self.again {
            Again::Server(again) => {
                if self.starts_over() {
                    // Fails only if the app is ending.
                    let _ = again.send(request);
                }
            }
            #[cfg(feature = "local-shell")]
            Again::Local(_) => {}
        }
    }

    /// Starts another shell on this computer once the one before is over. The text
    /// stays, but Windows moves it up into the history. Does nothing if the session is not over, or if it is with a server.
    #[cfg(feature = "local-shell")]
    pub fn open_again(&self) {
        if let Again::Local(again) = &self.again
            && self.starts_over()
        {
            // Fails only if the app is ending.
            let _ = again.send(());
        }
    }

    /// Leaves the end behind. Returns `false` if the session is not over.
    fn starts_over(&self) -> bool {
        {
            let mut status = self.shared.status();
            if !matches!(status.state, SessionState::Closed(_)) {
                return false;
            }
            // At once, so that a front end never asks twice.
            status.state = SessionState::Connecting;
        }
        self.disconnect.send_replace(false);
        true
    }

    /// Does not wait any longer in [`SessionState::Waiting`].
    pub fn connect_now(&self) {
        if matches!(self.shared.status().state, SessionState::Waiting(_)) {
            self.shared.hurry.notify_one();
        }
    }
}

/// What the front end and the task of a session share.
struct Shared {
    status: Mutex<Status>,
    terminal: Mutex<Terminal>,
    /// The user does not want to wait for the next attempt.
    hurry: Notify,
    wake: Wake,
    commands: Arc<Commands>,
    guide: Mutex<Guide>,
}

struct Status {
    state: SessionState,
    /// Takes the answer to the open question, if there is one.
    pending: Option<Pending>,
    save_problem: Option<SecretError>,
    /// The session is on screen.
    shown: bool,
    /// There was output while it was not. Never set while it is shown.
    unseen_output: bool,
    /// See [`Session::shells`].
    shells: usize,
    /// The user was asked something during this attempt to connect.
    asked: bool,
}

/// Where the answer to a question goes. `None` means no.
enum Pending {
    HostKey(oneshot::Sender<Option<Trust>>),
    Secret(oneshot::Sender<Option<(SecretString, bool)>>),
}

impl Shared {
    fn new(options: TerminalOptions, wake: Wake, commands: Arc<Commands>, guide: Guide) -> Self {
        Self {
            status: Mutex::new(Status {
                state: SessionState::Connecting,
                pending: None,
                save_problem: None,
                shown: true,
                unseen_output: false,
                shells: 0,
                asked: false,
            }),
            terminal: Mutex::new(Terminal::new(
                options.size,
                options.scrollback,
                options.palette,
            )),
            hurry: Notify::new(),
            wake,
            commands,
            guide: Mutex::new(guide),
        }
    }

    // A panic elsewhere does not make the data unusable: the worst case is a
    // terminal that shows part of the last output.
    fn status(&self) -> MutexGuard<'_, Status> {
        self.status.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn terminal(&self) -> MutexGuard<'_, Terminal> {
        self.terminal.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn guide(&self) -> MutexGuard<'_, Guide> {
        self.guide.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Remembers the commands that the last output was about.
    fn follow_commands(&self) {
        let (entered, answered) = {
            let mut terminal = self.terminal();
            (terminal.take_entered(), terminal.take_answered())
        };
        if entered.is_empty() && answered.is_empty() || !self.commands.options().remember {
            return;
        }
        let known = {
            let guide = self.guide();
            let mut has_changed = false;
            for answered in &answered {
                has_changed |= guide.heard(answered);
            }
            for command in &entered {
                has_changed |= guide.ran(command);
            }
            if !has_changed {
                return;
            }
            Arc::clone(guide.commands())
        };
        if known.is_saving.swap(true, Ordering::Relaxed) {
            return;
        }
        let commands = Arc::clone(&self.commands);
        tokio::spawn(async move {
            tokio::time::sleep(SAVE_DELAY).await;
            known.is_saving.store(false, Ordering::Relaxed);
            commands.save(&known).await;
        });
    }

    /// Changes the state, unless the session is already over.
    fn set_state(&self, state: SessionState) {
        {
            let mut status = self.status();
            if matches!(status.state, SessionState::Closed(_)) {
                return;
            }
            status.state = state;
            // A question that is still open counts as refused.
            status.pending = None;
        }
        (self.wake)();
    }

    /// Shows the question and waits for the user. `None` means no.
    async fn ask(&self, question: Arc<HostKeyQuestion>) -> Option<Trust> {
        let answer = {
            let mut status = self.status();
            if matches!(status.state, SessionState::Closed(_)) {
                return None;
            }
            let (decision, answer) = oneshot::channel();
            status.state = SessionState::ConfirmHostKey(question);
            status.asked = true;
            status.pending = Some(Pending::HostKey(decision));
            answer
        };
        (self.wake)();
        answer.await.ok().flatten()
    }

    /// Answers the open question if `is_meant` says it is the right one.
    fn answer(&self, trust: Option<Trust>, is_meant: impl FnOnce(&HostKeyQuestion) -> bool) {
        let mut status = self.status();
        let SessionState::ConfirmHostKey(question) = &status.state else {
            return;
        };
        if !is_meant(question) {
            return;
        }
        if let Some(Pending::HostKey(decision)) = status.pending.take() {
            // At once, so that a front end never shows an answered question.
            status.state = SessionState::Connecting;
            // Fails only if the session has just ended.
            let _ = decision.send(trust);
        }
    }

    /// Asks for a password or passphrase and waits for the user. `None` means
    /// that there is no answer.
    async fn ask_secret(&self, question: SecretQuestion) -> Option<(SecretString, bool)> {
        let answer = {
            let mut status = self.status();
            if matches!(status.state, SessionState::Closed(_)) {
                return None;
            }
            let (decision, answer) = oneshot::channel();
            status.state = SessionState::AskSecret(Arc::new(question));
            status.asked = true;
            status.pending = Some(Pending::Secret(decision));
            answer
        };
        (self.wake)();
        answer.await.ok().flatten()
    }

    fn answer_secret(&self, question: &Arc<SecretQuestion>, answer: Option<(SecretString, bool)>) {
        let mut status = self.status();
        // The very same question, because the next one may ask for another try.
        if !matches!(&status.state, SessionState::AskSecret(open) if Arc::ptr_eq(open, question)) {
            return;
        }
        if let Some(Pending::Secret(decision)) = status.pending.take() {
            status.state = SessionState::LoggingIn;
            // Fails only if the session has just ended.
            let _ = decision.send(answer);
        }
    }

    fn set_shown(&self, shown: bool) {
        let mut status = self.status();
        status.shown = shown;
        if shown {
            status.unseen_output = false;
        }
    }

    /// Tells the front end about output that the terminal has taken in, unless the
    /// session is hidden and it knows already.
    fn output_arrived(&self) {
        let known = {
            let mut status = self.status();
            let known = status.unseen_output;
            status.unseen_output = !status.shown;
            known
        };
        if !known {
            (self.wake)();
        }
    }

    fn report_save_problem(&self, problem: SecretError) {
        self.status().save_problem = Some(problem);
        (self.wake)();
    }
}

#[cfg(test)]
mod tests;
