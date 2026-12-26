//! Reading and writing the settings file.

use std::ffi::OsString;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::{Settings, SettingsError, ThemeChoice};
use crate::files::{Replacement, create_new};
use crate::keymap::PresetId;
use crate::suggest::CommandOptions;

const SCHEMA: i64 = 1;

/// What a successful save did besides writing the settings.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SaveOutcome {
    /// Where the previous file was moved because it did not load.
    pub backup: Option<PathBuf>,
}

/// The settings file at a path chosen by the app.
#[derive(Debug, Clone)]
pub struct SettingsStore {
    path: PathBuf,
}

impl SettingsStore {
    /// A store for the file at `path`. Nothing is read or created yet.
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into() }
    }

    /// The settings file.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Reads the settings. A missing file holds the defaults. Unknown fields
    /// are ignored.
    ///
    /// # Errors
    ///
    /// Fails if the file cannot be read, is not a valid settings file, or uses
    /// an unknown schema.
    pub fn load(&self) -> Result<Settings, SettingsError> {
        let text = match fs::read_to_string(&self.path) {
            Ok(text) => text,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return Ok(Settings::default());
            }
            Err(source) => {
                return Err(SettingsError::Read {
                    path: self.path.clone(),
                    source,
                });
            }
        };
        let parse_error = |source| SettingsError::Parse {
            path: self.path.clone(),
            source,
        };

        // Check the schema first, so that a newer file is reported as such and
        // not as a file with invalid values.
        let header: Header = toml::from_str(&text).map_err(parse_error)?;
        if header.schema != SCHEMA {
            return Err(SettingsError::UnsupportedSchema {
                path: self.path.clone(),
                found: header.schema,
            });
        }

        let file: SettingsFile = toml::from_str(&text).map_err(parse_error)?;
        Ok(Settings {
            keymap_preset: file.keymap_preset,
            theme: file
                .theme
                .as_deref()
                .map(ThemeChoice::from_name)
                .unwrap_or_default(),
            animations: file.animations.unwrap_or(true),
            commands: CommandOptions {
                suggest: file.suggest_commands.unwrap_or(true),
                mark_unknown: file.mark_unknown_commands.unwrap_or(true),
                remember: file.remember_commands.unwrap_or(true),
                start_fish: file.start_fish.unwrap_or(true),
            },
        })
    }

    /// Writes the settings, creating parent directories as needed. The file is
    /// replaced in one step, so it is never seen half written.
    ///
    /// An existing file that does not load is first renamed to the file name
    /// followed by `.bak`, or `.bak1`, `.bak2`, and so on when that is taken.
    ///
    /// # Errors
    ///
    /// Fails if the settings cannot be written, or if a file that does not load
    /// cannot be backed up. The existing file then stays in place.
    pub fn save(&self, settings: &Settings) -> Result<SaveOutcome, SettingsError> {
        let text = toml::to_string(&SettingsFile {
            schema: SCHEMA,
            keymap_preset: settings.keymap_preset.clone(),
            // Only what differs from the defaults.
            theme: Some(settings.theme)
                .filter(|theme| *theme != ThemeChoice::default())
                .map(|theme| theme.name().to_owned()),
            animations: (!settings.animations).then_some(false),
            suggest_commands: (!settings.commands.suggest).then_some(false),
            mark_unknown_commands: (!settings.commands.mark_unknown).then_some(false),
            remember_commands: (!settings.commands.remember).then_some(false),
            start_fish: (!settings.commands.start_fish).then_some(false),
        })
        .map_err(|source| SettingsError::Serialize {
            path: self.path.clone(),
            source,
        })?;

        // The new content is complete on disk before the old file is touched.
        let replacement = Replacement::prepare(&self.path, text.as_bytes())
            .map_err(|source| self.write_error(source))?;
        self.replace_with(replacement)
    }

    fn replace_with(&self, replacement: Replacement) -> Result<SaveOutcome, SettingsError> {
        // A directory is not a settings file and is never moved aside; renaming
        // over it fails below.
        let backup = if self.load().is_err() && !self.path.is_dir() {
            let backup = back_up(&self.path).map_err(|source| SettingsError::Backup {
                path: self.path.clone(),
                source,
            })?;
            Some(backup)
        } else {
            None
        };

        if let Err(source) = replacement.commit() {
            if let Some(backup) = &backup {
                // Best effort: put the original back where it was.
                let _ = fs::rename(backup, &self.path);
            }
            return Err(self.write_error(source));
        }
        Ok(SaveOutcome { backup })
    }

    fn write_error(&self, source: io::Error) -> SettingsError {
        SettingsError::Write {
            path: self.path.clone(),
            source,
        }
    }
}

