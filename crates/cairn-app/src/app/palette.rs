//! The command palette in the app: what can be found, and what choosing it does.

use cairn_core::hosts::HostId;
use cairn_core::keymap::Action;
use cairn_core::palette::Entry;
use eframe::egui;

use super::{CairnApp, Screen};
use crate::screens::hosts;
use crate::screens::palette::{self, Outcome, Palette};
use crate::tabs::TabId;

/// Something that can be chosen.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Target {
    Tab(TabId),
    Host(HostId),
    NewHost,
    ConnectUnsaved,
    Action(Action),
}

impl CairnApp {
    pub(super) fn open_palette(&mut self, ctx: &egui::Context) {
        self.palette = Some(Palette::new(ctx.memory(|memory| memory.focused())));
        ctx.request_repaint();
    }

    /// Shows the palette. Returns whether it is done.
    pub(super) fn show_palette(&mut self, ctx: &egui::Context, id: egui::Id) -> bool {
        let entries = self.palette_entries();
        let Some(palette) = &mut self.palette else {
            return true;
        };
        let Some(outcome) = palette::show(ctx, &self.theme, id, palette, &entries) else {
            return false;
        };
        // What is chosen may move it on from there.
        self.focus_later = palette.focus_before;
        self.focus_terminal = self.terminal_host().is_some();
        self.palette = None;
        match outcome {
            Outcome::Canceled => {}
            Outcome::Chosen(target) => self.choose(ctx, target),
        }
        true
    }

    fn choose(&mut self, ctx: &egui::Context, target: Target) {
        match target {
            Target::Tab(id) => self.show_screen(Screen::Tab(id)),
            Target::Host(id) => self.open_host(ctx, &id),
            Target::NewHost => {
                self.show_screen(Screen::Hosts);
                self.hosts_request(ctx, hosts::Request::New);
            }
            Target::ConnectUnsaved => {
                self.show_screen(Screen::Hosts);
                self.hosts_request(ctx, hosts::Request::ConnectUnsaved);
            }
            Target::Action(action) => self.dispatch(ctx, action),
        }
    }

    /// What can be found now: tabs first, then hosts, then actions.
    fn palette_entries(&self) -> Vec<Entry<Target>> {
        let entry = |label: &str, detail: &str, target| Entry {
            label: label.to_owned(),
            detail: detail.to_owned(),
            target,
        };
        let shown = self.shown_tab().map(|tab| tab.id());
        let tabs = self
            .tabs
            .iter()
            .filter(|tab| Some(tab.id()) != shown)
            .map(|tab| entry(&tab.name(), "Open tab", Target::Tab(tab.id())));
        let hosts = self.saved.hosts.list().iter().map(|host| {
            let details = host.details();
            let target = Target::Host(host.id().clone());
            entry(&details.label(), &hosts::address(details), target)
        });
        let can_save = self.saved.hosts.problem().is_none();
        let others = can_save
            .then(|| entry("New host", "", Target::NewHost))
            .into_iter()
            .chain([entry("Connect without saving", "", Target::ConnectUnsaved)]);
        let actions = Action::ALL
            .iter()
            .filter(|action| self.is_possible(**action))
            .map(|&action| {
                let mut chords = self.preferences.keymap().chords_for(action);
                let chord = chords.next().map(|binding| binding.chord.to_string());
                let detail = chord.unwrap_or_default();
                entry(action.label(), &detail, Target::Action(action))
            });
        tabs.chain(hosts).chain(others).chain(actions).collect()
    }

    /// Whether the action would do anything now.
    fn is_possible(&self, action: Action) -> bool {
        let terminal = self.terminal_host();
        match action {
            Action::Copy => terminal.is_some_and(|host| host.terminal().has_selection()),
            Action::Paste | Action::ZoomIn | Action::ZoomOut | Action::ZoomReset => {
                terminal.is_some()
            }
            Action::CloseTab => self.shown_tab().is_some(),
            Action::NextTab | Action::PreviousTab => !self.tabs.is_empty(),
            Action::NewTab | Action::LocalTerminal | Action::OpenSettings => true,
            Action::ShowFiles => self.can_toggle_files(),
            // Only at the prompt, which is behind the palette.
            Action::TakeSuggestion | Action::TakeSuggestedWord => false,
            // Open already.
            Action::CommandPalette => false,
        }
    }
}
