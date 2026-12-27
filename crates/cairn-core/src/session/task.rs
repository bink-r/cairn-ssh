//! The task behind a session.

use std::convert::Infallible;
use std::future::pending;
use std::sync::Arc;
use std::time::Duration;

use tokio::sync::{mpsc, watch};
use tokio::task::{spawn_blocking, yield_now};
use tokio::time::{Instant, sleep, sleep_until};

use super::attempts::Attempts;
use super::login::Prepared;
use super::{CloseReason, HostKeyQuestion, SessionState, Shared, Trust, Waiting};
use crate::known_hosts::{Check, KnownHosts};
use crate::secrets::Vault;
use crate::sftp;
use crate::ssh::{
    Answer, ConnectError, ConnectRequest, Connection, Credentials, HostKey, Shell, ShellOutput,
    ShellReader, ShellWriter,
};
use crate::suggest::{PROBE, Programs};
use crate::terminal::TerminalSize;

/// How much output is processed before the front end gets a turn at the
/// terminal. Small, because a few bytes can ask for a lot of work.
const PARSE_CHUNK_BYTES: usize = 4 * 1024;

/// How long transfers may take to clean up when the user ends the session.
const CLEANUP_TIMEOUT: Duration = Duration::from_secs(3);

/// A connection that lasted this long was good. One that breaks sooner counts as
/// another failed attempt, or a server that hangs up would be asked for ever.
const GOOD_AFTER: Duration = Duration::from_secs(30);

/// How long the shell may be held up by the question which programs there are.
const PROBE_TIMEOUT: Duration = Duration::from_secs(2);

/// How long the server gets to end that question if there was no answer in time, and
/// how often to try the shell meanwhile.
const PROBE_END: Duration = Duration::from_secs(5);
const SHELL_RETRY: Duration = Duration::from_millis(200);

/// The most that is read as the answer to it.
const PROBE_LIMIT: usize = 1024 * 1024;

/// Starts fish as a login shell. Every shell that is common on servers understands
/// this.
const START_FISH: &str = "exec fish -l";

/// Stands between the output of two shells.
const CONNECTED_AGAIN: &str = "\u{2500}\u{2500}\u{2500} Connected again \u{2500}\u{2500}\u{2500}";

/// What the front end sends to the task.
pub(super) struct Channels {
    /// Queues what the terminal answers to the program, behind the input.
    pub(super) replies: mpsc::UnboundedSender<Vec<u8>>,
    pub(super) inputs: mpsc::UnboundedReceiver<Vec<u8>>,
    pub(super) sizes: watch::Receiver<TerminalSize>,
    pub(super) disconnected: watch::Receiver<bool>,
    /// Another connection, once the session is over.
    pub(super) requests: mpsc::UnboundedReceiver<ConnectRequest>,
    pub(super) files: sftp::Service,
}

/// Runs a session until the front end drops it.
pub(super) async fn run(
    shared: Arc<Shared>,
    known_hosts: Arc<KnownHosts>,
    vault: Arc<Vault>,
    mut request: ConnectRequest,
    mut channels: Channels,
) {
    let mut before = None;
    loop {
        let reason = keep(
            &shared,
            &known_hosts,
            &vault,
            request,
            &mut channels,
            before,
        )
        .await;
        shared.set_state(SessionState::Closed(reason.clone()));
        before = Some(reason);
        match channels.requests.recv().await {
            Some(next) => request = next,
            None => return,
        }
    }
}

