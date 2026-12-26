//! What is remembered about a crash, so that the next start can tell the user.
//!
//! Only the version and the place in the code are written down. The message of a
//! crash is left out on purpose: it can hold text from a terminal, a name, or a
//! secret.

use std::fs;
use std::panic::PanicHookInfo;
use std::path::PathBuf;

/// The longest place that is shown, in characters.
const MAX_PLACE: usize = 120;

/// The file that stands for a crash.
#[derive(Debug, Clone)]
pub struct CrashFile {
    path: PathBuf,
}

impl CrashFile {
    /// The file at `path`. Nothing is read or written yet.
    pub fn new(path: PathBuf) -> Self {
        Self { path }
    }

    /// Writes down where it went wrong. Called while the program is crashing, so
    /// problems are ignored.
    pub fn record(&self, panic: &PanicHookInfo<'_>) {
        let place = panic
            .location()
            .map(|at| format!("{}:{}", short(at.file()), at.line()))
            .unwrap_or_default();
        if let Some(dir) = self.path.parent() {
            let _ = fs::create_dir_all(dir);
        }
        let _ = fs::write(
            &self.path,
            format!("{}\n{place}\n", env!("CARGO_PKG_VERSION")),
        );
    }

    /// Where the last crash was, such as `0.1.0, src/app.rs:12`, and forgets it.
    /// `None` if there was none.
    pub fn take(&self) -> Option<String> {
        let text = fs::read_to_string(&self.path).ok()?;
        let _ = fs::remove_file(&self.path);
        // Somebody else may have written it.
        let clean = |line: &str| -> String {
            let shown = line.chars().filter(|c| !c.is_control());
            shown.take(MAX_PLACE).collect()
        };
        let mut lines = text.lines().map(clean);
        let version = lines.next().unwrap_or_default();
        let place = lines.next().unwrap_or_default();
        Some(format!("{version}, {place}"))
    }
}

/// The last three parts of a path. The parts before can hold the name of a user.
fn short(file: &str) -> String {
    let parts: Vec<&str> = file.rsplit(['/', '\\']).take(3).collect();
    parts.into_iter().rev().collect::<Vec<_>>().join("/")
}

#[cfg(test)]
mod tests {
    use std::panic;
    use std::sync::Mutex;

    use super::*;

    /// The hook belongs to the whole test program.
    static HOOK: Mutex<()> = Mutex::new(());

    #[test]
    fn a_crash_leaves_its_place_and_nothing_that_was_said() {
        let _alone = HOOK.lock().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let file = CrashFile::new(dir.path().join("new").join("crash.txt"));
        assert_eq!(file.take(), None);

        let before = panic::take_hook();
        let (recorder, id) = (file.clone(), std::thread::current().id());
        panic::set_hook(Box::new(move |info| {
            // Other tests may panic on purpose at the same time.
            if std::thread::current().id() == id {
                recorder.record(info);
            }
        }));
        let result = panic::catch_unwind(|| panic!("the password is {}", "hunter2"));
        panic::set_hook(before);
        assert!(result.is_err());

        let written = fs::read_to_string(dir.path().join("new").join("crash.txt")).unwrap();
        assert!(!written.contains("hunter2") && !written.contains("password"));
        let place = file.take().unwrap();
        assert!(place.contains("src/crash.rs:"), "{place}");
        assert!(place.starts_with(env!("CARGO_PKG_VERSION")));
        assert_eq!(file.take(), None, "told only once");
    }

    #[test]
    fn a_place_names_no_user() {
        for (file, expected) in [
            (
                r"C:\Users\someone\.cargo\x\egui\src\ui.rs",
                "egui/src/ui.rs",
            ),
            ("/home/someone/.cargo/x/egui/src/ui.rs", "egui/src/ui.rs"),
            ("crates/cairn-app/src/app.rs", "cairn-app/src/app.rs"),
            ("a.rs", "a.rs"),
        ] {
            assert_eq!(short(file), expected);
        }
    }

    #[test]
    fn a_file_from_somebody_else_is_shown_safely() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("crash.txt");
        fs::write(&path, format!("1\x1b[31m\n{}\n", "x".repeat(5000))).unwrap();
        let shown = CrashFile::new(path).take().unwrap();
        assert!(shown.len() < 2 * MAX_PLACE && !shown.contains('\x1b'));
    }
}
