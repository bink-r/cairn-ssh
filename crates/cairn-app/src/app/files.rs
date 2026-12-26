//! The files panel and the transfers in the app: what the panel asks for, the
//! file pickers, dropped files, and the questions about files.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, TryRecvError};

use cairn_core::sftp::{Answer, FilesState, Question, RemotePath, TransferId, TransferState};
use eframe::egui;

use super::{CairnApp, Screen, Subject};
use crate::picker::{self, Choose, TransferPicker};
use crate::screens::files::{self, Deletion, Request};
use crate::screens::transfers;
use crate::session::{FilesHost, Phase};
use crate::tabs::{Tab, TabId};
use crate::{style, terminal_view, widgets};

/// The most names that the question before deleting lists.
const MAX_NAMED: usize = 5;
/// The part of the tab that a new panel takes.
const DEFAULT_PART: f32 = 0.4;
/// The lines of the terminal that the panel always leaves.
const TERMINAL_LINES: f32 = 3.0;
/// The height that the list of transfers adds to the lowest panel, in controls.
const TRANSFERS_AT_LEAST: f32 = 3.0;

/// The file pickers for transfers.
pub(super) struct Transfers {
    pub(super) picker: TransferPicker,
    picking: Option<Picking>,
    /// What the panel asked for in this frame.
    asked: Option<(TabId, Choose, Purpose)>,
    /// Where the last download went, until the app is closed.
    last_folder: Option<PathBuf>,
}

#[cfg(test)]
impl Transfers {
    /// Whether a picker has been asked for and not answered.
    pub(super) fn is_picking(&self) -> bool {
        self.picking.is_some()
    }
}

/// What the chosen paths are for.
enum Purpose {
    Upload(RemotePath),
    Download(Vec<RemotePath>),
}

struct Picking {
    tab: TabId,
    /// See `FilesPanel::token`.
    token: Arc<()>,
    purpose: Purpose,
    receiver: Receiver<Vec<PathBuf>>,
}

impl Default for Transfers {
    fn default() -> Self {
        // A test that forgets to supply its own picker must not open a real one.
        let picker: TransferPicker = if cfg!(test) {
            Box::new(|_, _, _| Box::pin(std::future::ready(Vec::new())))
        } else {
            picker::system_for_transfers()
        };
        Self {
            picker,
            picking: None,
            asked: None,
            last_folder: None,
        }
    }
}

/// What to say about transfers that would stop.
pub(super) fn not_done(count: usize) -> String {
    let what = match count {
        1 => "1 transfer is not done. It stops".to_owned(),
        count => format!("{count} transfers are not done. They stop"),
    };
    format!("{what}, and what is not complete is removed.")
}

/// The question that a transfer of `tab` waits on.
pub(super) fn question_of(tab: &Tab) -> Option<Subject> {
    tab.files
        .transfers
        .iter()
        .find_map(|transfer| match &transfer.state {
            TransferState::Asking(question) => Some(Subject::Transfer(
                tab.id(),
                transfer.id,
                Arc::clone(question),
            )),
            _ => None,
        })
}

impl CairnApp {
    fn files_of(&self, id: TabId) -> Option<&dyn FilesHost> {
        self.tabs.get(id)?.session.files(&self.sessions)
    }

    /// How many transfers of all tabs are not over.
    pub(super) fn active_transfers(&self) -> usize {
        self.tabs
            .iter()
            .filter_map(|tab| tab.session.files(&self.sessions))
            .map(FilesHost::active_transfers)
            .sum()
    }

    /// Whether the files of the shown tab can be opened or closed now.
    pub(super) fn can_toggle_files(&self) -> bool {
        self.shown_tab().is_some_and(|tab| {
            let open = tab.files.open;
            match tab.session.phase {
                // The files of this computer have programs of their own.
                _ if tab.session.is_local => false,
                Phase::Connected => true,
                // To come back to what is still being copied.
                Phase::Finishing(_) => open || matches!(tab.files.view.state, FilesState::Open),
                _ => open && tab.session.has_text(),
            }
        })
    }