/// Connects, and connects to a saved host again whenever the connection is lost.
/// Returns why it ended for good. `before` is why the shell before it ended.
async fn keep(
    shared: &Arc<Shared>,
    known_hosts: &Arc<KnownHosts>,
    vault: &Vault,
    request: ConnectRequest,
    channels: &mut Channels,
    mut before: Option<CloseReason>,
) -> CloseReason {
    // Anything else can only be repeated by keeping what the user typed.
    let again = matches!(request.credentials, Credentials::Saved(_)).then(|| request.clone());
    let mut attempts = Attempts::default();
    let mut is_restoring = false;
    let mut request = request;
    loop {
        shared.status().asked = false;
        let (reason, lasted) = once(shared, known_hosts, vault, request, channels).await;

        let error = match &reason {
            CloseReason::Lost(error) => {
                if lasted.is_some_and(|lasted| lasted >= GOOD_AFTER) {
                    attempts = Attempts::default();
                }
                before = Some(reason.clone());
                Some(error)
            }
            // Never after a refusal, which would not change. Nor once the user was
            // asked something: they are there and can decide.
            CloseReason::Failed(error)
                if is_restoring && error.may_pass() && !shared.status().asked =>
            {
                Some(error)
            }
            _ => None,
        };
        let next = match (error, &again) {
            (Some(error), Some(again)) => attempts
                .next()
                .map(|wait| (Arc::clone(error), again.clone(), wait)),
            _ => None,
        };
        let Some((error, next, wait)) = next else {
            return if lasted.is_some() || shared.status().shells == 0 {
                reason
            } else {
                not_restored(reason, before)
            };
        };

        let until = Instant::now() + wait;
        shared.set_state(SessionState::Waiting(Waiting {
            error,
            until: until.into_std(),
        }));
        let mut disconnected = channels.disconnected.clone();
        tokio::select! {
            () = sleep_until(until) => {}
            () = shared.hurry.notified() => {}
            () = requested(&mut disconnected) => return before.unwrap_or(CloseReason::ByUser),
        }
        shared.set_state(SessionState::Connecting);
        is_restoring = true;
        request = next;
    }
}

/// What to say when there is no new shell in a terminal that had one.
fn not_restored(reason: CloseReason, before: Option<CloseReason>) -> CloseReason {
    match reason {
        CloseReason::Failed(error) if !matches!(*error, ConnectError::LoginCanceled) => {
            CloseReason::NotRestored(error)
        }
        // The user stopped it, so all is as it was.
        reason => before.unwrap_or(reason),
    }
}

/// Connects once and runs the shell until it ends. Also returns how long there was
/// a shell, if there was one.
async fn once(
    shared: &Arc<Shared>,
    known_hosts: &Arc<KnownHosts>,
    vault: &Vault,
    request: ConnectRequest,
    channels: &mut Channels,
) -> (CloseReason, Option<Duration>) {
    let mut disconnected = channels.disconnected.clone();
    let started = tokio::select! {
        started = start(shared, known_hosts, vault, request, channels) => started,
        // Dropping the attempt also closes its connection.
        () = requested(&mut disconnected) => return (CloseReason::ByUser, None),
    };
    let (connection, shell, is_fish) = match started {
        Ok(started) => started,
        Err(error) => return (CloseReason::Failed(Arc::new(error)), None),
    };

    // What was typed for the shell before must not reach this one.
    while channels.inputs.try_recv().is_ok() {}
    let is_first = {
        let mut status = shared.status();
        status.shells += 1;
        status.shells == 1
    };
    if !is_first {
        shared.terminal().start_over(CONNECTED_AGAIN);
    }
    if is_fish {
        // It suggests and remembers commands itself.
        shared.terminal().ignore_commands();
    }
    let since = Instant::now();
    shared.set_state(SessionState::Connected);
    let Shell { mut reader, writer } = shell;
    let transfers = channels.files.watch();
    let end = {
        let files = channels.files.run(|| Box::pin(connection.open_files()));
        // Outlives the shell, so that transfers can go on.
        tokio::pin!(files);
        // Reading and writing must not wait for each other: a program may refuse
        // input until its output is read.
        let end = tokio::select! {
            output = show_output(shared, &mut reader, &channels.replies) => Some(output),
            never = send_input(&writer, &mut channels.inputs) => match never {},
            never = send_sizes(&writer, &mut channels.sizes) => match never {},
            never = &mut files => match never {},
            () = requested(&mut disconnected) => None,
        };
        let mut is_wanted = end.is_some();
        if let Some(End::Exited { status, was_killed }) = end
            && transfers.is_active()
        {
            shared.set_state(SessionState::Finishing { status, was_killed });
            tokio::select! {
                never = &mut files => match never {},
                () = transfers.idle() => {}
                () = requested(&mut disconnected) => is_wanted = false,
            }
        }
        if !is_wanted && transfers.is_active() {
            // Gives them a moment to remove what is not complete.
            transfers.cancel_all();
            tokio::select! {
                never = &mut files => match never {},
                () = transfers.idle() => {}
                () = sleep(CLEANUP_TIMEOUT) => {}
            }
        }
        match end {
            Some(end) if is_wanted => Some(end),
            _ => None,
        }
    };
    transfers.end();
    let reason = match end {
        None => {
            connection.close().await;
            CloseReason::ByUser
        }
        Some(End::Exited { status, was_killed }) => {
            connection.close().await;
            CloseReason::Exited { status, was_killed }
        }
        Some(End::Lost) => CloseReason::Lost(Arc::new(connection.into_error().await)),
    };
    (reason, Some(since.elapsed()))
}

