//! The thread that stands between the shell and the rest of Cairn.

use std::io::{ErrorKind, Read as _, Write as _};
use std::num::NonZeroUsize;
use std::process::ExitStatus;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, TryRecvError, channel};
use std::thread;
use std::time::{Duration, Instant};

use alacritty_terminal::event::{OnResize as _, WindowSize};
use alacritty_terminal::tty::{self, ChildEvent, EventedPty as _, EventedReadWrite as _, Pty};
use polling::{Event, Events, PollMode, Poller};
use tokio::sync::{mpsc, oneshot};

use super::{LocalError, LocalShell};
use crate::ssh::ShellOutput;
use crate::terminal::TerminalSize;

/// How much is read at once.
const READ_BYTES: usize = 64 * 1024;

/// How many reads may wait to be shown. After that the shell has to wait.
const QUEUED_READS: usize = 4;

/// After this many reads in a row the user gets a turn.
const READS_PER_TURN: usize = 16;

/// How long to wait for the last output after the shell has ended: until it has been
/// quiet for a while, but never longer than the second one.
const QUIET: Duration = Duration::from_millis(100);
const LAST_OUTPUT: Duration = Duration::from_secs(1);

pub(super) enum Command {
    Write(Vec<u8>),
    Resize(TerminalSize),
}

/// The way to a running shell. Dropping it ends the shell.
pub(crate) struct Control {
    pub(super) commands: Option<Sender<Command>>,
    poller: Arc<Poller>,
}

impl Control {
    /// Queues input. It never waits, and nothing gets lost while the shell is busy.
    pub(crate) fn write(&self, input: Vec<u8>) {
        self.send(Command::Write(input));
    }

    /// Tells the shell about a new size.
    pub(crate) fn resize(&self, size: TerminalSize) {
        self.send(Command::Resize(size));
    }

    fn send(&self, command: Command) {
        if let Some(commands) = &self.commands {
            // Fails only if the shell has just ended.
            let _ = commands.send(command);
            let _ = self.poller.notify();
        }
    }
}

impl Drop for Control {
    fn drop(&mut self) {
        // The thread sees that nobody can send any more.
        self.commands = None;
        let _ = self.poller.notify();
    }
}

/// What comes out of a running shell.
pub(crate) struct Output(mpsc::Receiver<ShellOutput>);

impl Output {
    /// The next output. Reading slowly makes the shell slow down.
    pub(crate) async fn read(&mut self) -> ShellOutput {
        self.0.recv().await.unwrap_or(ShellOutput::Lost)
    }
}

/// Starts a shell.
///
/// # Errors
///
/// Fails if there is no shell or if the system refuses.
pub(crate) async fn start(
    shell: LocalShell,
    size: TerminalSize,
) -> Result<(Control, Output), LocalError> {
    let options = options(shell)?;
    let poller = Arc::new(Poller::new().map_err(LocalError::Start)?);
    let (commands, inbox) = channel();
    let (output, outputs) = mpsc::channel(QUEUED_READS);
    let (started, is_started) = oneshot::channel();
    let own_poller = Arc::clone(&poller);
    thread::Builder::new()
        .name("cairn-local-shell".to_owned())
        .spawn(move || {
            let process = Process::start(&options, size, own_poller);
            let (process, result) = match process {
                Ok(process) => (Some(process), Ok(())),
                Err(error) => (None, Err(error)),
            };
            // If nobody waits for the shell any more, it ends at once.
            if started.send(result).is_ok()
                && let Some(mut process) = process
            {
                process.run(&inbox, &output);
            }
        })
        .map_err(LocalError::Start)?;
    let control = Control {
        commands: Some(commands),
        poller,
    };
    is_started.await.unwrap_or(Err(LocalError::Stopped))?;
    Ok((control, Output(outputs)))
}

fn options(shell: LocalShell) -> Result<tty::Options, LocalError> {
    let program = match shell.program {
        Some((program, args)) => Some(tty::Shell::new(command_name(&program), args)),
        // The library would look for any program with the name "powershell".
        None if cfg!(windows) => return Err(LocalError::Missing),
        None => None,
    };
    let mut options = tty::Options {
        shell: program,
        working_directory: shell.folder.filter(|folder| folder.is_dir()),
        ..tty::Options::default()
    };
    #[cfg(windows)]
    {
        options.escape_args = true;
    }
    #[cfg(not(windows))]
    for (name, value) in [("TERM", "xterm-256color"), ("COLORTERM", "truecolor")] {
        options.env.insert(name.to_owned(), value.to_owned());
    }
    Ok(options)
}

/// Windows gets one line with the program and its arguments. Without quotes,
/// `C:\Program Files\x.exe` could also mean the program `C:\Program`.
pub(super) fn command_name(program: &std::path::Path) -> String {
    let program = program.to_string_lossy();
    if cfg!(windows) {
        format!("\"{program}\"")
    } else {
        program.into_owned()
    }
}

fn window_size(size: TerminalSize) -> WindowSize {
    WindowSize {
        num_lines: size.rows(),
        num_cols: size.columns(),
        // Zero says that the size in pixels is not known.
        cell_width: 0,
        cell_height: 0,
    }
}

/// What a round of reading found.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Read {
    /// All there is, and whether that was anything.
    All { is_any: bool },
    /// There may be more.
    Some,
    /// Nobody listens to the output any more.
    Unwanted,
}

struct Process {
    pty: Pty,
    poller: Arc<Poller>,
    /// Input that the shell has not taken yet.
    waiting: Vec<u8>,
    /// Every program has let go of the terminal, so there is nothing to listen to.
    is_released: bool,
    buffer: Vec<u8>,
    /// Reads while `pty` is dropped, so it has to come after it.
    #[cfg(unix)]
    drain: Option<super::drain::Drain>,
}