    /// Opens or closes the files of the shown tab, and moves the keyboard focus
    /// along.
    pub(super) fn toggle_files(&mut self, ctx: &egui::Context) {
        if !self.can_toggle_files() {
            return;
        }
        let Screen::Tab(id) = self.screen else {
            return;
        };
        let Some(tab) = self.tabs.get_mut(id) else {
            return;
        };
        tab.files.open = !tab.files.open;
        let open = tab.files.open;
        tab.files.take_focus = open;
        // At once, so that what is typed right after goes where the user looks.
        let focus = if open {
            files::list_id(id)
        } else {
            terminal_view::id()
        };
        ctx.memory_mut(|memory| memory.request_focus(focus));
        self.focus_later = None;
        self.focus_terminal = !open;
        if open
            && matches!(tab.files.view.state, FilesState::Closed)
            && let Some(files) = tab.session.files(&self.sessions)
        {
            files.open();
        }
        ctx.request_repaint();
    }

    /// Whether the keyboard focus is in the files panel.
    pub(super) fn is_in_files(&self, ctx: &egui::Context) -> bool {
        let Some(tab) = self.shown_tab().filter(|tab| tab.files.open) else {
            return false;
        };
        let Some(focused) = ctx.memory(|memory| memory.focused()) else {
            return false;
        };
        if focused == files::list_id(tab.id()) {
            return true;
        }
        let rect = self.files_rect;
        focused != terminal_view::id()
            && ctx.read_response(focused).is_some_and(|response| {
                rect.is_some_and(|rect| rect.contains(response.rect.center()))
            })
    }

    /// Whether files that are dropped on the window now would be uploaded, and
    /// where to.
    fn drop_target(&self) -> Option<(TabId, RemotePath)> {
        if self.wanted_dialog().is_some() {
            return None;
        }
        let tab = self.shown_tab().filter(|tab| tab.files.open)?;
        let view = &tab.files.view;
        let folder = view.folder.as_ref()?;
        matches!(view.state, FilesState::Open).then(|| (tab.id(), folder.path.clone()))
    }

    /// Uploads what was dropped on the window. The files are not read here.
    pub(super) fn drop_files(&mut self, ctx: &egui::Context) {
        let paths: Vec<PathBuf> = ctx.input(|input| {
            let dropped = input.raw.dropped_files.iter();
            dropped.map(|file| file.path().to_owned()).collect()
        });
        if paths.is_empty() {
            return;
        }
        let Some((tab, folder)) = self.drop_target() else {
            return;
        };
        if let Some(files) = self.files_of(tab) {
            files.upload(paths, &folder);
            ctx.request_repaint();
        }
    }

    /// The panel below the terminal of the tab `id`, if it is open.
    pub(super) fn files_panel(&mut self, ui: &mut egui::Ui, id: TabId) {
        // The panel fades in. It has its full size at once, so that the terminal
        // and the server hear about one new size and not about many.
        let is_open = self.tabs.get(id).is_some_and(|tab| tab.files.open);
        let fade = egui::Id::unique(("files-fade", id));
        let shown = ui.ctx().animate_bool(fade, is_open);
        let hovering = ui.input(|input| !input.raw.hovered_files.is_empty());
        let dropping = hovering && self.drop_target().is_some();
        let picking = self.transfers.picking.is_some();
        let cell = terminal_view::cell_size(ui.ctx(), &self.theme, self.zoom);
        let theme = &self.theme;
        let Some(tab) = self.tabs.get_mut(id).filter(|tab| tab.files.open) else {
            return;
        };
        let available = ui.available_height();
        let terminal =
            cell.y * TERMINAL_LINES + theme.spacing.s * 2.0 + style::around_card_size(theme).y;
        let max = (available - terminal).max(0.0);
        let mut rows = files::row_height(theme) * files::MIN_ROWS + theme.spacing.m * 2.0;
        if !tab.files.transfers.is_empty() {
            rows += theme.size.control_height * TRANSFERS_AT_LEAST;
        }
        let min = (tab.files.toolbar_height + rows).min(max);
        let context = files::Context {
            tab: id,
            over: !matches!(tab.session.phase, Phase::Connected | Phase::Finishing(_)),
            returns: !matches!(tab.session.phase, Phase::Over(_)),
            picking,
            dropping,
        };
        let panel = egui::Panel::bottom("files-panel")
            .resizable(true)
            // In this order: a default size would widen the range.
            .default_size(available * DEFAULT_PART)
            .size_range(min..=max)
            .show_separator_line(false)
            .frame(style::files_frame(theme))
            .show(ui, |ui| {
                ui.multiply_opacity(shown);
                files::show(ui, theme, &mut tab.files, &context)
            });
        self.files_rect = Some(panel.response.rect);
        for request in panel.inner {
            self.files_request(ui.ctx(), id, request);
        }
    }

