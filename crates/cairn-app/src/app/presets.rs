//! What the app does for the editor of custom presets.

use cairn_core::keymap::{KeyChord, PresetId};
use eframe::egui;

use super::CairnApp;
use crate::screens::preset_editor::{self, Request};
use crate::widgets;

impl CairnApp {
    /// A chord pressed in the key tester or in the recorder. Neither acts on it.
    pub(super) fn test_key(&mut self, ctx: &egui::Context, chord: KeyChord) {
        if ctx.memory(|memory| memory.has_focus(preset_editor::recorder_id())) {
            self.editor.record(chord);
            ctx.request_repaint();
        } else {
            self.tester.press(chord);
        }
    }

    /// Does what the editor asked for. Returns a notice.
    pub(super) fn apply_preset(&mut self, request: Request) -> Option<String> {
        match request {
            Request::Create(label) => match self.preferences.copy(&label) {
                Ok(notice) => {
                    self.editor.done();
                    notice
                }
                Err(error) => {
                    self.editor.naming_failed(error);
                    None
                }
            },
            Request::Rename(label) => match self.preferences.rename(&label) {
                Ok(notice) => {
                    self.editor.done();
                    notice
                }
                Err(error) => {
                    self.editor.naming_failed(error);
                    None
                }
            },
            Request::AskDelete => {
                self.editor.pending_delete = Some(self.preferences.keymap().id().clone());
                None
            }
            Request::Bind { binding, taken } => match self.preferences.bind(binding, &taken) {
                Ok(notice) => {
                    self.editor.done();
                    notice
                }
                Err(error) => {
                    self.editor.recorder_failed(error);
                    None
                }
            },
            Request::Unbind { chord, when } => {
                self.preferences.unbind(chord, when).unwrap_or_else(Some)
            }
        }
    }

    /// Asks whether the preset should be deleted. Returns whether the dialog is
    /// done.
    pub(super) fn delete_preset_dialog(
        &mut self,
        ctx: &egui::Context,
        id: egui::Id,
        preset: &PresetId,
        opened: bool,
    ) -> bool {
        let Some(keymap) = self.preferences.catalog().get(preset) else {
            self.editor.pending_delete = None;
            return true;
        };
        let choice = widgets::dialog(
            ctx,
            &self.theme,
            widgets::Dialog {
                id,
                title: &format!("Delete the preset {}?", keymap.label()),
                tone: widgets::Tone::Danger,
                agree: &["Delete"],
                opened,
                ignore_clicks: false,
            },
            |ui| {
                let text = "Its file is removed, and the preset of your system applies.";
                ui.add(egui::Label::new(text).wrap());
            },
            |_| true,
        );
        let Some(choice) = choice else {
            return false;
        };
        self.editor.pending_delete = None;
        if choice == widgets::Choice::Agree(0) {
            let notice = self.preferences.delete(preset).unwrap_or_else(Some);
            if let Some(notice) = notice {
                self.notify(notice);
            }
        }
        true
    }
}
