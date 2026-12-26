//! A shell on this computer, for a tab next to the servers.
//!
//! It runs on a thread of its own, which sleeps until the shell, the user, or the
//! window has something for it. Only this module knows how the operating system does
//! it, and the feature `local-shell` leaves it out.

#[cfg(unix)]
mod drain;
mod error;
mod process;

use std::path::PathBuf;

pub use error::LocalError;
pub(crate) use process::{Control, Output, start};

/// Whether the system draws the whole screen again after a new size.
pub(crate) const REDRAWS: bool = cfg!(windows);

/// Which shell to start, and where.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalShell {
    /// The program and its arguments. `None` means the shell of the user.
    program: Option<(PathBuf, Vec<String>)>,
    folder: Option<PathBuf>,
}

impl LocalShell {
    /// The shell that the user expects, in the folder `home`: PowerShell on Windows,
    /// and the login shell on other systems.
    ///
    /// On Windows it is found in the folders where it is installed and not through
    /// `PATH`, so that no other program can take its place.
    pub fn usual(home: Option<PathBuf>) -> Self {
        Self {
            program: usual_program(),
            folder: home,
        }
    }

    #[cfg(test)]
    pub(crate) fn running(program: &str, args: &[&str]) -> Self {
        let args = args.iter().map(|arg| (*arg).to_owned()).collect();
        Self {
            program: Some((program.into(), args)),
            folder: None,
        }
    }
}

#[cfg(windows)]
fn usual_program() -> Option<(PathBuf, Vec<String>)> {
    let folder = |name: &str| std::env::var_os(name).map(PathBuf::from);
    powershell(folder, |path| {
        // The one from the store is a link that cannot be followed.
        path.symlink_metadata().is_ok_and(|data| !data.is_dir())
    })
}

/// PowerShell 7 if it is there, and otherwise the one that comes with Windows.
#[cfg(windows)]
fn powershell(
    folder: impl Fn(&str) -> Option<PathBuf>,
    exists: impl Fn(&std::path::Path) -> bool,
) -> Option<(PathBuf, Vec<String>)> {
    let places = [
        ("ProgramFiles", r"PowerShell\7\pwsh.exe"),
        ("LOCALAPPDATA", r"Microsoft\WindowsApps\pwsh.exe"),
        (
            "SystemRoot",
            r"System32\WindowsPowerShell\v1.0\powershell.exe",
        ),
    ];
    let mut paths = places
        .into_iter()
        .filter_map(|(name, path)| Some(folder(name)?.join(path)));
    let found = paths.find(|path| path.is_absolute() && exists(path))?;
    Some((found, vec!["-NoLogo".to_owned()]))
}

#[cfg(not(windows))]
fn usual_program() -> Option<(PathBuf, Vec<String>)> {
    None
}

#[cfg(test)]
mod tests;
