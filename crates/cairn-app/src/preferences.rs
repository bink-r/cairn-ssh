//! The user's keymap choice: loading, choosing, reloading, and saving it.
//!
//! Nothing here depends on the UI. The settings file and the preset files are
//! written only by the methods that stand for an explicit choice of the user.

use std::path::{Path, PathBuf};

use anyhow::Context as _;
use cairn_core::keymap::{
    Binding, BuiltinPreset, CatalogIssue, Condition, KeyChord, Keymap, KeymapCatalog, Platform,
    PresetError, PresetId, PresetStore,
};
use cairn_core::settings::{Settings, SettingsStore, ThemeChoice};
use cairn_core::suggest::CommandOptions;

use crate::errors::{describe, sentence};

const SETTINGS_FILE: &str = "settings.toml";
const PRESET_DIR: &str = "keymaps";

/// The settings, the available presets, and the active one.
pub struct Preferences {
    platform: Platform,
    store: SettingsStore,
    settings: Settings,
    preset_dir: PathBuf,
    catalog: KeymapCatalog,
    /// The preset of the platform, used when the chosen one is not available.
    fallback: Keymap,
    keymap: Keymap,
    /// The custom presets that were skipped by the last load.
    issues: Vec<String>,
}

impl Preferences {
    /// Loads the preferences in `config_dir` and returns them with a message
    /// for everything that went wrong with the user's files. Nothing is
    /// written.
    ///
    /// # Errors
    ///
    /// Fails only if the presets built into the binary are invalid.
    pub fn load(config_dir: &Path, platform: Platform) -> anyhow::Result<(Self, Vec<String>)> {
        let mut notices = Vec::new();

        let store = SettingsStore::new(config_dir.join(SETTINGS_FILE));
        let settings = store.load().unwrap_or_else(|error| {
            notices.push(format!("{}. Using the defaults.", sentence(&error)));
            Settings::default()
        });

        let catalog = KeymapCatalog::builtin().context("invalid built-in keymap preset")?;
        let fallback = catalog
            .get(&BuiltinPreset::default_for(platform).id())
            .context("the default keymap preset is missing")?
            .clone();

        let mut preferences = Self {
            platform,
            store,
            settings,
            preset_dir: config_dir.join(PRESET_DIR),
            catalog,
            keymap: fallback.clone(),
            fallback,
            issues: Vec::new(),
        };
        let skipped = preferences.load_custom();
        notices.extend(skipped.iter().map(|issue| sentence(issue)));
        notices.extend(preferences.activate());
        Ok((preferences, notices))
    }

    /// Reads the custom presets again. Returns a message if the chosen preset
    /// is no longer available. The choice itself is kept, so that it applies
    /// again once the preset is back.
    pub fn reload(&mut self) -> Option<String> {
        self.load_custom();
        self.activate()
    }

    /// Activates a preset and saves the choice. Returns a message if something
    /// happened that the user should know about.
    pub fn choose(&mut self, id: PresetId) -> Option<String> {
        let Some(keymap) = self.catalog.get(&id) else {
            return Some(format!("The keymap preset \"{id}\" is not available."));
        };
        self.keymap = keymap.clone();
        self.settings.keymap_preset = Some(id);
        self.save_settings("The preset stays active until Cairn closes.")
    }

    /// The theme that the user wants.
    pub fn theme(&self) -> ThemeChoice {
        self.settings.theme
    }

    /// Whether anything moves that need not move.
    pub fn animations(&self) -> bool {
        self.settings.animations
    }

    /// Saves which theme to use. Returns a message if something happened that the
    /// user should know about.
    pub fn choose_theme(&mut self, theme: ThemeChoice) -> Option<String> {
        self.settings.theme = theme;
        self.save_settings("The theme stays until Cairn closes.")
    }

    /// Saves whether anything moves. Returns a message like
    /// [`Preferences::choose_theme`].
    pub fn set_animations(&mut self, animations: bool) -> Option<String> {
        self.settings.animations = animations;
        self.save_settings("The choice stays until Cairn closes.")
    }

    /// What is suggested and remembered at the prompt.
    pub fn commands(&self) -> CommandOptions {
        self.settings.commands
    }

    /// Saves what is suggested and remembered. Returns a message like
    /// [`Preferences::choose_theme`].
    pub fn set_commands(&mut self, commands: CommandOptions) -> Option<String> {
        self.settings.commands = commands;
        self.save_settings("The choice stays until Cairn closes.")
    }

    /// Saves a copy of the active preset as `label` and chooses it. Returns a
    /// message if something happened that the user should know about.
    ///
    /// # Errors
    ///
    /// Fails if the copy could not be saved.
    pub fn copy(&mut self, label: &str) -> Result<Option<String>, String> {
        let made = self
            .presets()
            .create(&self.keymap, label)
            .map_err(message)?;
        self.load_custom();
        Ok(self.choose(made.id().clone()))
    }

