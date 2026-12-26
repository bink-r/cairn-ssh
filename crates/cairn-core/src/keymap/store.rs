//! Saving, renaming, and deleting custom presets.
//!
//! A preset is one file, `<id>.toml`. It is never written in a form that Cairn
//! cannot read back, and a file that Cairn cannot read is never overwritten.

use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::time::Duration;

use super::preset_id::MAX_LENGTH;
use super::{BuiltinPreset, Keymap, KeymapCatalog, KeymapError, PresetError, PresetId};
use crate::files::{self, FileLock, LockError, Replacement};

const MAX_FILE_BYTES: usize = 16 * 1024 * 1024;

/// How long another copy of Cairn may keep a file to itself. Saving takes
/// milliseconds.
const LOCK_TIMEOUT: Duration = Duration::from_secs(1);

const MAX_LABEL_CHARS: usize = 64;

/// The id for a label that has no letter or digit to make one from.
const FALLBACK_ID: &str = "preset";

/// Changes the custom presets in a directory.
///
/// Comments in a file are not kept when it is changed.
#[derive(Debug, Clone)]
pub struct PresetStore {
    dir: PathBuf,
}

impl PresetStore {
    /// A store for the presets in `dir`. Nothing is read or created yet.
    pub fn new(dir: PathBuf) -> Self {
        Self { dir }
    }

    /// Saves a copy of `source` as a new custom preset called `label`. Its id
    /// is made from the label, with a number if the name is taken.
    ///
    /// Waits for the disk.
    ///
    /// # Errors
    ///
    /// Fails if the label is empty, longer than 64 characters, or holds control
    /// characters, or if the file cannot be written.
    pub fn create(&self, source: &Keymap, label: &str) -> Result<Keymap, PresetError> {
        let label = checked_label(label)?;
        self.check_free(label, None)?;
        fs::create_dir_all(&self.dir).map_err(|source| write_error(&self.dir, source))?;
        let (id, path) = self.claim(&id_from(label))?;

        let mut copy = source.clone();
        copy.id = id;
        copy.label = label.to_owned();
        // The claimed file is still empty, so it must not stay behind.
        save(&path, &copy).inspect_err(|_| {
            // The reason for failing matters more than a failed cleanup.
            let _ = fs::remove_file(&path);
        })
    }

    /// Reads the preset again, changes it, and saves it. Only the bindings are
    /// kept from `change`; the id and the label stay as they are.
    ///
    /// Waits for the disk, and up to a second for another copy of Cairn.
    ///
    /// # Errors
    ///
    /// Fails, leaving the file as it was, if the preset is built-in or gone, if
    /// its file cannot be read, is not valid, or cannot be written, or if
    /// `change` fails.
    pub fn change(
        &self,
        id: &PresetId,
        change: impl FnOnce(&mut Keymap) -> Result<(), KeymapError>,
    ) -> Result<Keymap, PresetError> {
        self.edit(id, |keymap| {
            let label = keymap.label.clone();
            change(keymap)?;
            keymap.label = label;
            Ok(())
        })
    }

    /// Changes the label. The id and the file name stay, so that the user's
    /// choice of preset stays valid.
    ///
    /// Waits for the disk, and up to a second for another copy of Cairn.
    ///
    /// # Errors
    ///
    /// Fails, leaving the file as it was, if the label is empty, longer than 64
    /// characters, or holds control characters, if the preset is built-in or
    /// gone, or if its file cannot be read, is not valid, or cannot be written.
    pub fn rename(&self, id: &PresetId, label: &str) -> Result<Keymap, PresetError> {
        let label = checked_label(label)?;
        self.check_free(label, Some(id))?;
        self.edit(id, |keymap| {
            keymap.label = label.to_owned();
            Ok(())
        })
    }