/// Connects, logs in, and starts the shell. Also tells whether that is fish.
async fn start(
    shared: &Arc<Shared>,
    known_hosts: &Arc<KnownHosts>,
    vault: &Vault,
    request: ConnectRequest,
    channels: &mut Channels,
) -> Result<(Connection, Shell, bool), ConnectError> {
    let ConnectRequest {
        host,
        port,
        user,
        credentials,
    } = request;
    // First, so that a wrong passphrase shows before anything is contacted.
    let login = Prepared::new(credentials).await?;

    let server = Server {
        known_hosts: Arc::clone(known_hosts),
        host: Arc::from(host),
        port,
    };
    let known_types = server
        .look_up(|server| server.known_hosts.key_types(&server.host, server.port))
        .await??;
    let host = Arc::clone(&server.host);
    let asking = Arc::clone(shared);
    let mut connection = Connection::open(&host, port, &known_types, move |key| {
        Box::pin(async move { verify(&asking, &server, key).await })
    })
    .await?;

    shared.set_state(SessionState::LoggingIn);
    login.log_in(shared, vault, &mut connection, &user).await?;

    let options = shared.commands.options();
    let mut programs = Programs::default();
    let mut is_known = false;
    // How long the server may refuse a shell because it still ends the question.
    let mut patience = Duration::ZERO;
    if options.need_programs() {
        // A server that does not answer is as good as any other, only without help.
        match connection.ask(PROBE, PROBE_LIMIT, PROBE_TIMEOUT).await {
            Answer::Complete(text) => {
                if let Some(found) = Programs::parse(&text) {
                    programs = found;
                    is_known = true;
                }
            }
            Answer::Nothing => {}
            Answer::Late => patience = PROBE_END,
        }
    }
    let names = is_known.then_some(programs.names);
    shared.guide().set_programs(names);

    // Later changes are sent once the shell runs.
    let size = *channels.sizes.borrow_and_update();
    if options.start_fish && programs.has_fish && !programs.is_fish {
        match connection.start_shell(size, Some(START_FISH)).await {
            Ok(shell) => return Ok((connection, shell, true)),
            // Then the shell of the user it is.
            Err(ConnectError::ShellRefused) => {}
            Err(error) => return Err(error),
        }
    }
    let end = Instant::now() + patience;
    let shell = loop {
        match connection.start_shell(size, None).await {
            Err(ConnectError::ShellRefused) if Instant::now() < end => {
                sleep(SHELL_RETRY).await;
            }
            started => break started?,
        }
    };
    Ok((connection, shell, programs.is_fish))
}

/// The server a session wants to reach, and what is known about it.
#[derive(Clone)]
struct Server {
    known_hosts: Arc<KnownHosts>,
    host: Arc<str>,
    port: u16,
}

impl Server {
    /// Runs something that reads or writes files, which must not hold up other
    /// sessions.
    async fn look_up<T: Send + 'static>(
        &self,
        work: impl FnOnce(&Server) -> T + Send + 'static,
    ) -> Result<T, ConnectError> {
        let server = self.clone();
        spawn_blocking(move || work(&server))
            .await
            .map_err(|error| ConnectError::Protocol(Box::new(error)))
    }
}