    fn files_request(&mut self, ctx: &egui::Context, id: TabId, request: Request) {
        ctx.request_repaint();
        match request {
            Request::Delete(deletion) => {
                if let Some(tab) = self.tabs.get_mut(id) {
                    tab.files.deletion = Some(Arc::new(deletion));
                }
                return;
            }
            Request::Download(paths) => {
                let purpose = Purpose::Download(paths);
                self.transfers.asked = Some((id, Choose::Destination, purpose));
                return;
            }
            Request::Upload(folder) => {
                self.transfers.asked = Some((id, Choose::Files, Purpose::Upload(folder)));
                return;
            }
            Request::UploadFolder(folder) => {
                self.transfers.asked = Some((id, Choose::Folder, Purpose::Upload(folder)));
                return;
            }
            _ => {}
        }
        let Some(files) = self.files_of(id) else {
            return;
        };
        match request {
            Request::Go(path) => files.go(path),
            Request::GoTyped(text) => files.go_to_typed(&text),
            Request::Up => files.go_up(),
            Request::Reload => files.reload(),
            Request::TryAgain => files.open(),
            Request::DismissProblem => files.dismiss_problem(),
            Request::MakeFolder(parent, name) => files.make_folder(&parent, &name),
            Request::Rename(path, name) => files.rename(&path, &name),
            Request::Transfer(transfers::Request::Cancel(transfer)) => files.cancel(transfer),
            Request::Transfer(transfers::Request::Clear) => files.clear_finished(),
            // Handled above.
            Request::Delete(_)
            | Request::Download(_)
            | Request::Upload(_)
            | Request::UploadFolder(_) => {}
        }
    }

    /// Opens the file picker that was asked for, and takes over its choice.
    pub(super) fn update_transfer_picker(&mut self, ctx: &egui::Context, frame: &eframe::Frame) {
        let transfers = &mut self.transfers;
        if let Some((id, choose, purpose)) = transfers.asked.take()
            && transfers.picking.is_none()
            && let Some(tab) = self.tabs.get(id)
        {
            let start = match choose {
                Choose::Destination => transfers.last_folder.as_deref(),
                Choose::Files | Choose::Folder => None,
            };
            let picked = (transfers.picker)(choose, start, frame);
            transfers.picking = Some(Picking {
                tab: id,
                token: Arc::clone(&tab.files.token),
                purpose,
                receiver: picker::wait(picked, ctx),
            });
        }
        let Some(picking) = &transfers.picking else {
            return;
        };
        let chosen = match picking.receiver.try_recv() {
            Ok(chosen) => chosen,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => Vec::new(),
        };
        let Some(picking) = transfers.picking.take() else {
            return;
        };
        ctx.request_repaint();
        if chosen.is_empty() {
            return;
        }
        if matches!(picking.purpose, Purpose::Download(_)) {
            transfers.last_folder = chosen.first().cloned();
        }
        // A choice for a tab or for files that are gone is dropped.
        let Some(tab) = self.tabs.get(picking.tab).filter(|tab| {
            Arc::ptr_eq(&tab.files.token, &picking.token)
                && matches!(tab.files.view.state, FilesState::Open)
        }) else {
            return;
        };
        let Some(files) = tab.session.files(&self.sessions) else {
            return;
        };
        match picking.purpose {
            Purpose::Upload(folder) => files.upload(chosen, &folder),
            Purpose::Download(sources) => {
                if let Some(folder) = chosen.first() {
                    files.download(sources, folder);
                }
            }
        }
    }