    /// Removes the file of a preset, also one that Cairn cannot read. A preset
    /// that is already gone is not an error.
    ///
    /// Waits for the disk, and up to a second for another copy of Cairn.
    ///
    /// # Errors
    ///
    /// Fails if the preset is built-in or its file cannot be removed.
    pub fn delete(&self, id: &PresetId) -> Result<(), PresetError> {
        let path = self.custom_path(id)?;
        let _lock = lock(&path)?;
        match fs::remove_file(&path) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => Err(write_error(&path, error)),
            _ => Ok(()),
        }
    }

    fn path(&self, id: &PresetId) -> PathBuf {
        self.dir.join(format!("{id}.toml"))
    }

    /// The file of a preset that may be changed.
    fn custom_path(&self, id: &PresetId) -> Result<PathBuf, PresetError> {
        if is_builtin(id) {
            return Err(PresetError::BuiltIn { id: id.clone() });
        }
        Ok(self.path(id))
    }

    fn edit(
        &self,
        id: &PresetId,
        edit: impl FnOnce(&mut Keymap) -> Result<(), KeymapError>,
    ) -> Result<Keymap, PresetError> {
        let path = self.custom_path(id)?;
        let _lock = lock(&path)?;
        let before = load(&path, id)?;
        let mut keymap = before.clone();
        edit(&mut keymap).map_err(|source| PresetError::Change {
            path: path.clone(),
            source,
        })?;
        // `edit` could have put another keymap in its place.
        keymap.id = id.clone();
        if keymap == before {
            // Writing would only lose the comments in the file.
            return Ok(before);
        }
        save(&path, &keymap)
    }

    /// Creates an empty file for a new preset, under the first free id that
    /// starts with `base`.
    /// Two presets with the same name could not be told apart. Presets that cannot be
    /// read are not shown, so they do not count.
    fn check_free(&self, label: &str, own: Option<&PresetId>) -> Result<(), PresetError> {
        let builtin = KeymapCatalog::builtin();
        let builtin = builtin.iter().flat_map(KeymapCatalog::iter).cloned();
        let files = fs::read_dir(&self.dir).into_iter().flatten().flatten();
        let custom = files.filter_map(|file| {
            let path = file.path();
            let is_preset = path
                .extension()
                .is_some_and(|extension| extension == "toml");
            let id: PresetId = path.file_stem()?.to_str()?.parse().ok()?;
            let is_other = is_preset && !is_builtin(&id) && Some(&id) != own;
            is_other.then(|| load(&path, &id).ok()).flatten()
        });
        if builtin.chain(custom).any(|other| other.has_label(label)) {
            return Err(PresetError::LabelTaken {
                label: label.to_owned(),
            });
        }
        Ok(())
    }

    fn claim(&self, base: &str) -> Result<(PresetId, PathBuf), PresetError> {
        let mut number = 1_u64;
        loop {
            let id = numbered(base, number);
            number += 1;
            if is_builtin(&id) {
                continue;
            }
            let path = self.path(&id);
            match files::create_new(&path) {
                // The file is closed here; Windows cannot replace an open one.
                Ok(Some(_)) => return Ok((id, path)),
                Ok(None) => {}
                Err(source) => return Err(write_error(&path, source)),
            }
        }
    }
}

fn is_builtin(id: &PresetId) -> bool {
    BuiltinPreset::ALL.iter().any(|preset| preset.id() == *id)
}

/// The label without surrounding space, if it can be used.
fn checked_label(label: &str) -> Result<&str, PresetError> {
    let label = label.trim();
    let length = label.chars().count();
    if (1..=MAX_LABEL_CHARS).contains(&length) && !label.chars().any(char::is_control) {
        Ok(label)
    } else {
        Err(PresetError::Label)
    }
}

/// The id that fits a label best. It is a valid [`PresetId`].
fn id_from(label: &str) -> String {
    let words: Vec<String> = label
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|word| !word.is_empty())
        .map(str::to_ascii_lowercase)
        .collect();
    let mut id = words.join("-");
    id.truncate(MAX_LENGTH);
    let id = id.trim_end_matches('-');
    if id.is_empty() {
        FALLBACK_ID.to_owned()
    } else if is_device_name(id) {
        format!("{FALLBACK_ID}-{id}")
    } else {
        id.to_owned()
    }
}

/// Whether Windows keeps this file name for a device.
fn is_device_name(name: &str) -> bool {
    matches!(name, "con" | "prn" | "aux" | "nul")
        || name
            .strip_prefix("com")
            .or_else(|| name.strip_prefix("lpt"))
            .is_some_and(|rest| matches!(rest.as_bytes(), [b'0'..=b'9']))
}

