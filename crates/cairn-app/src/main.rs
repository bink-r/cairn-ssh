//! Desktop entry point for Cairn.

// Release builds on Windows must not open a console window next to the app.
#![cfg_attr(
    all(target_os = "windows", not(debug_assertions)),
    windows_subsystem = "windows"
)]

mod app;
mod errors;
mod hosts;
mod icon;
mod input;
mod logo;
mod picker;
mod preferences;
mod screens;
mod session;
mod style;
mod tabs;
mod terminal_view;
mod widgets;
mod window_frame;

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;

use cairn_core::crash::CrashFile;
use cairn_core::keymap::Platform;
use cairn_core::secrets::{Keychain, NoStore, SecretStore};
use directories::{ProjectDirs, UserDirs};
use eframe::egui;
// See Cargo.toml: only its features are needed.
#[cfg(target_os = "linux")]
use winit as _;

use crate::app::CairnApp;

const APP_TITLE: &str = "Cairn";
/// Linux finds the name and the icon of a window in the desktop file with this name:
/// `packaging/linux/cairn.desktop`.
const APP_ID: &str = "cairn";
const INITIAL_WINDOW_SIZE: [f32; 2] = [1100.0, 720.0];
/// With the strip that holds the buttons of the window.
const MIN_WINDOW_SIZE: [f32; 2] = [720.0, 512.0];
/// Overrides the directory that holds the settings and custom presets.
const CONFIG_DIR_VARIABLE: &str = "CAIRN_CONFIG_DIR";

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            let text = start_problem(&error);
            eprintln!("{text}");
            // A release build has no console, so this is all that the user sees.
            rfd::MessageDialog::new()
                .set_level(rfd::MessageLevel::Error)
                .set_title("Cairn cannot start")
                .set_description(text)
                .show();
            ExitCode::FAILURE
        }
    }
}

/// Why Cairn cannot start, and what to do about it.
fn start_problem(error: &anyhow::Error) -> String {
    let reason = errors::sentence(error.as_ref());
    let advice = if error.is::<NoGraphics>() {
        "Cairn draws its window with OpenGL. Install the latest driver of the graphics card. In a \
         virtual machine or over a remote desktop there may be no OpenGL at all."
    } else {
        "Restart the computer and try again. If that does not help, install Cairn again; your \
         saved hosts and settings stay."
    };
    format!("{reason}.\n\n{advice}")
}

/// The window could not be drawn.
#[derive(Debug)]
struct NoGraphics(String);

impl std::fmt::Display for NoGraphics {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Some of these messages end with a period, or even with ". ".
        let reason = self.0.trim_end_matches(['.', ' ']);
        write!(f, "there is no usable graphics driver: {reason}")
    }
}

impl std::error::Error for NoGraphics {}

/// `eframe::Error` is not `Send + Sync`, so it cannot be converted with `?`.
fn window_error(error: eframe::Error) -> anyhow::Error {
    match error {
        eframe::Error::Glutin(_)
        | eframe::Error::NoGlutinConfigs(..)
        | eframe::Error::OpenGL(_) => NoGraphics(error.to_string()).into(),
        error => anyhow::anyhow!("the window cannot be opened: {error}"),
    }
}

/// Writes down where it went wrong if Cairn crashes, for the next start.
fn watch_for_crashes(config_dir: &Path) {
    let file = CrashFile::new(config_dir.join(app::CRASH_FILE));
    let usual = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        file.record(info);
        // It prints the message, which can hold anything. Only for developers.
        if cfg!(debug_assertions) {
            usual(info);
        }
    }));
}

fn run() -> anyhow::Result<()> {
    let default = ProjectDirs::from("", "", APP_TITLE).map(|dirs| dirs.config_dir().to_owned());
    let config_dir = config_dir(std::env::var_os(CONFIG_DIR_VARIABLE), default)
        .ok_or_else(|| anyhow::anyhow!("no home directory found; set {CONFIG_DIR_VARIABLE}"))?;

    watch_for_crashes(&config_dir);

    // OpenSSH uses the same place on every system.
    let openssh_known_hosts =
        UserDirs::new().map(|dirs| dirs.home_dir().join(".ssh").join("known_hosts"));

    // Without a keychain Cairn still works; it just cannot save passwords.
    let secrets: Arc<dyn SecretStore> = match Keychain::open() {
        Ok(keychain) => Arc::new(keychain),
        Err(error) => Arc::new(NoStore::new(error)),
    };

    let icon = logo::icon().map_err(|error| anyhow::anyhow!("invalid icon: {error}"))?;
    let window = egui::ViewportBuilder::default()
        .with_title(APP_TITLE)
        .with_app_id(APP_ID)
        .with_icon(icon)
        .with_inner_size(INITIAL_WINDOW_SIZE)
        .with_min_inner_size(MIN_WINDOW_SIZE);
    let options = eframe::NativeOptions {
        viewport: window_frame::without_title_bar(window, platform()),
        // Otherwise egui turns Ctrl+C/X/V into clipboard events before the app
        // sees a key press, and the Keymap must see those keys.
        clipboard_shortcuts: false,
        event_loop_builder: event_loop_builder(),
        ..Default::default()
    };

    eframe::run_native(
        APP_TITLE,
        options,
        Box::new(move |cc| {
            let app = CairnApp::new(
                &cc.egui_ctx,
                &config_dir,
                openssh_known_hosts,
                secrets,
                platform(),
            )?;
            Ok(Box::new(app))
        }),
    )
    .map_err(window_error)
}

/// The override if it is set and not empty, otherwise the default.
fn config_dir(overridden: Option<OsString>, default: Option<PathBuf>) -> Option<PathBuf> {
    overridden
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .or(default)
}

/// On macOS this turns off the default menu, whose "Quit" ends the app without
/// asking about running shells.
#[cfg(target_os = "macos")]
fn event_loop_builder() -> Option<eframe::EventLoopBuilderHook> {
    use winit::platform::macos::EventLoopBuilderExtMacOS as _;

    Some(Box::new(|builder| {
        builder.with_default_menu(false);
    }))
}

#[cfg(not(target_os = "macos"))]
fn event_loop_builder() -> Option<eframe::EventLoopBuilderHook> {
    None
}

fn platform() -> Platform {
    if cfg!(target_os = "windows") {
        Platform::Windows
    } else if cfg!(target_os = "macos") {
        Platform::MacOs
    } else {
        Platform::Linux
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_missing_driver_is_explained_in_clean_sentences() {
        let error = NoGraphics("OpenGL: egui_glow requires opengl 2.0+. ".to_owned()).into();
        let text = start_problem(&error);
        assert!(text.contains("requires opengl 2.0+.\n\n"), "{text}");
    }

    #[test]
    fn a_problem_at_the_start_says_what_to_do() {
        let text = start_problem(&NoGraphics("no config".into()).into());
        assert!(text.starts_with("There is no usable graphics driver: no config.\n"));
        assert!(text.contains("driver of the graphics card"));
        let text = start_problem(&anyhow::anyhow!("bad").context("cannot start the threads"));
        assert!(
            text.starts_with("Cannot start the threads: bad.\n"),
            "{text}"
        );
        assert!(text.contains("try again"));
    }

    #[test]
    fn the_variable_overrides_the_config_directory_unless_empty() {
        let default = Some(PathBuf::from("default"));
        let resolve = |value: Option<&str>| config_dir(value.map(OsString::from), default.clone());

        assert_eq!(resolve(Some("other")), Some(PathBuf::from("other")));
        assert_eq!(resolve(Some("")), default);
        assert_eq!(resolve(None), default);
        assert_eq!(config_dir(None, None), None);
    }
}