/// Decides about the key a server presents: it is saved, or the user agrees.
async fn verify(shared: &Shared, server: &Server, key: HostKey) -> Result<(), ConnectError> {
    let mut problem = None;
    loop {
        // Looked up again after a failed save, because the reason may be that
        // the files have changed.
        let presented = key.clone();
        let check = server
            .look_up(move |server| {
                server
                    .known_hosts
                    .check(&server.host, server.port, &presented)
            })
            .await??;
        let doubt = match check {
            Check::Known => return Ok(()),
            Check::Revoked { path, line } => {
                return Err(ConnectError::HostKeyRevoked { path, line });
            }
            Check::Ask(doubt) => doubt,
        };

        let question = Arc::new(HostKeyQuestion::new(
            key.clone(),
            doubt.clone(),
            problem.take(),
        ));
        match shared.ask(question).await {
            None => return Err(ConnectError::HostKeyRejected),
            Some(Trust::Once) => return Ok(()),
            Some(Trust::Save) => {
                let accepted = key.clone();
                let saved = server
                    .look_up(move |server| {
                        server
                            .known_hosts
                            .save(&server.host, server.port, &accepted, &doubt)
                    })
                    .await?;
                match saved {
                    Ok(()) => return Ok(()),
                    Err(error) => problem = Some(Arc::new(error)),
                }
            }
        }
    }
}

/// Waits until the user wants to disconnect.
pub(super) async fn requested(disconnected: &mut watch::Receiver<bool>) {
    // An error means that the session was dropped, which counts as well.
    let _ = disconnected.wait_for(|requested| *requested).await;
}

pub(super) enum End {
    Exited {
        status: Option<u32>,
        was_killed: bool,
    },
    Lost,
}

/// Where output comes from: a shell on a server, or one on this computer.
pub(super) trait ReadShell {
    /// The next output. It may be given up at any time without losing anything.
    async fn read(&mut self) -> ShellOutput;
}

impl ReadShell for ShellReader {
    async fn read(&mut self) -> ShellOutput {
        ShellReader::read(self).await
    }
}

pub(super) async fn show_output(
    shared: &Shared,
    reader: &mut impl ReadShell,
    replies: &mpsc::UnboundedSender<Vec<u8>>,
) -> End {
    let reply = |bytes: Vec<u8>| {
        if !bytes.is_empty() {
            // The receiver lives as long as this function runs.
            let _ = replies.send(bytes);
        }
        shared.output_arrived();
    };
    loop {
        let deadline = shared.terminal().sync_deadline().map(Instant::from_std);
        let held_back = async {
            match deadline {
                Some(deadline) => sleep_until(deadline).await,
                None => pending().await,
            }
        };
        tokio::select! {
            output = reader.read() => match output {
                ShellOutput::Data(data) => {
                    for chunk in data.chunks(PARSE_CHUNK_BYTES) {
                        let answer = shared.terminal().advance(chunk);
                        shared.follow_commands();
                        reply(answer);
                        yield_now().await;
                    }
                }
                ShellOutput::Exited(status) => {
                    return End::Exited {
                        status,
                        was_killed: false,
                    };
                }
                ShellOutput::Killed => {
                    return End::Exited {
                        status: None,
                        was_killed: true,
                    };
                }
                ShellOutput::Lost => return End::Lost,
            },
            () = held_back => {
                let answer = shared.terminal().end_sync();
                shared.follow_commands();
                reply(answer);
            }
        }
    }
}

async fn send_input(
    writer: &ShellWriter,
    inputs: &mut mpsc::UnboundedReceiver<Vec<u8>>,
) -> Infallible {
    while let Some(input) = inputs.recv().await {
        if writer.write(input).await.is_err() {
            break;
        }
    }
    // The output side notices when the connection is gone, and knows why.
    pending().await
}

async fn send_sizes(writer: &ShellWriter, sizes: &mut watch::Receiver<TerminalSize>) -> Infallible {
    while sizes.changed().await.is_ok() {
        let size = *sizes.borrow_and_update();
        if writer.resize(size).await.is_err() {
            break;
        }
    }
    pending().await
}