    /// Closes a tab because the user asked for it. Asks first if files are being
    /// copied there.
    pub(super) fn request_close_tab(&mut self, id: TabId) {
        let busy = self
            .files_of(id)
            .is_some_and(|files| files.active_transfers() > 0);
        if busy {
            self.closing_tab = Some(id);
        } else {
            self.close_tab(id);
        }
    }

    /// The question before closing a tab that copies files. Returns whether it is
    /// answered.
    pub(super) fn close_tab_dialog(
        &mut self,
        ctx: &egui::Context,
        dialog: egui::Id,
        id: TabId,
        opened: bool,
    ) -> bool {
        let Some(tab) = self.tabs.get(id) else {
            self.closing_tab = None;
            return true;
        };
        let count = self.files_of(id).map_or(0, FilesHost::active_transfers);
        let text = match count {
            0 => "No transfer is running any more.".to_owned(),
            count => not_done(count),
        };
        let title = format!("Close {}?", tab.name());
        let choice = widgets::dialog(
            ctx,
            &self.theme,
            widgets::Dialog {
                id: dialog,
                title: &title,
                tone: widgets::Tone::Plain,
                agree: &["Close tab"],
                opened,
                ignore_clicks: false,
            },
            |ui| {
                ui.add(egui::Label::new(text).wrap());
            },
            |_| true,
        );
        let Some(choice) = choice else {
            return false;
        };
        self.closing_tab = None;
        if choice == widgets::Choice::Agree(0) {
            self.close_tab(id);
        } else {
            self.focus_terminal = true;
        }
        true
    }

    /// The question before deleting files. Returns whether it is answered.
    pub(super) fn delete_files_dialog(
        &mut self,
        ctx: &egui::Context,
        dialog: egui::Id,
        id: TabId,
        deletion: &Deletion,
        opened: bool,
    ) -> bool {
        let title = match deletion.names.as_slice() {
            [name] => format!("Delete {name}?"),
            names => format!("Delete {} items?", names.len()),
        };
        let choice = widgets::dialog(
            ctx,
            &self.theme,
            widgets::Dialog {
                id: dialog,
                title: &title,
                tone: widgets::Tone::Danger,
                agree: &["Delete"],
                opened,
                ignore_clicks: false,
            },
            |ui| {
                for name in deletion.names.iter().take(MAX_NAMED) {
                    ui.add(egui::Label::new(name).wrap());
                }
                let more = deletion.names.len().saturating_sub(MAX_NAMED);
                if more > 0 {
                    ui.label(format!("and {more} more"));
                }
                let warning = "Only empty folders can be deleted. There is no way back.";
                ui.add(egui::Label::new(warning).wrap());
            },
            |_| true,
        );
        let Some(choice) = choice else {
            return false;
        };
        if let Some(tab) = self.tabs.get_mut(id) {
            tab.files.deletion = None;
            tab.files.take_focus = true;
        }
        if choice == widgets::Choice::Agree(0)
            && let Some(files) = self.files_of(id)
        {
            files.delete(deletion.paths.clone());
        }
        true
    }

    /// Passes on the answer to the question of a transfer of the tab `id`.
    pub(super) fn answer_transfer(
        &mut self,
        id: TabId,
        transfer: TransferId,
        question: &Arc<Question>,
        answer: Answer,
        focus_before: Option<egui::Id>,
    ) {
        if let Some(files) = self.files_of(id) {
            files.answer(transfer, question, answer);
        }
        self.focus_later = focus_before;
    }
}
