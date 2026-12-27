//! The presets the user can choose from: built-in and custom ones.

use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use thiserror::Error;

use super::{InvalidPresetId, Keymap, KeymapError, PresetId};

/// The operating system family the app runs on. The app supplies it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Platform {
    /// Microsoft Windows.
    Windows,
    /// Apple macOS.
    MacOs,
    /// Linux.
    Linux,
}

/// A preset that ships with Cairn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BuiltinPreset {
    /// The bindings common in Linux terminal emulators.
    LinuxTerminal,
    /// Windows conventions, with Ctrl+C copying only a selection.
    Windows,
    /// macOS conventions based on the Command key.
    MacOs,
    /// Leaves Ctrl+V and Ctrl+K to the remote shell.
    VimFriendly,
}

impl BuiltinPreset {
    /// Every built-in preset, in the order it should be listed.
    pub const ALL: &[BuiltinPreset] = &[
        BuiltinPreset::LinuxTerminal,
        BuiltinPreset::Windows,
        BuiltinPreset::MacOs,
        BuiltinPreset::VimFriendly,
    ];

    /// The identifier of the preset.
    pub fn id(self) -> PresetId {
        PresetId(self.name().to_owned())
    }

    /// The preset to select on the first start on `platform`.
    pub fn default_for(platform: Platform) -> BuiltinPreset {
        match platform {
            Platform::Windows => BuiltinPreset::Windows,
            Platform::MacOs => BuiltinPreset::MacOs,
            Platform::Linux => BuiltinPreset::LinuxTerminal,
        }
    }

    fn name(self) -> &'static str {
        match self {
            BuiltinPreset::LinuxTerminal => "linux-terminal",
            BuiltinPreset::Windows => "windows",
            BuiltinPreset::MacOs => "macos",
            BuiltinPreset::VimFriendly => "vim-friendly",
        }
    }

    fn source(self) -> &'static str {
        match self {
            BuiltinPreset::LinuxTerminal => {
                include_str!("../../../../assets/keymaps/linux-terminal.toml")
            }
            BuiltinPreset::Windows => include_str!("../../../../assets/keymaps/windows.toml"),
            BuiltinPreset::MacOs => include_str!("../../../../assets/keymaps/macos.toml"),
            BuiltinPreset::VimFriendly => {
                include_str!("../../../../assets/keymaps/vim-friendly.toml")
            }
        }
    }
}

