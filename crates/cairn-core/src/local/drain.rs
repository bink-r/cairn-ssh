//! Reads what nobody wants any more, so that a shell can end.
//!
//! Dropping the terminal tells the shell to end and waits for it. The shell in turn
//! waits while the terminal is full, and on macOS every program waits at its end until
//! all its output is read. Without somebody who reads, both would wait for ever.

use std::fs::File;
use std::io::{ErrorKind, Read as _};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::{self, JoinHandle};
use std::time::Duration;

/// The pause when there is nothing to read.
const PAUSE: Duration = Duration::from_millis(5);

/// Reads on a thread of its own until it is dropped.
pub(super) struct Drain {
    is_over: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Drain {
    /// Starts to read from `terminal`, which must not block.
    pub(super) fn start(terminal: &File) -> std::io::Result<Self> {
        let mut terminal = terminal.try_clone()?;
        let is_over = Arc::new(AtomicBool::new(false));
        let until = Arc::clone(&is_over);
        let thread = thread::Builder::new()
            .name("cairn-local-drain".to_owned())
            .spawn(move || {
                let mut buffer = [0; 4096];
                while !until.load(Ordering::Relaxed) {
                    match terminal.read(&mut buffer) {
                        Ok(1..) => {}
                        Err(error) if error.kind() == ErrorKind::Interrupted => {}
                        Err(error) if error.kind() == ErrorKind::WouldBlock => {
                            thread::sleep(PAUSE);
                        }
                        // Every program has let go of it.
                        Ok(0) | Err(_) => return,
                    }
                }
            })?;
        Ok(Self {
            is_over,
            thread: Some(thread),
        })
    }
}

impl Drop for Drain {
    fn drop(&mut self) {
        self.is_over.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            // Fails only if it panicked, and then it does not read either.
            let _ = thread.join();
        }
    }
}