/// The `number`th id to try for `base`, which comes from [`id_from`]. The first
/// is `base` itself, then `base-2`, and so on.
fn numbered(base: &str, number: u64) -> PresetId {
    if number == 1 {
        return PresetId(base.to_owned());
    }
    let suffix = format!("-{number}");
    // An id is ASCII, so any length is a character border.
    let kept = &base[..base.len().min(MAX_LENGTH - suffix.len())];
    PresetId(format!("{}{suffix}", kept.trim_end_matches('-')))
}

fn load(path: &Path, id: &PresetId) -> Result<Keymap, PresetError> {
    let read_error = |source| PresetError::Read {
        path: path.to_owned(),
        source,
    };
    let file = File::open(path).map_err(|error| match error.kind() {
        io::ErrorKind::NotFound => PresetError::NotFound {
            path: path.to_owned(),
        },
        _ => read_error(error),
    })?;
    let mut text = String::new();
    file.take(MAX_FILE_BYTES as u64 + 1)
        .read_to_string(&mut text)
        .and_then(|_| check_size(text.len()))
        .map_err(read_error)?;
    Keymap::from_toml(id.clone(), &text).map_err(|source| PresetError::Invalid {
        path: path.to_owned(),
        source,
    })
}

/// Replaces the file, and returns the keymap as it will be read from it.
fn save(path: &Path, keymap: &Keymap) -> Result<Keymap, PresetError> {
    let invalid = |source| PresetError::Change {
        path: path.to_owned(),
        source,
    };
    let text = keymap.to_toml().map_err(invalid)?;
    // The file groups the bindings, so their order can differ from `keymap`.
    // This also makes sure that the file can be read again.
    let saved = Keymap::from_toml(keymap.id.clone(), &text).map_err(invalid)?;
    check_size(text.len())
        .and_then(|()| Replacement::prepare(path, text.as_bytes()))
        .and_then(Replacement::commit)
        .map_err(|source| write_error(path, source))?;
    Ok(saved)
}

fn check_size(length: usize) -> io::Result<()> {
    if length > MAX_FILE_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::FileTooLarge,
            "the file is larger than 16 MiB",
        ));
    }
    Ok(())
}

fn lock(path: &Path) -> Result<FileLock, PresetError> {
    FileLock::acquire(path, LOCK_TIMEOUT).map_err(|error| match error {
        LockError::Busy => PresetError::Busy {
            path: path.to_owned(),
        },
        LockError::Io(source) => write_error(path, source),
    })
}

fn write_error(path: &Path, source: io::Error) -> PresetError {
    PresetError::Write {
        path: path.to_owned(),
        source,
    }
}

#[cfg(test)]
mod tests {
    use std::thread;

    use super::*;
    use crate::keymap::{Action, Binding, Condition, KeymapCatalog};

    const COMMENTED: &str = "# mine\nschema = 1\nlabel = \"Mine\"\n\
        [[bindings]]\naction = \"copy\"\nkeys = [\"Alt+C\"]\n";

    fn store() -> (tempfile::TempDir, PresetStore) {
        let dir = tempfile::tempdir().unwrap();
        let store = PresetStore::new(dir.path().join("keymaps"));
        (dir, store)
    }

    fn windows() -> Keymap {
        let catalog = KeymapCatalog::builtin().unwrap();
        catalog.get(&BuiltinPreset::Windows.id()).unwrap().clone()
    }

    #[test]
    fn no_two_presets_have_the_same_name() {
        let (dir, store) = store();
        let mine = store.create(&windows(), "Mine").unwrap();
        let taken = |result| matches!(result, Err(PresetError::LabelTaken { .. }));
        for label in ["Mine", " mine ", windows().label()] {
            assert!(taken(store.create(&windows(), label)), "{label}");
        }
        let other = store.create(&windows(), "Other").unwrap();
        assert!(taken(store.rename(other.id(), "MINE")));
        // Its own name in other letters is fine.
        store.rename(mine.id(), "mine").unwrap();

        let mut catalog = KeymapCatalog::builtin().unwrap();
        let copy = format!("{} copy", windows().label());
        assert_eq!(catalog.name_for_copy(&windows()), copy);
        store.create(&windows(), &copy).unwrap();
        catalog.load_custom(&dir.path().join("keymaps"));
        assert_eq!(catalog.name_for_copy(&windows()), format!("{copy} 2"));
    }

    fn id(text: &str) -> PresetId {
        text.parse().unwrap()
    }