/// Moves the file at `path` to the first free backup name.
fn back_up(path: &Path) -> io::Result<PathBuf> {
    let mut number = 0_u64;
    loop {
        let mut name = OsString::from(path);
        name.push(".bak");
        if number > 0 {
            name.push(number.to_string());
        }
        let backup = PathBuf::from(name);
        // Claiming the name first keeps `rename`, which replaces files, from
        // overwriting a backup made by someone else.
        if create_new(&backup)?.is_some() {
            if let Err(error) = fs::rename(path, &backup) {
                let _ = fs::remove_file(&backup);
                return Err(error);
            }
            return Ok(backup);
        }
        number += 1;
    }
}

#[derive(Deserialize)]
struct Header {
    schema: i64,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
struct SettingsFile {
    schema: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    keymap_preset: Option<PresetId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    theme: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    animations: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    suggest_commands: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    mark_unknown_commands: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    remember_commands: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    start_fish: Option<bool>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    fn store() -> (TempDir, SettingsStore) {
        let dir = tempfile::tempdir().unwrap();
        let store = SettingsStore::new(dir.path().join("settings.toml"));
        (dir, store)
    }

    fn chosen(id: &str) -> Settings {
        Settings {
            keymap_preset: Some(id.parse().unwrap()),
            ..Settings::default()
        }
    }

    fn names(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }

    #[test]
    fn a_missing_file_holds_the_defaults() {
        let (dir, store) = store();
        assert_eq!(store.path(), dir.path().join("settings.toml"));
        assert_eq!(store.load().unwrap(), Settings::default());
        assert!(names(dir.path()).is_empty());
    }

    #[test]
    fn round_trips_a_choice_and_replaces_it() {
        let (_dir, store) = store();
        for id in ["vim-friendly", "windows"] {
            assert_eq!(store.save(&chosen(id)).unwrap(), SaveOutcome::default());
            assert_eq!(store.load().unwrap(), chosen(id));
        }
        assert_eq!(
            fs::read_to_string(store.path()).unwrap(),
            "schema = 1\nkeymap-preset = \"windows\"\n"
        );
    }

    #[test]
    fn round_trips_the_look() {
        let (_dir, store) = store();
        for theme in ThemeChoice::ALL {
            for animations in [true, false] {
                let settings = Settings {
                    theme,
                    animations,
                    ..chosen("windows")
                };
                store.save(&settings).unwrap();
                assert_eq!(store.load().unwrap(), settings);
            }
        }
        assert_eq!(
            fs::read_to_string(store.path()).unwrap(),
            "schema = 1\nkeymap-preset = \"windows\"\ntheme = \"light\"\nanimations = false\n"
        );
    }

    #[test]
    fn round_trips_what_is_suggested() {
        let (_dir, store) = store();
        let all = CommandOptions::default();
        for commands in [
            CommandOptions {
                suggest: false,
                ..all
            },
            CommandOptions {
                mark_unknown: false,
                ..all
            },
            CommandOptions {
                remember: false,
                ..all
            },
            CommandOptions {
                start_fish: false,
                ..all
            },
            all,
        ] {
            let settings = Settings {
                commands,
                ..Settings::default()
            };
            store.save(&settings).unwrap();
            assert_eq!(store.load().unwrap(), settings);
        }
        // Only what differs from the defaults.
        assert_eq!(fs::read_to_string(store.path()).unwrap(), "schema = 1\n");
    }

    #[test]
    fn an_unknown_theme_follows_the_system() {
        let (_dir, store) = store();
        fs::write(
            store.path(),
            "schema = 1\nkeymap-preset = \"windows\"\ntheme = \"neon\"\n",
        )
        .unwrap();
        assert_eq!(store.load().unwrap(), chosen("windows"));
    }

    #[test]
    fn round_trips_no_choice() {
        let (_dir, store) = store();
        store.save(&Settings::default()).unwrap();
        assert_eq!(fs::read_to_string(store.path()).unwrap(), "schema = 1\n");
        assert_eq!(store.load().unwrap(), Settings::default());
    }