impl Process {
    fn start(
        options: &tty::Options,
        size: TerminalSize,
        poller: Arc<Poller>,
    ) -> Result<Self, LocalError> {
        let pty = tty::new(options, window_size(size), 0).map_err(LocalError::Start)?;
        let mut process = Self {
            pty,
            poller,
            waiting: Vec::new(),
            is_released: false,
            buffer: vec![0; READ_BYTES],
            #[cfg(unix)]
            drain: None,
        };
        // SAFETY: the files that are registered here belong to `pty` and are closed only
        // when it is dropped. `Drop` of `Process` takes them out of the poller before
        // that, and nothing moves `pty` out of the process.
        #[allow(unsafe_code)]
        unsafe {
            process
                .pty
                .register(&process.poller, Event::readable(0), PollMode::Oneshot)
        }
        .map_err(LocalError::Start)?;
        Ok(process)
    }

    /// Runs until the shell ends or nobody wants it any more.
    fn run(&mut self, inbox: &Receiver<Command>, output: &mpsc::Sender<ShellOutput>) {
        let mut events = Events::with_capacity(NonZeroUsize::MIN.saturating_add(15));
        loop {
            events.clear();
            match self.poller.wait(&mut events, None) {
                Err(error) if error.kind() != ErrorKind::Interrupted => return,
                _ => {}
            }

            let mut size = None;
            loop {
                match inbox.try_recv() {
                    Ok(Command::Write(input)) => self.waiting.extend_from_slice(&input),
                    Ok(Command::Resize(new)) => size = Some(new),
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => return,
                }
            }
            if let Some(ChildEvent::Exited(status)) = self.pty.next_child_event() {
                self.read_the_rest(output, &mut events);
                // Fails only if nobody wants to know.
                let _ = output.blocking_send(ended(status));
                return;
            }
            if let Some(size) = size {
                self.pty.on_resize(window_size(size));
            }
            self.write();
            match self.read(output) {
                Read::All { .. } => {}
                // The next round comes at once.
                Read::Some => {
                    let _ = self.poller.notify();
                }
                Read::Unwanted => return,
            }
            if self.listen().is_err() {
                return;
            }
        }
    }

    /// Wants to hear about the next output, and when there is room for more input.
    fn listen(&mut self) -> std::io::Result<()> {
        if self.is_released {
            // The poller would report that again and again. The end of the shell is
            // still reported.
            return Ok(());
        }
        let mut interest = Event::readable(0);
        interest.writable = !self.waiting.is_empty();
        self.pty
            .reregister(&self.poller, interest, PollMode::Oneshot)
    }

    /// Writes as much as the shell takes now.
    fn write(&mut self) {
        let mut written = 0;
        while written < self.waiting.len() {
            match self.pty.writer().write(&self.waiting[written..]) {
                Ok(0) => break,
                Ok(count) => written += count,
                Err(error) if error.kind() == ErrorKind::Interrupted => {}
                Err(error) if error.kind() == ErrorKind::WouldBlock => break,
                Err(_) => {
                    // Nobody reads it any more.
                    self.waiting.clear();
                    return;
                }
            }
        }
        self.waiting.drain(..written);
    }

    fn read(&mut self, output: &mpsc::Sender<ShellOutput>) -> Read {
        let mut is_any = false;
        for _ in 0..READS_PER_TURN {
            if self.is_released {
                return Read::All { is_any };
            }
            match self.pty.reader().read(&mut self.buffer) {
                // On Windows this only means that there is nothing now.
                Ok(0) => {
                    self.is_released = cfg!(unix);
                    return Read::All { is_any };
                }
                Ok(count) => {
                    is_any = true;
                    let data = ShellOutput::Data(self.buffer[..count].to_vec());
                    if output.blocking_send(data).is_err() {
                        return Read::Unwanted;
                    }
                }
                Err(error) if error.kind() == ErrorKind::Interrupted => {}
                Err(error) if error.kind() == ErrorKind::WouldBlock => {
                    return Read::All { is_any };
                }
                Err(_) => self.is_released = true,
            }
        }
        Read::Some
    }

    /// Reads what the shell printed just before it ended.
    fn read_the_rest(&mut self, output: &mpsc::Sender<ShellOutput>, events: &mut Events) {
        let end = Instant::now() + LAST_OUTPUT;
        let mut quiet_since = Instant::now();
        while Instant::now() < end && !self.is_released {
            match self.read(output) {
                Read::Unwanted => return,
                Read::Some | Read::All { is_any: true } => quiet_since = Instant::now(),
                Read::All { is_any: false } => {
                    let Some(left) = QUIET.checked_sub(quiet_since.elapsed()) else {
                        return;
                    };
                    events.clear();
                    if self.listen().is_err() || self.poller.wait(events, Some(left)).is_err() {
                        return;
                    }
                }
            }
        }
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        // Fails only if it was never registered.
        let _ = self.pty.deregister(&self.poller);
        #[cfg(unix)]
        {
            // Fails only if the system has no thread or file left.
            self.drain = super::drain::Drain::start(self.pty.file()).ok();
        }
        // Older versions of Windows wait until all output is read before they close
        // the terminal.
        #[cfg(windows)]
        for _ in 0..READS_PER_TURN {
            if !matches!(self.pty.reader().read(&mut self.buffer), Ok(1..)) {
                break;
            }
        }
    }
}

fn ended(status: Option<ExitStatus>) -> ShellOutput {
    match status.map(|status| status.code()) {
        // The system has numbers without a sign on Windows.
        Some(Some(code)) => ShellOutput::Exited(Some(code.cast_unsigned())),
        // A signal ended it.
        Some(None) => ShellOutput::Killed,
        None => ShellOutput::Exited(None),
    }
}