    fn alt(key: &str, action: Action) -> Binding {
        Binding {
            chord: format!("Alt+{key}").parse().unwrap(),
            action,
            when: Condition::Always,
        }
    }

    /// The preset as the app would load it. Nothing may be skipped.
    fn loaded(store: &PresetStore, id: &PresetId) -> Option<Keymap> {
        let mut catalog = KeymapCatalog::builtin().unwrap();
        let issues = catalog.load_custom(&store.dir);
        assert!(issues.is_empty(), "{issues:?}");
        catalog.get(id).cloned()
    }

    fn write(store: &PresetStore, name: &str, content: &[u8]) -> PathBuf {
        fs::create_dir_all(&store.dir).unwrap();
        let path = store.dir.join(name);
        fs::write(&path, content).unwrap();
        path
    }

    #[test]
    fn a_new_preset_is_a_copy_that_the_catalog_loads() {
        let (_dir, store) = store();
        let source = windows();
        let preset = store.create(&source, "  My keys ").unwrap();

        assert_eq!(preset.id(), &id("my-keys"));
        assert_eq!(preset.label(), "My keys");
        assert_eq!(preset.bindings(), source.bindings());
        assert_eq!(loaded(&store, preset.id()), Some(preset));
    }

    #[test]
    fn what_is_returned_is_what_is_loaded() {
        let (_dir, store) = store();
        let preset = store.create(&windows(), "Mine").unwrap();
        // The new key joins the earlier ones of its action in the file.
        let changed = store
            .change(preset.id(), |keymap| keymap.bind(alt("C", Action::Copy)))
            .unwrap();
        assert!(changed.bindings().contains(&alt("C", Action::Copy)));
        assert_eq!(loaded(&store, preset.id()), Some(changed));
    }

    #[test]
    fn ids_come_from_labels() {
        let long = "a".repeat(64);
        let dash_at_the_end = format!("{} b", "a".repeat(63));
        let cases = [
            ("Mine", "mine"),
            ("My Keys 2", "my-keys-2"),
            ("  --Vim & tmux!!  ", "vim-tmux"),
            ("a__b..c", "a-b-c"),
            (r"..\..\etc/passwd", "etc-passwd"),
            ("Één toets", "n-toets"),
            ("日本語", "preset"),
            ("---", "preset"),
            ("CON", "preset-con"),
            ("prn", "preset-prn"),
            ("Aux.", "preset-aux"),
            ("nul", "preset-nul"),
            ("com0", "preset-com0"),
            ("COM9", "preset-com9"),
            ("lpt1", "preset-lpt1"),
            ("com10", "com10"),
            ("com", "com"),
            ("console", "console"),
            (long.as_str(), long.as_str()),
            (dash_at_the_end.as_str(), &long[..63]),
        ];
        for (label, expected) in cases {
            let made = id_from(label);
            assert_eq!(made, expected, "{label:?}");
            assert!(made.parse::<PresetId>().is_ok(), "{label:?}");
        }
    }

    #[test]
    fn numbered_ids_stay_within_the_length_limit() {
        let long = "a".repeat(64);
        assert_eq!(numbered(&long, 2), id(&format!("{}-2", "a".repeat(62))));
        assert_eq!(numbered(&long, 10), id(&format!("{}-10", "a".repeat(61))));
        let dash = format!("{}-b", "a".repeat(61));
        assert_eq!(numbered(&dash, 2), id(&format!("{}-2", "a".repeat(61))));
    }

    #[test]
    fn labels_are_checked() {
        let (_dir, store) = store();
        let preset = store.create(&windows(), "Mine").unwrap();
        let before = fs::read(store.path(preset.id())).unwrap();

        for label in ["", "   ", "a\nb", "a\u{7f}", &"é".repeat(65)] {
            assert!(
                matches!(store.create(&windows(), label), Err(PresetError::Label)),
                "{label:?}"
            );
            assert!(
                matches!(store.rename(preset.id(), label), Err(PresetError::Label)),
                "{label:?}"
            );
        }
        assert_eq!(fs::read(store.path(preset.id())).unwrap(), before);
        assert_eq!(fs::read_dir(&store.dir).unwrap().count(), 1);

        let longest = "é".repeat(64);
        assert_eq!(store.create(&windows(), &longest).unwrap().label(), longest);
    }

