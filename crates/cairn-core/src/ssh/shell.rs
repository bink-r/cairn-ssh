//! The interactive shell on the server.

use std::time::Duration;

use russh::client::Msg;
use russh::{Channel, ChannelMsg, ChannelReadHalf, ChannelStream, ChannelWriteHalf, Pty, Sig};
use tokio::time::{Instant, timeout_at};

use super::{ConnectError, Connection};
use crate::sftp::SftpError;
use crate::terminal::TerminalSize;

const TERMINAL_TYPE: &str = "xterm-256color";
/// Backspace sends DEL, and the server may edit input lines as UTF-8.
const TERMINAL_MODES: &[(Pty, u32)] = &[(Pty::VERASE, 0x7f), (Pty::IUTF8, 1)];

/// A running shell.
pub(crate) struct Shell {
    /// What the shell prints.
    pub(crate) reader: ShellReader,
    /// What the user types.
    pub(crate) writer: ShellWriter,
}

/// The output side of a shell.
pub(crate) struct ShellReader {
    channel: ChannelReadHalf,
    /// Output that arrived while the shell was starting.
    early: Vec<u8>,
    exit_status: Option<u32>,
    ended: bool,
    was_killed: bool,
}

/// What comes out of a shell.
pub(crate) enum ShellOutput {
    /// Output for the terminal.
    Data(Vec<u8>),
    /// The shell ended by itself, with its exit status if it had one.
    Exited(Option<u32>),
    /// A signal ended the shell.
    Killed,
    /// The connection broke.
    Lost,
}

/// The input side of a shell.
pub(crate) struct ShellWriter(ChannelWriteHalf<Msg>);

impl Connection {
    /// Starts a shell in a new remote terminal: `program`, or the one that the user
    /// has on the server.
    pub(crate) async fn start_shell(
        &self,
        size: TerminalSize,
        program: Option<&str>,
    ) -> Result<Shell, ConnectError> {
        let mut channel = match self.handle.channel_open_session().await {
            // It does not want another channel.
            Err(russh::Error::ChannelOpenFailure(_)) => return Err(ConnectError::ShellRefused),
            opened => opened?,
        };
        let mut early = Vec::new();
        channel
            .request_pty(
                true,
                TERMINAL_TYPE,
                size.columns().into(),
                size.rows().into(),
                0,
                0,
                TERMINAL_MODES,
            )
            .await?;
        confirm(&mut channel, &mut early).await?;
        match program {
            Some(program) => channel.exec(true, program).await?,
            None => channel.request_shell(true).await?,
        }
        confirm(&mut channel, &mut early).await?;

        let (reader, writer) = channel.split();
        Ok(Shell {
            reader: ShellReader {
                channel: reader,
                early,
                exit_status: None,
                ended: false,
                was_killed: false,
            },
            writer: ShellWriter(writer),
        })
    }
}

impl Connection {
    /// Runs a command before the shell and returns what it prints, but no more than
    /// `limit` bytes. Errors that the command prints are left out.
    pub(crate) async fn ask(&self, command: &str, limit: usize, time: Duration) -> Answer {
        let end = Instant::now() + time;
        let opened = timeout_at(end, self.handle.channel_open_session()).await;
        let Ok(Ok(mut channel)) = opened else {
            return Answer::Nothing;
        };
        let (answer, is_over) = match timeout_at(end, listen(&mut channel, command, limit)).await {
            Ok(Some(answer)) => (Answer::Complete(answer), true),
            Ok(None) => (Answer::Nothing, false),
            Err(_) => (Answer::Late, false),
        };
        if !is_over {
            // Dropping the channel would leave it open on the server. The command must
            // end too, because a server may allow only one at a time.
            let _ = channel.signal(Sig::KILL).await;
            let _ = channel.close().await;
        }
        answer
    }