    #[test]
    fn creates_nested_directories() {
        let dir = tempfile::tempdir().unwrap();
        let store = SettingsStore::new(dir.path().join("a").join("b").join("settings.toml"));
        store.save(&chosen("macos")).unwrap();
        assert_eq!(store.load().unwrap(), chosen("macos"));
    }

    #[test]
    fn accepts_unknown_fields() {
        let (_dir, store) = store();
        let text = "schema = 1\nkeymap-preset = \"macos\"\nnew-field = 1\n[new-table]\nx = 2\n";
        fs::write(store.path(), text).unwrap();
        assert_eq!(store.load().unwrap(), chosen("macos"));
        assert_eq!(store.save(&chosen("macos")).unwrap().backup, None);
    }

    #[test]
    fn reports_typed_errors_that_name_the_path() {
        let (_dir, store) = store();
        let load = |bytes: &[u8]| {
            fs::write(store.path(), bytes).unwrap();
            let error = store.load().unwrap_err();
            let path = store.path().display().to_string();
            assert!(error.to_string().contains(&path), "{error}");
            error
        };

        for text in [
            "schema = [",
            "keymap-preset = \"windows\"\n",
            "schema = 1\nkeymap-preset = \"../x\"\n",
            "schema = 1\nkeymap-preset = 3\n",
        ] {
            assert!(
                matches!(load(text.as_bytes()), SettingsError::Parse { .. }),
                "{text}"
            );
        }
        assert!(matches!(
            load(b"schema = 2\nkeymap-preset = 3\n"),
            SettingsError::UnsupportedSchema { found: 2, .. }
        ));
        assert!(matches!(load(b"\xff\xfe"), SettingsError::Read { .. }));
    }

    #[test]
    fn saving_over_a_broken_file_keeps_its_bytes() {
        for broken in [&b"schema = [\r\n"[..], b"\xff\x00", b"schema = 2\n"] {
            let (dir, store) = store();
            fs::write(store.path(), broken).unwrap();
            let backup = store.save(&chosen("windows")).unwrap().backup.unwrap();
            assert_eq!(backup, dir.path().join("settings.toml.bak"));
            assert_eq!(fs::read(backup).unwrap(), broken);
            assert_eq!(store.load().unwrap(), chosen("windows"));
            assert_eq!(names(dir.path()), ["settings.toml", "settings.toml.bak"]);
        }
    }

    #[test]
    fn later_backups_do_not_overwrite_earlier_ones() {
        let (dir, store) = store();
        // A directory also takes a backup name.
        fs::create_dir(dir.path().join("settings.toml.bak1")).unwrap();
        for (broken, name) in [
            ("first [", "settings.toml.bak"),
            ("second [", "settings.toml.bak2"),
            ("third [", "settings.toml.bak3"),
        ] {
            fs::write(store.path(), broken).unwrap();
            let outcome = store.save(&Settings::default()).unwrap();
            assert_eq!(outcome.backup, Some(dir.path().join(name)));
        }
        for (name, content) in [
            ("settings.toml.bak", "first ["),
            ("settings.toml.bak2", "second ["),
            ("settings.toml.bak3", "third ["),
        ] {
            assert_eq!(fs::read_to_string(dir.path().join(name)).unwrap(), content);
        }
    }

    #[test]
    fn a_failed_backup_leaves_the_original_in_place() {
        let dir = tempfile::tempdir().unwrap();
        // The name fits the 255 character limit, but not with `.bak` added.
        let name = "s".repeat(253);
        let store = SettingsStore::new(dir.path().join(&name));
        fs::write(store.path(), "broken [").unwrap();

        let error = store.save(&chosen("windows")).unwrap_err();
        assert!(matches!(error, SettingsError::Backup { .. }), "{error:?}");
        assert_eq!(fs::read_to_string(store.path()).unwrap(), "broken [");
        assert_eq!(names(dir.path()), [name]);
    }

    #[test]
    fn a_failed_write_leaves_nothing_behind() {
        let (dir, store) = store();
        fs::create_dir(store.path()).unwrap();
        let error = store.save(&chosen("windows")).unwrap_err();
        assert!(matches!(error, SettingsError::Write { .. }), "{error:?}");
        assert!(store.path().is_dir());
        assert_eq!(names(dir.path()), ["settings.toml"]);
    }

    #[test]
    fn a_successful_save_leaves_no_temporary_file() {
        let (dir, store) = store();
        store.save(&chosen("windows")).unwrap();
        store.save(&chosen("macos")).unwrap();
        assert_eq!(names(dir.path()), ["settings.toml"]);
    }
}