/// Why a custom preset could not be loaded.
#[derive(Debug, Error)]
pub enum CatalogError {
    /// The file or directory could not be read.
    #[error(transparent)]
    Io(#[from] io::Error),
    /// The file name is not a valid preset id.
    #[error(transparent)]
    InvalidId(#[from] InvalidPresetId),
    /// The file is named after a built-in preset.
    #[error("{id} is the name of a built-in preset")]
    BuiltinName {
        /// The clashing id.
        id: PresetId,
    },
    /// The file content is not a valid keymap.
    #[error(transparent)]
    Keymap(#[from] KeymapError),
}

/// A custom preset that was skipped.
#[derive(Debug, Error)]
#[error("cannot load keymap preset {}", path.display())]
pub struct CatalogIssue {
    /// The file or directory concerned.
    pub path: PathBuf,
    /// What went wrong.
    pub source: CatalogError,
}

/// All available keymap presets.
#[derive(Debug, Clone)]
pub struct KeymapCatalog {
    builtin: Vec<Keymap>,
    custom: BTreeMap<PresetId, Keymap>,
}

impl KeymapCatalog {
    /// A catalog holding the built-in presets.
    ///
    /// # Errors
    ///
    /// Fails if an embedded preset file is invalid.
    pub fn builtin() -> Result<Self, KeymapError> {
        let builtin = BuiltinPreset::ALL
            .iter()
            .map(|preset| Keymap::from_toml(preset.id(), preset.source()))
            .collect::<Result<_, _>>()?;
        Ok(Self {
            builtin,
            custom: BTreeMap::new(),
        })
    }

    /// Replaces the custom presets with the `*.toml` files in `dir`. The file
    /// name without extension is the preset id. A missing directory holds no
    /// presets and is not a problem.
    ///
    /// Returns one issue for everything that was skipped.
    pub fn load_custom(&mut self, dir: &Path) -> Vec<CatalogIssue> {
        self.custom.clear();
        let mut issues = Vec::new();
        let issue = |path: &Path, source: CatalogError| CatalogIssue {
            path: path.to_owned(),
            source,
        };

        let entries = match fs::read_dir(dir) {
            Ok(entries) => entries,
            Err(error) => {
                if error.kind() != io::ErrorKind::NotFound {
                    issues.push(issue(dir, error.into()));
                }
                return issues;
            }
        };

        let mut paths = Vec::new();
        for entry in entries {
            match entry {
                Ok(entry) => paths.push(entry.path()),
                Err(error) => issues.push(issue(dir, error.into())),
            }
        }
        paths.retain(|path| path.extension() == Some(OsStr::new("toml")));
        paths.sort();

        for path in paths {
            match self.read_preset(&path) {
                Ok(keymap) => {
                    self.custom.insert(keymap.id().clone(), keymap);
                }
                Err(error) => issues.push(issue(&path, error)),
            }
        }
        issues
    }

    /// The preset with this id.
    pub fn get(&self, id: &PresetId) -> Option<&Keymap> {
        self.builtin
            .iter()
            .find(|keymap| keymap.id() == id)
            .or_else(|| self.custom.get(id))
    }

    /// A name for a copy of `keymap` that no preset has yet.
    pub fn name_for_copy(&self, keymap: &Keymap) -> String {
        let name = format!("{} copy", keymap.label());
        let numbered = (2..).map(|number| format!("{name} {number}"));
        let mut names = std::iter::once(name.clone()).chain(numbered);
        let is_free = |name: &String| !self.iter().any(|other| other.has_label(name));
        names.find(is_free).unwrap_or(name)
    }

    /// All presets: the built-in ones in [`BuiltinPreset::ALL`] order, then the
    /// custom ones sorted by id.
    pub fn iter(&self) -> impl Iterator<Item = &Keymap> {
        self.builtin.iter().chain(self.custom.values())
    }

    /// Whether `id` names a built-in preset.
    pub fn is_builtin(&self, id: &PresetId) -> bool {
        self.builtin.iter().any(|keymap| keymap.id() == id)
    }

    fn read_preset(&self, path: &Path) -> Result<Keymap, CatalogError> {
        let stem = path.file_stem().unwrap_or_default().to_string_lossy();
        let id: PresetId = stem.parse()?;
        if self.is_builtin(&id) {
            return Err(CatalogError::BuiltinName { id });
        }
        let text = fs::read_to_string(path)?;
        Ok(Keymap::from_toml(id, &text)?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keymap::{Action, Condition, KeyChord, KeyContext, Resolution};

    use Action::{
        CloseTab, CommandPalette, Copy, LocalTerminal, NewTab, NextTab, OpenSettings, Paste,
        PreviousTab, ShowFiles, TakeSuggestedWord, TakeSuggestion, ZoomIn, ZoomOut, ZoomReset,
    };
    use Condition::{Always, NoFullScreen, Selection, Suggestion};

    type Row = (Action, &'static str, Condition);

    const LINUX_TERMINAL: &[Row] = &[
        (Copy, "Ctrl+Shift+C", Always),
        (Paste, "Ctrl+Shift+V", Always),
        (ZoomIn, "Ctrl+=", Always),
        (ZoomIn, "Ctrl+Plus", Always),
        (ZoomIn, "Ctrl+Shift+Plus", Always),
        (ZoomOut, "Ctrl+-", Always),
        (ZoomReset, "Ctrl+0", Always),
        (NewTab, "Ctrl+Shift+T", Always),
        (CloseTab, "Ctrl+Shift+W", Always),
        (NextTab, "Ctrl+Tab", Always),
        (PreviousTab, "Ctrl+Shift+Tab", Always),
        (LocalTerminal, "Ctrl+Shift+N", Always),
        (ShowFiles, "Ctrl+Shift+F", Always),
        (TakeSuggestion, "ArrowRight", Suggestion),
        (TakeSuggestion, "End", Suggestion),
        (TakeSuggestedWord, "Alt+ArrowRight", Suggestion),
        (CommandPalette, "Ctrl+Shift+P", Always),
        (OpenSettings, "Ctrl+,", Always),
    ];

    const WINDOWS: &[Row] = &[
        (Copy, "Ctrl+C", Selection),
        (Copy, "Ctrl+Shift+C", Always),
        (Paste, "Ctrl+V", Always),
        (Paste, "Ctrl+Shift+V", Always),
        (ZoomIn, "Ctrl+=", Always),
        (ZoomIn, "Ctrl+Plus", Always),
        (ZoomIn, "Ctrl+Shift+Plus", Always),
        (ZoomOut, "Ctrl+-", Always),
        (ZoomReset, "Ctrl+0", Always),
        (NewTab, "Ctrl+Shift+T", Always),
        (CloseTab, "Ctrl+Shift+W", Always),
        (NextTab, "Ctrl+Tab", Always),
        (PreviousTab, "Ctrl+Shift+Tab", Always),
        (LocalTerminal, "Ctrl+Shift+N", Always),
        (ShowFiles, "Ctrl+Shift+F", Always),
        (TakeSuggestion, "ArrowRight", Suggestion),
        (TakeSuggestion, "End", Suggestion),
        (TakeSuggestedWord, "Alt+ArrowRight", Suggestion),
        (CommandPalette, "Ctrl+K", NoFullScreen),
        (CommandPalette, "Ctrl+Shift+P", Always),
        (OpenSettings, "Ctrl+,", Always),
    ];

    const MACOS: &[Row] = &[
        (Copy, "Cmd+C", Always),
        (Paste, "Cmd+V", Always),
        (ZoomIn, "Cmd+=", Always),
        (ZoomIn, "Cmd+Plus", Always),
        (ZoomIn, "Shift+Cmd+Plus", Always),
        (ZoomOut, "Cmd+-", Always),
        (ZoomReset, "Cmd+0", Always),
        (NewTab, "Cmd+T", Always),
        (CloseTab, "Cmd+W", Always),
        (NextTab, "Ctrl+Tab", Always),
        (PreviousTab, "Ctrl+Shift+Tab", Always),
        (LocalTerminal, "Shift+Cmd+N", Always),
        (ShowFiles, "Shift+Cmd+F", Always),
        (TakeSuggestion, "ArrowRight", Suggestion),
        (TakeSuggestion, "End", Suggestion),
        (TakeSuggestedWord, "Alt+ArrowRight", Suggestion),
        (CommandPalette, "Cmd+K", Always),
        (CommandPalette, "Shift+Cmd+P", Always),
        (OpenSettings, "Cmd+,", Always),
    ];

    const VIM_FRIENDLY: &[Row] = &[
        (Copy, "Ctrl+Shift+C", Always),
        (Paste, "Ctrl+Shift+V", Always),
        (ZoomIn, "Ctrl+=", Always),
        (ZoomIn, "Ctrl+Plus", Always),
        (ZoomIn, "Ctrl+Shift+Plus", Always),
        (ZoomOut, "Ctrl+-", Always),
        (ZoomReset, "Ctrl+0", Always),
        (NewTab, "Ctrl+Shift+T", Always),
        (CloseTab, "Ctrl+Shift+W", Always),
        (NextTab, "Ctrl+Tab", Always),
        (PreviousTab, "Ctrl+Shift+Tab", Always),
        (LocalTerminal, "Ctrl+Shift+N", Always),
        (ShowFiles, "Ctrl+Shift+F", Always),
        (TakeSuggestion, "ArrowRight", Suggestion),
        (TakeSuggestion, "End", Suggestion),
        (TakeSuggestedWord, "Alt+ArrowRight", Suggestion),
        (CommandPalette, "Ctrl+Shift+K", Always),
        (CommandPalette, "Ctrl+Shift+P", Always),
        (OpenSettings, "Ctrl+,", Always),
    ];

    const CUSTOM: &str = "schema = 1\nlabel = \"Mine\"\n\
        [[bindings]]\naction = \"copy\"\nkeys = [\"Alt+C\"]\n";

    fn catalog() -> KeymapCatalog {
        KeymapCatalog::builtin().unwrap()
    }

    fn resolve(preset: BuiltinPreset, chord: &str, has_selection: bool) -> Resolution {
        let context = KeyContext {
            has_selection,
            ..KeyContext::default()
        };
        resolve_in(preset, chord, context)
    }

    fn resolve_in(preset: BuiltinPreset, chord: &str, context: KeyContext) -> Resolution {
        let chord: KeyChord = chord.parse().unwrap();
        catalog().get(&preset.id()).unwrap().resolve(chord, context)
    }

    fn check_table(preset: BuiltinPreset, table: &[Row]) {
        for &(action, chord, when) in table {
            if when == Suggestion {
                let context = KeyContext {
                    has_suggestion: true,
                    ..KeyContext::default()
                };
                assert_eq!(
                    resolve_in(preset, chord, context),
                    Resolution::Action(action)
                );
                // Without a suggestion the key is for the shell.
                assert_eq!(resolve(preset, chord, false), Resolution::PassThrough);
                continue;
            }
            assert_eq!(
                resolve(preset, chord, true),
                Resolution::Action(action),
                "{preset:?} {chord} with selection"
            );
            let unselected = if when == Selection {
                Resolution::PassThrough
            } else {
                Resolution::Action(action)
            };
            assert_eq!(
                resolve(preset, chord, false),
                unselected,
                "{preset:?} {chord} without selection"
            );
        }

        let catalog = catalog();
        let keymap = catalog.get(&preset.id()).unwrap();
        assert_eq!(keymap.bindings().len(), table.len(), "{preset:?}");
        for &action in Action::ALL {
            assert!(
                keymap.chords_for(action).next().is_some(),
                "{preset:?} {action:?}"
            );
        }
    }

    #[test]
    fn linux_terminal_preset() {
        check_table(BuiltinPreset::LinuxTerminal, LINUX_TERMINAL);
    }

    #[test]
    fn windows_preset() {
        check_table(BuiltinPreset::Windows, WINDOWS);
    }

    #[test]
    fn macos_preset() {
        check_table(BuiltinPreset::MacOs, MACOS);
    }

    #[test]
    fn vim_friendly_preset() {
        check_table(BuiltinPreset::VimFriendly, VIM_FRIENDLY);
    }

    #[test]
    fn context_dependent_keys() {
        use BuiltinPreset::{LinuxTerminal, MacOs, VimFriendly, Windows};
        const PASS: Resolution = Resolution::PassThrough;
        let copy = Resolution::Action(Copy);
        let paste = Resolution::Action(Paste);
        let palette = Resolution::Action(CommandPalette);

        // (preset, chord, with selection, without selection)
        let cases = [
            (LinuxTerminal, "Ctrl+C", PASS, PASS),
            (Windows, "Ctrl+C", copy, PASS),
            (MacOs, "Ctrl+C", PASS, PASS),
            (VimFriendly, "Ctrl+C", PASS, PASS),
            (LinuxTerminal, "Ctrl+V", PASS, PASS),
            (Windows, "Ctrl+V", paste, paste),
            (MacOs, "Ctrl+V", PASS, PASS),
            (VimFriendly, "Ctrl+V", PASS, PASS),
            (LinuxTerminal, "Ctrl+K", PASS, PASS),
            (Windows, "Ctrl+K", palette, palette),
            (MacOs, "Ctrl+K", PASS, PASS),
            (VimFriendly, "Ctrl+K", PASS, PASS),
        ];
        for (preset, chord, selected, unselected) in cases {
            assert_eq!(resolve(preset, chord, true), selected, "{preset:?} {chord}");
            assert_eq!(
                resolve(preset, chord, false),
                unselected,
                "{preset:?} {chord}"
            );
        }
    }

    /// Programs such as nano use Ctrl+K themselves.
    #[test]
    fn a_program_on_the_whole_screen_gets_ctrl_k() {
        let context = KeyContext {
            is_full_screen: true,
            ..KeyContext::default()
        };
        let palette = Resolution::Action(CommandPalette);
        for preset in [
            BuiltinPreset::LinuxTerminal,
            BuiltinPreset::Windows,
            BuiltinPreset::VimFriendly,
        ] {
            assert_eq!(
                resolve_in(preset, "Ctrl+K", context),
                Resolution::PassThrough
            );
            assert_eq!(resolve_in(preset, "Ctrl+Shift+P", context), palette);
        }
        let mac = |chord| resolve_in(BuiltinPreset::MacOs, chord, context);
        assert_eq!((mac("Cmd+K"), mac("Shift+Cmd+P")), (palette, palette));
    }

    #[test]
    fn builtin_presets_are_listed_in_order_and_round_trip() {
        let catalog = catalog();
        let ids: Vec<String> = catalog.iter().map(|map| map.id().to_string()).collect();
        assert_eq!(ids, ["linux-terminal", "windows", "macos", "vim-friendly"]);
        for keymap in catalog.iter() {
            assert!(catalog.is_builtin(keymap.id()));
            assert_eq!(keymap.id().to_string().parse(), Ok(keymap.id().clone()));
            let text = keymap.to_toml().unwrap();
            assert_eq!(
                &Keymap::from_toml(keymap.id().clone(), &text).unwrap(),
                keymap
            );
        }
    }

    #[test]
    fn only_macos_uses_cmd() {
        let catalog = catalog();
        for &preset in BuiltinPreset::ALL {
            let uses_cmd = catalog.get(&preset.id()).unwrap().uses_cmd();
            assert_eq!(uses_cmd, preset == BuiltinPreset::MacOs, "{preset:?}");
        }
    }

    #[test]
    fn default_preset_follows_the_platform() {
        for (platform, preset) in [
            (Platform::Windows, BuiltinPreset::Windows),
            (Platform::MacOs, BuiltinPreset::MacOs),
            (Platform::Linux, BuiltinPreset::LinuxTerminal),
        ] {
            assert_eq!(BuiltinPreset::default_for(platform), preset);
        }
    }

    #[test]
    fn a_missing_directory_is_not_an_issue() {
        let dir = tempfile::tempdir().unwrap();
        assert!(catalog().load_custom(&dir.path().join("nope")).is_empty());
    }

    #[test]
    fn a_file_instead_of_a_directory_is_an_issue() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("file");
        fs::write(&path, "").unwrap();
        let issues = catalog().load_custom(&path);
        assert_eq!(issues.len(), 1);
        assert!(matches!(issues[0].source, CatalogError::Io(_)));
    }

    #[test]
    fn bad_files_do_not_stop_the_others() {
        let dir = tempfile::tempdir().unwrap();
        let write = |name: &str, text: &str| fs::write(dir.path().join(name), text).unwrap();
        write("zebra.toml", CUSTOM);
        write("alpha.toml", CUSTOM);
        write("broken.toml", "schema = [");
        write("windows.toml", CUSTOM);
        write("Bad Name.toml", CUSTOM);
        write("notes.txt", "ignored");
        fs::create_dir(dir.path().join("folder.toml")).unwrap();

        let mut catalog = catalog();
        let issues = catalog.load_custom(dir.path());

        let ids: Vec<String> = catalog.iter().map(|map| map.id().to_string()).collect();
        assert_eq!(ids[4..], ["alpha", "zebra"]);

        let find = |name: &str| {
            &issues
                .iter()
                .find(|issue| issue.path == dir.path().join(name))
                .unwrap()
                .source
        };
        assert_eq!(issues.len(), 4);
        assert!(matches!(
            find("broken.toml"),
            CatalogError::Keymap(KeymapError::Parse(_))
        ));
        assert!(matches!(
            find("windows.toml"),
            CatalogError::BuiltinName { .. }
        ));
        assert!(matches!(find("Bad Name.toml"), CatalogError::InvalidId(_)));
        assert!(matches!(find("folder.toml"), CatalogError::Io(_)));

        // The built-in preset is untouched.
        let windows = catalog.get(&BuiltinPreset::Windows.id()).unwrap();
        assert_eq!(windows.label(), "Windows");
    }

    #[test]
    fn reloading_replaces_the_custom_set() {
        let dir = tempfile::tempdir().unwrap();
        let old = dir.path().join("old.toml");
        fs::write(&old, CUSTOM).unwrap();
        let mut catalog = catalog();
        assert!(catalog.load_custom(dir.path()).is_empty());
        let old_id: PresetId = "old".parse().unwrap();
        assert!(catalog.get(&old_id).is_some());
        assert!(!catalog.is_builtin(&old_id));

        fs::remove_file(&old).unwrap();
        fs::write(dir.path().join("new.toml"), CUSTOM).unwrap();
        assert!(catalog.load_custom(dir.path()).is_empty());
        assert!(catalog.get(&old_id).is_none());
        assert!(catalog.get(&"new".parse().unwrap()).is_some());
        assert_eq!(catalog.iter().count(), 5);
    }
}