    /// Opens a channel for files next to the shell.
    pub(crate) async fn open_files(&self) -> Result<ChannelStream<Msg>, SftpError> {
        // The connection may be ending, which the shell reports.
        let lost = |_| SftpError::Disconnected;
        let mut channel = self.handle.channel_open_session().await.map_err(|error| {
            match error {
                // The server does not want a second channel.
                russh::Error::ChannelOpenFailure(_) => SftpError::NotOffered,
                _ => SftpError::Disconnected,
            }
        })?;
        channel
            .request_subsystem(true, "sftp")
            .await
            .map_err(lost)?;
        match confirm(&mut channel, &mut Vec::new()).await {
            Ok(()) => Ok(channel.into_stream()),
            Err(ConnectError::ClosedByServer) => Err(SftpError::Disconnected),
            Err(_) => Err(SftpError::NotOffered),
        }
    }
}

/// What came of [`Connection::ask`].
pub(crate) enum Answer {
    /// Everything that the command printed.
    Complete(Vec<u8>),
    /// The server does not allow it, or it was too much.
    Nothing,
    /// It took too long. The server may need a moment to end the command.
    Late,
}

/// Runs a command and reads what it prints. `None` if there is no answer, or if it is
/// longer than `limit`.
async fn listen(channel: &mut Channel<Msg>, command: &str, limit: usize) -> Option<Vec<u8>> {
    channel.exec(true, command).await.ok()?;
    let mut answer = Vec::new();
    confirm(channel, &mut answer).await.ok()?;
    loop {
        match channel.wait().await {
            Some(ChannelMsg::Data { data }) => answer.extend_from_slice(&data),
            Some(ChannelMsg::Close) | None => return Some(answer),
            Some(_) => {}
        }
        if answer.len() > limit {
            return None;
        }
    }
}

/// Waits for the server's answer to a request.
async fn confirm(channel: &mut Channel<Msg>, early: &mut Vec<u8>) -> Result<(), ConnectError> {
    loop {
        match channel.wait().await {
            Some(ChannelMsg::Success) => return Ok(()),
            Some(ChannelMsg::Failure | ChannelMsg::Close) => {
                return Err(ConnectError::ShellRefused);
            }
            Some(ChannelMsg::Data { data }) => early.extend_from_slice(&data),
            Some(_) => {}
            None => return Err(ConnectError::ClosedByServer),
        }
    }
}

impl ShellReader {
    /// The next output. Reading slowly makes the server slow down.
    pub(crate) async fn read(&mut self) -> ShellOutput {
        if !self.early.is_empty() {
            return ShellOutput::Data(std::mem::take(&mut self.early));
        }
        loop {
            match self.channel.wait().await {
                Some(ChannelMsg::Data { data } | ChannelMsg::ExtendedData { data, .. }) => {
                    return ShellOutput::Data(data.into());
                }
                Some(ChannelMsg::ExitStatus { exit_status }) => {
                    self.exit_status = Some(exit_status);
                    self.ended = true;
                }
                Some(ChannelMsg::ExitSignal { .. }) => {
                    self.was_killed = true;
                    self.ended = true;
                }
                Some(ChannelMsg::Close) => return self.end(),
                Some(_) => {}
                None if self.ended => return self.end(),
                None => return ShellOutput::Lost,
            }
        }
    }

    fn end(&self) -> ShellOutput {
        if self.was_killed {
            ShellOutput::Killed
        } else {
            ShellOutput::Exited(self.exit_status)
        }
    }
}

impl ShellWriter {
    /// Sends input. Waits while the server is not reading.
    pub(crate) async fn write(&self, input: Vec<u8>) -> Result<(), ConnectError> {
        Ok(self.0.data_bytes(input).await?)
    }

    /// Tells the server about a new terminal size.
    pub(crate) async fn resize(&self, size: TerminalSize) -> Result<(), ConnectError> {
        Ok(self
            .0
            .window_change(size.columns().into(), size.rows().into(), 0, 0)
            .await?)
    }
}