    /// Renames the active preset. Returns a message like [`Preferences::reload`].
    ///
    /// # Errors
    ///
    /// Fails, leaving the file as it was, if it could not be renamed.
    pub fn rename(&mut self, label: &str) -> Result<Option<String>, String> {
        self.presets()
            .rename(self.keymap.id(), label)
            .map_err(message)?;
        Ok(self.reload())
    }

    /// Deletes a preset. If it was the chosen one, the choice is cleared, so
    /// that the preset of the platform applies. Returns a message if something
    /// happened that the user should know about.
    ///
    /// # Errors
    ///
    /// Fails, changing nothing, if the file could not be removed.
    pub fn delete(&mut self, id: &PresetId) -> Result<Option<String>, String> {
        self.presets().delete(id).map_err(message)?;
        let mut notice = None;
        if self.settings.keymap_preset.as_ref() == Some(id) {
            self.settings.keymap_preset = None;
            notice = self.save_settings("The settings file still names the deleted preset.");
        }
        Ok(self.reload().or(notice))
    }

    /// Adds a binding to the active preset. The chord is taken away from the
    /// bindings `taken`, which the user has agreed to. Returns a message like
    /// [`Preferences::reload`].
    ///
    /// # Errors
    ///
    /// Fails, leaving the file as it was, if the binding is not possible, if yet
    /// another action has the chord by now, or if the file cannot be changed.
    pub fn bind(&mut self, binding: Binding, taken: &[Binding]) -> Result<Option<String>, String> {
        self.presets()
            .change(self.keymap.id(), |keymap| {
                let mut moved = keymap.clone();
                let removed = moved.rebind(binding)?;
                if removed.iter().any(|other| !taken.contains(other)) {
                    // Names the action that is in the way.
                    return keymap.bind(binding);
                }
                *keymap = moved;
                Ok(())
            })
            .map_err(message)?;
        Ok(self.reload())
    }

    /// Removes a binding from the active preset. Returns a message like
    /// [`Preferences::reload`].
    ///
    /// # Errors
    ///
    /// Fails, leaving the file as it was, if it cannot be changed.
    pub fn unbind(&mut self, chord: KeyChord, when: Condition) -> Result<Option<String>, String> {
        self.presets()
            .change(self.keymap.id(), |keymap| {
                keymap.unbind(chord, when);
                Ok(())
            })
            .map_err(message)?;
        Ok(self.reload())
    }

    /// The operating system the app runs on.
    pub fn platform(&self) -> Platform {
        self.platform
    }

    /// The active keymap.
    pub fn keymap(&self) -> &Keymap {
        &self.keymap
    }

    /// All available presets.
    pub fn catalog(&self) -> &KeymapCatalog {
        &self.catalog
    }

    /// The directory that holds the custom presets.
    pub fn preset_dir(&self) -> &Path {
        &self.preset_dir
    }

    /// One line for every custom preset that could not be loaded.
    pub fn issues(&self) -> &[String] {
        &self.issues
    }

    fn presets(&self) -> PresetStore {
        PresetStore::new(self.preset_dir.clone())
    }

    /// Writes the settings file. `consequence` says what a failure means.
    fn save_settings(&mut self, consequence: &str) -> Option<String> {
        match self.store.save(&self.settings) {
            Ok(outcome) => outcome.backup.map(|backup| {
                format!(
                    "The old settings file could not be read. It was kept as {}.",
                    backup.display()
                )
            }),
            Err(error) => Some(format!("{}. {consequence}", sentence(&error))),
        }
    }

    fn load_custom(&mut self) -> Vec<CatalogIssue> {
        let skipped = self.catalog.load_custom(&self.preset_dir);
        self.issues = skipped
            .iter()
            .map(|issue| {
                let name = issue.path.file_name().unwrap_or(issue.path.as_os_str());
                format!("{}: {}", name.to_string_lossy(), describe(&issue.source))
            })
            .collect();
        skipped
    }

    /// Makes the chosen preset the active one, or the fallback if it is not
    /// available. Startup and reload both go through here.
    fn activate(&mut self) -> Option<String> {
        let Some(id) = &self.settings.keymap_preset else {
            self.keymap = self.fallback.clone();
            return None;
        };
        if let Some(keymap) = self.catalog.get(id) {
            self.keymap = keymap.clone();
            return None;
        }
        self.keymap = self.fallback.clone();
        Some(format!(
            "The keymap preset \"{id}\" chosen in {} is not available. Using {}.",
            self.store.path().display(),
            self.fallback.label()
        ))
    }
}

fn message(error: PresetError) -> String {
    format!("{}.", sentence(&error))
}
