//! The "Trusted servers" section of the "Settings" screen. It draws the lines of
//! Cairn's `known_hosts` and asks before one is removed; reading and removing
//! are left to the caller.

use std::path::PathBuf;

use cairn_core::known_hosts::{EntryKind, KnownEntry, KnownHostsError};
use cairn_core::theme::Theme;
use eframe::egui::{
    self, Align, Id, Layout, Rect, RichText, TextStyle, Ui, UiBuilder, WidgetText, vec2,
};

use crate::icon::Icon;
use crate::{errors, style, widgets};

/// Something the user asked for in this section.
#[derive(Debug)]
pub enum Request {
    /// Read the list again.
    Reload,
    /// Ask whether this entry should be removed.
    Remove(Box<KnownEntry>),
}

/// The list as it was last read.
#[derive(Debug)]
pub struct TrustedServers {
    /// Cairn's file.
    path: PathBuf,
    entries: Vec<KnownEntry>,
    /// Why the file could not be read.
    error: Option<String>,
    /// The entry the user is asked about.
    pub pending: Option<Box<KnownEntry>>,
    /// What is known about each row from when it was last laid out.
    rows: Vec<Row>,
    /// The width the heights in `rows` belong to.
    width: f32,
}

#[derive(Debug, Clone, Copy, Default)]
struct Row {
    height: Option<f32>,
    button: Option<Id>,
}

impl TrustedServers {
    /// An empty list of the entries in `path`. Nothing is read.
    pub fn new(path: PathBuf) -> Self {
        Self {
            path,
            entries: Vec::new(),
            error: None,
            pending: None,
            rows: Vec::new(),
            width: 0.0,
        }
    }

    /// Takes what was read from the file.
    pub fn set(&mut self, read: Result<Vec<KnownEntry>, KnownHostsError>) {
        (self.entries, self.error) = match read {
            Ok(entries) => (entries, None),
            Err(error) => (Vec::new(), Some(format!("{}.", errors::sentence(&error)))),
        };
        self.rows = vec![Row::default(); self.entries.len()];
    }

    /// Shows the section.
    pub fn show(&mut self, ui: &mut Ui, theme: &Theme) -> Option<Request> {
        let mut request = None;
        widgets::heading(ui, "Trusted servers");
        ui.add(
            egui::Label::new("Cairn connects to these servers without asking about their key.")
                .wrap(),
        );
        if widgets::button(ui, theme, Icon::Reload, "Reload").clicked() {
            request = Some(Request::Reload);
        }

        if let Some(error) = &self.error {
            let color = ui.visuals().error_fg_color;
            widgets::message_label(ui, theme, RichText::new(error).color(color));
        } else if self.entries.is_empty() {
            ui.label("No servers saved yet.");
        } else if let Some(entry) = self.list(ui, theme) {
            request = Some(Request::Remove(Box::new(entry)));
        }

        ui.separator();
        widgets::secondary(
            ui,
            theme,
            "Servers that OpenSSH trusts are used as well, but not listed here.",
        );
        widgets::secondary(
            ui,
            theme,
            &format!("Cairn's list is {}", self.path.display()),
        );
        request
    }

    /// The rows. Only those in view are laid out, once their height is known.
    /// The first, the last, and those next to the focused one always are, so
    /// that Tab and Shift+Tab find the next button.
    fn list(&mut self, ui: &mut Ui, theme: &Theme) -> Option<KnownEntry> {
        let width = ui.available_width();
        if (width - self.width).abs() > 0.5 {
            self.width = width;
            self.rows.iter_mut().for_each(|row| row.height = None);
        }
        let focused = ui
            .memory(|memory| memory.focused())
            .and_then(|id| self.rows.iter().position(|row| row.button == Some(id)));
        let last = self.entries.len().saturating_sub(1);

        let mut remove = None;
        for (index, (entry, row)) in self.entries.iter().zip(&mut self.rows).enumerate() {
            let needed = index == 0
                || index == last
                || focused.is_some_and(|focused| index.abs_diff(focused) <= 1);
            if let Some(height) = row.height
                && !needed
            {
                let rect = Rect::from_min_size(ui.cursor().min, vec2(width, height));
                if !ui.is_rect_visible(rect) {
                    ui.allocate_space(rect.size());
                    continue;
                }
            }
            // An id of its own, which does not depend on the rows before it.
            let builder = UiBuilder::new().scope_id(Id::unique(("trusted-server", index)));
            let shown = ui.scope_builder(builder, |ui| show_row(ui, theme, entry));
            row.height = Some(shown.response.rect.height());
            let button = shown.inner;
            row.button = Some(button.id);
            if button.gained_focus() {
                button.scroll_to_me(None);
            }
            if button.clicked() {
                remove = Some(entry.clone());
            }
        }
        remove
    }
}

/// One entry. Returns its "Remove" button.
fn show_row(ui: &mut Ui, theme: &Theme, entry: &KnownEntry) -> egui::Response {
    ui.separator();
    ui.with_layout(Layout::right_to_left(Align::Min), |ui| {
        let button = widgets::button(ui, theme, Icon::Delete, "Remove");
        let label = match entry.names() {
            Some(names) => format!("Remove {names}"),
            None => format!("Remove the entry in line {}", entry.line()),
        };
        ui.ctx()
            .accesskit_node_builder(button.id, |node| node.set_label(label));

        ui.with_layout(Layout::top_down(Align::Min), |ui| {
            match entry.names() {
                Some(names) => wrapped(ui, RichText::new(names).text_style(TextStyle::Monospace)),
                None => wrapped(ui, "Hidden name"),
            }
            let secondary = style::color(theme.color.text.secondary);
            wrapped(ui, RichText::new(entry.key().algorithm()).color(secondary));
            wrapped(
                ui,
                RichText::new(entry.key().fingerprint()).font(style::key_font(theme)),
            );
            let warning = match entry.kind() {
                EntryKind::Trusted => None,
                EntryKind::Revoked => Some("Revoked"),
                EntryKind::Authority => Some("Certificate authority, not used"),
            };
            if let Some(warning) = warning {
                let color = ui.visuals().warn_fg_color;
                wrapped(ui, RichText::new(warning).color(color));
            }
        });
        button
    })
    .inner
}

fn wrapped(ui: &mut Ui, text: impl Into<WidgetText>) {
    ui.add(egui::Label::new(text).wrap());
}

/// Asks whether `entry` should be removed. Returns the choice, if one was made;
/// `Agree(0)` removes.
pub fn confirm(
    ctx: &egui::Context,
    theme: &Theme,
    id: Id,
    entry: &KnownEntry,
    opened: bool,
) -> Option<widgets::Choice> {
    let title = match entry.names() {
        Some(names) => format!("Remove {names}?"),
        None => format!("Remove the entry in line {}?", entry.line()),
    };
    let (tone, text) = match entry.kind() {
        EntryKind::Trusted => (
            widgets::Tone::Plain,
            "Cairn asks about the key again the next time you connect.",
        ),
        EntryKind::Revoked => (widgets::Tone::Danger, "Cairn no longer refuses this key."),
        EntryKind::Authority => (
            widgets::Tone::Plain,
            "Cairn does not use this line, so nothing else changes.",
        ),
    };
    widgets::dialog(
        ctx,
        theme,
        widgets::Dialog {
            id,
            title: &title,
            tone,
            agree: &["Remove"],
            opened,
            ignore_clicks: false,
        },
        |ui| {
            wrapped(ui, text);
        },
        |_| true,
    )
}
