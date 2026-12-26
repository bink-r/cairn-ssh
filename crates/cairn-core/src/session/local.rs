//! The task behind a session with a shell on this computer.

use std::convert::Infallible;
use std::sync::Arc;

use tokio::sync::{mpsc, watch};

use super::task::{End, ReadShell, requested, show_output};
use super::{CloseReason, SessionState, Shared};
use crate::local::{Control, LocalError, LocalShell, Output, start};
use crate::ssh::ShellOutput;
use crate::terminal::TerminalSize;

/// Stands between the output of two shells.
const OPENED_AGAIN: &str = "\u{2500}\u{2500}\u{2500} Opened again \u{2500}\u{2500}\u{2500}";

/// What the front end sends to the task.
pub(super) struct Channels {
    /// Queues what the terminal answers to the program, behind the input.
    pub(super) replies: mpsc::UnboundedSender<Vec<u8>>,
    pub(super) inputs: mpsc::UnboundedReceiver<Vec<u8>>,
    pub(super) sizes: watch::Receiver<TerminalSize>,
    pub(super) disconnected: watch::Receiver<bool>,
    /// Another shell, once the session is over.
    pub(super) requests: mpsc::UnboundedReceiver<()>,
}

impl ReadShell for Output {
    async fn read(&mut self) -> ShellOutput {
        Output::read(self).await
    }
}

/// Runs a session until the front end drops it.
pub(super) async fn run(shared: Arc<Shared>, shell: LocalShell, mut channels: Channels) {
    loop {
        let reason = once(&shared, shell.clone(), &mut channels).await;
        shared.set_state(SessionState::Closed(reason));
        if channels.requests.recv().await.is_none() {
            return;
        }
    }
}

/// Runs one shell until it ends.
async fn once(shared: &Shared, shell: LocalShell, channels: &mut Channels) -> CloseReason {
    let mut disconnected = channels.disconnected.clone();
    // Later changes are sent once the shell runs.
    let size = *channels.sizes.borrow_and_update();
    let started = tokio::select! {
        started = start(shell, size) => started,
        () = requested(&mut disconnected) => return CloseReason::ByUser,
    };
    let (control, mut output): (Control, Output) = match started {
        Ok(started) => started,
        Err(error) => return not_started(error),
    };

    // What was typed for the shell before must not reach this one.
    while channels.inputs.try_recv().is_ok() {}
    let is_first = {
        let mut status = shared.status();
        status.shells += 1;
        status.shells == 1
    };
    {
        let mut terminal = shared.terminal();
        if !is_first {
            terminal.start_over(OPENED_AGAIN);
        }
        // PowerShell suggests commands itself, and what is done on this computer is
        // nobody's business.
        terminal.ignore_commands();
    }
    shared.set_state(SessionState::Connected);
    let end = tokio::select! {
        end = show_output(shared, &mut output, &channels.replies) => end,
        never = send_input(&control, &mut channels.inputs) => match never {},
        never = send_sizes(&control, &mut channels.sizes) => match never {},
        () = requested(&mut disconnected) => return CloseReason::ByUser,
    };
    match end {
        End::Exited { status, was_killed } => CloseReason::Exited { status, was_killed },
        // It is gone, and nobody knows why.
        End::Lost => CloseReason::Exited {
            status: None,
            was_killed: false,
        },
    }
}

fn not_started(error: LocalError) -> CloseReason {
    CloseReason::NotStarted(Arc::new(error))
}

async fn send_input(
    control: &Control,
    inputs: &mut mpsc::UnboundedReceiver<Vec<u8>>,
) -> Infallible {
    while let Some(input) = inputs.recv().await {
        control.write(input);
    }
    std::future::pending().await
}

async fn send_sizes(control: &Control, sizes: &mut watch::Receiver<TerminalSize>) -> Infallible {
    while sizes.changed().await.is_ok() {
        let size = *sizes.borrow_and_update();
        control.resize(size);
    }
    std::future::pending().await
}

#[cfg(test)]
mod tests;
