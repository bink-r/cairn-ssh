//! The file picker of the operating system, without ever making the UI wait.

use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::{Pin, pin};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, channel};
use std::task::{Context, Poll, Wake, Waker};
use std::thread::{self, Thread};

use directories::UserDirs;
use eframe::egui;

/// The file the user will have chosen, or `None` if they chose none.
pub type Picked = Pin<Box<dyn Future<Output = Option<PathBuf>> + Send>>;

/// What the picker for a transfer asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Choose {
    /// Files to upload.
    Files,
    /// A folder to upload.
    Folder,
    /// Where to download to.
    Destination,
}

/// What the user will have chosen; nothing if they chose nothing.
pub type PickedPaths = Pin<Box<dyn Future<Output = Vec<PathBuf>> + Send>>;

/// Like [`Picker`], for transfers. It gets the folder to start in, if there is
/// one.
pub type TransferPicker = Box<dyn FnMut(Choose, Option<&Path>, &eframe::Frame) -> PickedPaths>;

/// The pickers of the operating system for transfers.
pub fn system_for_transfers() -> TransferPicker {
    Box::new(|choose, start, window| {
        let title = match choose {
            Choose::Files => "Choose files to upload",
            Choose::Folder => "Choose a folder to upload",
            Choose::Destination => "Choose where to download",
        };
        let mut dialog = rfd::AsyncFileDialog::new()
            .set_title(title)
            .set_parent(window);
        if let Some(folder) = start.filter(|folder| folder.is_dir()) {
            dialog = dialog.set_directory(folder);
        }
        let paths = |handles: Vec<rfd::FileHandle>| {
            handles
                .into_iter()
                .map(|handle| handle.path().to_owned())
                .collect()
        };
        match choose {
            Choose::Files => {
                let chosen = dialog.pick_files();
                Box::pin(async move { paths(chosen.await.unwrap_or_default()) })
            }
            Choose::Folder | Choose::Destination => {
                let chosen = dialog.pick_folder();
                Box::pin(async move { paths(chosen.await.into_iter().collect()) })
            }
        }
    })
}

/// Opens a picker. It gets the path that is in the field, and the window the
/// picker belongs to. Called on the UI thread, which macOS requires.
pub type Picker = Box<dyn FnMut(&str, &eframe::Frame) -> Picked>;

/// The picker of the operating system.
pub fn system() -> Picker {
    Box::new(|current, window| {
        let mut dialog = rfd::AsyncFileDialog::new()
            .set_title("Choose a private key")
            .set_parent(window);
        let home = UserDirs::new().map(|dirs| dirs.home_dir().to_owned());
        if let Some(folder) = start_folder(current, home.as_deref()) {
            dialog = dialog.set_directory(folder);
        }
        let chosen = dialog.pick_file();
        Box::pin(async move { chosen.await.map(|file| file.path().to_owned()) })
    })
}

/// Where the picker begins: in the folder of the path in the field, or else in
/// the `.ssh` folder of the home directory.
fn start_folder(current: &str, home: Option<&Path>) -> Option<PathBuf> {
    let current = current.trim().trim_matches('"');
    Path::new(current)
        .parent()
        .filter(|folder| folder.is_dir())
        .map(Path::to_owned)
        .or_else(|| {
            home.map(|home| home.join(".ssh"))
                .filter(|folder| folder.is_dir())
        })
}

/// Waits for the choice on a thread of its own. The result arrives through the
/// channel, and `ctx` is then repainted.
pub fn wait<T: Send + 'static>(
    picked: Pin<Box<dyn Future<Output = T> + Send>>,
    ctx: &egui::Context,
) -> Receiver<T> {
    let (sender, receiver) = channel();
    let ctx = ctx.clone();
    // If there is no thread to be had, the sender is dropped, which the
    // receiver sees as the end of the picker.
    let _ = thread::Builder::new()
        .name("cairn-file-picker".to_owned())
        .spawn(move || {
            // Fails only if the app is gone.
            let _ = sender.send(block_on(picked));
            ctx.request_repaint();
        });
    receiver
}

/// Wakes the thread that waits for a future.
struct Unpark(Thread);

impl Wake for Unpark {
    fn wake(self: Arc<Self>) {
        self.0.unpark();
    }
}

fn block_on<T>(future: impl Future<Output = T>) -> T {
    let waker = Waker::from(Arc::new(Unpark(thread::current())));
    let mut context = Context::from_waker(&waker);
    let mut future = pin!(future);
    loop {
        if let Poll::Ready(value) = future.as_mut().poll(&mut context) {
            return value;
        }
        thread::park();
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    /// Ready only after another thread has woken it.
    struct Later(bool);

    impl Future for Later {
        type Output = u32;

        fn poll(mut self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<u32> {
            if std::mem::replace(&mut self.0, true) {
                return Poll::Ready(7);
            }
            let waker = context.waker().clone();
            thread::spawn(move || {
                thread::sleep(Duration::from_millis(10));
                waker.wake();
            });
            Poll::Pending
        }
    }

    #[test]
    fn waits_for_a_future_that_wakes_later() {
        assert_eq!(block_on(Later(false)), 7);
    }

    #[test]
    fn starts_next_to_the_current_file_or_in_the_ssh_folder() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let keys = dir.path().join("keys");
        std::fs::create_dir_all(home.join(".ssh")).unwrap();
        std::fs::create_dir(&keys).unwrap();
        let ssh = Some(home.join(".ssh"));

        let current = format!("\"{}\"", keys.join("id").display());
        assert_eq!(start_folder(&current, Some(&home)), Some(keys));
        for current in ["", "id_ed25519", "/no/such/folder/id"] {
            assert_eq!(start_folder(current, Some(&home)), ssh, "{current}");
        }
        assert_eq!(start_folder("", Some(dir.path())), None);
        assert_eq!(start_folder("", None), None);
    }
}