    #[test]
    fn taken_names_get_a_number_and_are_not_overwritten() {
        let (_dir, store) = store();
        let valid = write(&store, "mine.toml", COMMENTED.as_bytes());
        let broken = write(&store, "mine-2.toml", b"\xff not a keymap");
        let folder = store.dir.join("mine-3.toml");
        fs::create_dir(&folder).unwrap();
        // Also on a file system that does not tell upper and lower case apart.
        let empty = write(&store, "mine-4.toml", b"");

        // Another name, which leads to the same file name.
        let preset = store.create(&windows(), "Mine!").unwrap();

        assert_eq!(preset.id(), &id("mine-5"));
        assert_eq!(fs::read(valid).unwrap(), COMMENTED.as_bytes());
        assert_eq!(fs::read(broken).unwrap(), b"\xff not a keymap");
        assert_eq!(fs::read(empty).unwrap(), b"");
        assert!(folder.is_dir());
    }

    #[test]
    fn a_new_preset_never_takes_a_built_in_name() {
        let (_dir, store) = store();
        for (label, expected) in [("Windows!", "windows-2"), ("macOS!", "macos-2")] {
            let preset = store.create(&windows(), label).unwrap();
            assert_eq!(preset.id(), &id(expected));
            assert!(!store.dir.join(format!("{}.toml", id_from(label))).exists());
        }
    }

    #[test]
    fn built_in_presets_are_refused() {
        let (_dir, store) = store();
        for preset in BuiltinPreset::ALL {
            let id = preset.id();
            // Even if someone made a file with that name.
            let path = write(&store, &format!("{id}.toml"), COMMENTED.as_bytes());
            let results = [
                store.change(&id, |_| Ok(())).map(drop),
                store.rename(&id, "Other").map(drop),
                store.delete(&id),
            ];
            for result in results {
                assert!(
                    matches!(result, Err(PresetError::BuiltIn { .. })),
                    "{result:?}"
                );
            }
            assert_eq!(fs::read(path).unwrap(), COMMENTED.as_bytes());
        }
    }

    #[test]
    fn a_failed_change_leaves_the_bytes_alone() {
        let (_dir, store) = store();
        let path = write(&store, "mine.toml", COMMENTED.as_bytes());

        let error = store
            .change(&id("mine"), |keymap| {
                keymap.bind(alt("V", Action::Paste))?;
                keymap.bind(alt("C", Action::Paste))
            })
            .unwrap_err();

        assert!(matches!(
            error,
            PresetError::Change {
                source: KeymapError::Conflict { .. },
                ..
            }
        ));
        assert!(error.to_string().contains("mine.toml"), "{error}");
        assert_eq!(fs::read(path).unwrap(), COMMENTED.as_bytes());
    }

    #[test]
    fn a_change_that_changes_nothing_keeps_the_comments() {
        let (_dir, store) = store();
        let path = write(&store, "mine.toml", COMMENTED.as_bytes());
        store.change(&id("mine"), |_| Ok(())).unwrap();
        store.rename(&id("mine"), "Mine").unwrap();
        assert_eq!(fs::read(path).unwrap(), COMMENTED.as_bytes());
    }

    #[test]
    fn a_change_cannot_swap_the_id_or_the_label() {
        let (_dir, store) = store();
        write(&store, "mine.toml", COMMENTED.as_bytes());
        let other = windows();

        let changed = store
            .change(&id("mine"), |keymap| {
                *keymap = other.clone();
                Ok(())
            })
            .unwrap();

        assert_eq!(changed.id(), &id("mine"));
        assert_eq!(changed.label(), "Mine");
        assert_eq!(changed.bindings(), other.bindings());
        assert_eq!(loaded(&store, &id("mine")), Some(changed));
    }

    #[test]
    fn broken_files_are_not_changed_but_can_be_deleted() {
        let (_dir, store) = store();
        let contents: [&[u8]; 3] = [b"schema = [", b"schema = 2\nlabel = \"New\"\n", b"\xff"];
        for content in contents {
            let path = write(&store, "mine.toml", content);
            let results = [
                store.change(&id("mine"), |_| Ok(())),
                store.rename(&id("mine"), "Other"),
            ];
            for result in results {
                let error = result.unwrap_err();
                assert!(
                    matches!(
                        error,
                        PresetError::Invalid { .. } | PresetError::Read { .. }
                    ),
                    "{error:?}"
                );
                assert!(error.to_string().contains("mine.toml"), "{error}");
            }
            assert_eq!(fs::read(&path).unwrap(), content);

            store.delete(&id("mine")).unwrap();
            assert!(!path.exists());
        }
    }

    #[test]
    fn a_missing_preset_is_not_found_and_not_created() {
        let (_dir, store) = store();
        for result in [
            store.change(&id("gone"), |_| Ok(())),
            store.rename(&id("gone"), "Other"),
        ] {
            assert!(
                matches!(result, Err(PresetError::NotFound { .. })),
                "{result:?}"
            );
        }
        assert!(!store.path(&id("gone")).exists());
    }

    #[test]
    fn rename_keeps_the_id_and_the_bindings() {
        let (_dir, store) = store();
        let preset = store.create(&windows(), "Mine").unwrap();
        let renamed = store.rename(preset.id(), " Work ").unwrap();

        assert_eq!(renamed.id(), preset.id());
        assert_eq!(renamed.label(), "Work");
        assert_eq!(renamed.bindings(), preset.bindings());
        assert!(!store.path(&id("work")).exists());
        assert_eq!(loaded(&store, preset.id()), Some(renamed));
    }

    #[test]
    fn delete_removes_the_preset_and_accepts_a_missing_one() {
        let (_dir, store) = store();
        // Not even the directory is there.
        store.delete(&id("mine")).unwrap();

        let preset = store.create(&windows(), "Mine").unwrap();
        let other = store.create(&windows(), "Other").unwrap();
        store.delete(preset.id()).unwrap();
        store.delete(preset.id()).unwrap();

        assert_eq!(loaded(&store, preset.id()), None);
        assert_eq!(loaded(&store, other.id()), Some(other));
    }

    #[test]
    fn a_held_lock_is_busy() {
        let (_dir, store) = store();
        let preset = store.create(&windows(), "Mine").unwrap();
        let path = store.path(preset.id());
        let before = fs::read(&path).unwrap();
        let _lock = FileLock::acquire(&path, Duration::ZERO).unwrap();

        for result in [
            store.rename(preset.id(), "Other").map(drop),
            store.delete(preset.id()),
        ] {
            assert!(
                matches!(result, Err(PresetError::Busy { .. })),
                "{result:?}"
            );
        }
        assert_eq!(fs::read(&path).unwrap(), before);
        // The lock file is not taken for a preset.
        assert_eq!(loaded(&store, preset.id()), Some(preset));
    }

    #[test]
    fn two_writers_lose_no_change() {
        let (_dir, store) = store();
        let preset = store.create(&windows(), "Mine").unwrap();
        thread::scope(|scope| {
            for (action, first) in [(Action::Copy, 1), (Action::Paste, 13)] {
                let (store, id) = (&store, preset.id());
                scope.spawn(move || {
                    for number in first..first + 12 {
                        let binding = alt(&format!("F{number}"), action);
                        // A slow disk can keep the other one waiting too long.
                        while let Err(error) = store.change(id, |keymap| keymap.bind(binding)) {
                            assert!(matches!(error, PresetError::Busy { .. }), "{error:?}");
                        }
                    }
                });
            }
        });
        let saved = loaded(&store, preset.id()).unwrap();
        assert_eq!(saved.bindings().len(), preset.bindings().len() + 24);
    }

    #[test]
    fn two_creators_get_their_own_files() {
        let (_dir, store) = store();
        thread::scope(|scope| {
            for mark in ["!", "?"] {
                let store = &store;
                scope.spawn(move || {
                    for count in 1..=10 {
                        // All of them lead to the same file name.
                        let label = format!("Mine{}", mark.repeat(count));
                        store.create(&windows(), &label).unwrap();
                    }
                });
            }
        });
        let mut catalog = KeymapCatalog::builtin().unwrap();
        assert!(catalog.load_custom(&store.dir).is_empty());
        assert_eq!(catalog.iter().count(), BuiltinPreset::ALL.len() + 20);
    }

    #[test]
    fn a_directory_that_cannot_be_made_is_a_write_error() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("file");
        fs::write(&path, "").unwrap();
        let store = PresetStore::new(path);
        let error = store.create(&windows(), "Mine").unwrap_err();
        assert!(matches!(error, PresetError::Write { .. }), "{error:?}");
    }
}
