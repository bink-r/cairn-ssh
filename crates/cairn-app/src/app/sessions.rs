//! Sessions and their tabs in the app: opening, showing, and closing them.
//!
//! The tab on screen only ever changes because the user asks for it. If it
//! changed by itself, what the user types could go to another server.

use std::time::{Duration, Instant};

use cairn_core::hosts::{HostId, HostProfile};
use cairn_core::local::LocalShell;
use cairn_core::session::TerminalOptions;
use cairn_core::sftp::{Transfer, TransferState};
use cairn_core::ssh::ConnectRequest;
use cairn_core::terminal::Palette;
use eframe::egui::{self, ViewportCommand};

use super::{CairnApp, Closing, SCROLLBACK, Screen, files, saved};
use crate::icon::Icon;
use crate::screens::connect::{self, ConnectForm, Remedy};
use crate::screens::hosts;
use crate::screens::tab_bar::{self, Item, Mark};
use crate::session::{Active, Handle, Phase};
use crate::tabs::{Tab, TabId};
use crate::terminal_view::{self, TerminalHost, ViewState};
use crate::{style, widgets};

/// What the user can ask for below a terminal without a shell.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Wish {
    Again,
    OpenAgain,
    Now,
    Stop,
    Close,
}

impl Wish {
    fn icon(self) -> Icon {
        match self {
            Wish::Again | Wish::OpenAgain => Icon::Reload,
            Wish::Now => Icon::Connect,
            Wish::Stop => Icon::Stop,
            Wish::Close => Icon::Close,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Wish::Again => "Connect again",
            Wish::OpenAgain => "Open again",
            Wish::Now => "Connect now",
            Wish::Stop => "Stop",
            Wish::Close => "Close",
        }
    }
}

/// What the bar should say about a tab.
fn mark(phase: &Phase, unseen_output: bool, transfers: &[Transfer]) -> Option<Mark> {
    let asks = transfers
        .iter()
        .any(|transfer| matches!(transfer.state, TransferState::Asking(_)));
    let copies = transfers.iter().any(|transfer| !transfer.state.is_over());
    match phase {
        Phase::Confirm(_) | Phase::AskSecret(_) => Some(Mark::Question),
        _ if asks => Some(Mark::Question),
        Phase::Connecting | Phase::LoggingIn | Phase::Waiting { .. } => Some(Mark::Connecting),
        _ if copies => Some(Mark::Transfer),
        Phase::Connected => unseen_output.then_some(Mark::Output),
        Phase::Finishing(_) | Phase::Over(_) | Phase::Failed(_) | Phase::ByUser => {
            Some(Mark::Ended)
        }
    }
}

impl CairnApp {
    /// The tab on screen.
    pub(super) fn shown_tab(&self) -> Option<&Tab> {
        match self.screen {
            Screen::Tab(id) => self.tabs.get(id),
            _ => None,
        }
    }

    /// Reads the state of every session and acts on what changed.
    pub(super) fn update_sessions(&mut self) {
        for problem in self.sessions.take_forget_problems() {
            self.notify(format!(
                "A password or passphrase that should be gone may still be in the keychain: \
                 {problem}. Look there for entries of Cairn."
            ));
        }
        let mut problems = Vec::new();
        let mut ended = Vec::new();
        for tab in self.tabs.iter_mut() {
            let was_connected = tab.session.phase == Phase::Connected;
            let shells = tab.session.shells;
            tab.session.update(&self.sessions);
            let is_connected = tab.session.phase == Phase::Connected;
            let is_new = tab.session.shells != shells;
            if shells > 0 && (is_new || was_connected && !is_connected) {
                // Meant for the shell that is gone.
                tab.pending_paste = None;
                tab.files.start_over();
            }
            if let Some(files) = tab.session.files(&self.sessions) {
                tab.files.view = files.view();
                tab.files.transfers = files.transfers();
            }
            if let Some(problem) = tab.session.take_save_problem(&self.sessions) {
                let key_file = tab
                    .session
                    .saved
                    .as_ref()
                    .and_then(|host| host.details().key_file());
                let what = match key_file {
                    None => "password",
                    Some(_) => "passphrase",
                };
                let name = tab.session.label();
                problems.push(format!("The {what} for {name} was not saved: {problem}."));
            }
            match &tab.session.phase {
                Phase::Connected
                    if (is_new || !was_connected) && self.screen == Screen::Tab(tab.id()) =>
                {
                    self.focus_terminal = true;
                }
                Phase::ByUser => ended.push(tab.id()),
                _ => {}
            }
        }
        for id in ended {
            // Not to the next tab: the user did not ask for that one just now.
            self.drop_tab(id, Screen::Hosts);
        }
        for problem in problems {
            self.notify(problem);
        }
    }

    /// Closes a tab, which ends its session. If it was on screen, the next one is
    /// shown.
    pub(super) fn close_tab(&mut self, id: TabId) {
        let next = self.tabs.neighbor(id).map_or(Screen::Hosts, Screen::Tab);
        self.drop_tab(id, next);
    }

    fn drop_tab(&mut self, id: TabId, next: Screen) {
        if let Some(tab) = self.tabs.remove(id) {
            tab.session.end(&mut self.sessions);
            if self.screen == Screen::Tab(id) {
                self.show_screen(next);
            }
        }
    }

    fn running_shells(&self) -> usize {
        self.tabs
            .iter()
            .filter(|tab| tab.session.phase == Phase::Connected)
            .count()
    }

    /// Something wants to close the window, which would end every session. Asks
    /// first if shells are running.
    pub(super) fn close_requested(&mut self, ctx: &egui::Context) {
        // While the window is minimized nobody else does this.
        self.update_sessions();
        let is_idle = self.running_shells() == 0 && self.active_transfers() == 0;
        if self.closing == Closing::Agreed || is_idle {
            return;
        }
        ctx.send_viewport_cmd(ViewportCommand::CancelClose);
        self.closing = Closing::Asking;
        // The question has to be seen.
        ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
        ctx.send_viewport_cmd(ViewportCommand::Focus);
        ctx.request_repaint();
    }

    /// The question before closing the window. Returns whether it is answered.
    pub(super) fn ask_to_close(&mut self, ctx: &egui::Context, id: egui::Id, opened: bool) -> bool {
        let shells = match self.running_shells() {
            0 => None,
            1 => Some("1 shell is still running. It ends if you close the window.".to_owned()),
            count => Some(format!(
                "{count} shells are still running. They end if you close the window."
            )),
        };
        let transfers = self.active_transfers();
        let transfers = (transfers > 0).then(|| files::not_done(transfers));
        let text = match (shells, transfers) {
            (None, None) => "No shell is running any more.".to_owned(),
            (shells, transfers) => shells
                .into_iter()
                .chain(transfers)
                .collect::<Vec<_>>()
                .join(" "),
        };
        let choice = widgets::dialog(
            ctx,
            &self.theme,
            widgets::Dialog {
                id,
                title: "Close Cairn?",
                tone: widgets::Tone::Plain,
                agree: &["Close Cairn"],
                opened,
                ignore_clicks: false,
            },
            |ui| {
                ui.add(egui::Label::new(text).wrap());
            },
            |_| true,
        );
        match choice {
            None => return false,
            Some(widgets::Choice::Agree(_)) => {
                self.closing = Closing::Agreed;
                ctx.send_viewport_cmd(ViewportCommand::Close);
            }
            Some(widgets::Choice::Cancel) => {
                self.closing = Closing::No;
                self.focus_terminal = true;
            }
        }
        true
    }

    /// Shows the tab after or before the one on screen.
    pub(super) fn step_tab(&mut self, forward: bool) {
        let from = self.shown_tab().map(Tab::id);
        if let Some(id) = self.tabs.step(from, forward) {
            self.show_screen(Screen::Tab(id));
        }
    }

    /// Starts a session and shows its tab. `host_profile` is the saved host that
    /// `request` is for, or `form` what was typed instead. With `place`, the
    /// session takes over that tab.
    pub(super) fn open_session(
        &mut self,
        ctx: &egui::Context,
        request: ConnectRequest,
        host_profile: Option<HostProfile>,
        form: Option<ConnectForm>,
        place: Option<TabId>,
    ) {
        let (host, port, user) = (
            request.host().to_owned(),
            request.port(),
            request.user().to_owned(),
        );
        let options = self.terminal_options(ctx);
        let handle = Handle::Live(self.sessions.open(request, options));
        let mut session = Active::new(handle, &host, port, &user);
        session.saved = host_profile;
        let id = match place.filter(|id| self.tabs.get(*id).is_some()) {
            Some(id) => {
                if let Some(old) = self.tabs.replace(id, session) {
                    old.end(&mut self.sessions);
                }
                id
            }
            None => self.tabs.open(session, form),
        };
        self.show_screen(Screen::Tab(id));
        ctx.request_repaint();
    }

    /// Opens a terminal on this computer in a new tab. Only what the user does calls
    /// this, never anything that comes from a server.
    pub(super) fn open_local(&mut self, ctx: &egui::Context) {
        let options = self.terminal_options(ctx);
        let shell = LocalShell::usual(home_folder());
        let handle = Handle::Live(self.sessions.open_local(shell, options));
        let id = self.tabs.open(Active::local(handle), None);
        self.show_screen(Screen::Tab(id));
        ctx.request_repaint();
    }

    /// What a terminal starts with in a new tab.
    fn terminal_options(&self, ctx: &egui::Context) -> TerminalOptions {
        let cell = terminal_view::cell_size(ctx, &self.theme, self.zoom);
        // What is left of the content area next to the bars and the padding.
        // The view corrects it when it is first shown.
        let header = tab_bar::height(&self.theme);
        let bars = if self.tabs.is_empty() {
            // The strip above a page makes way for them.
            header * 2.0 - self.theme.size.control_height
        } else {
            header
        };
        let padding = self.theme.spacing.s * 2.0;
        let area = self.content_size
            - egui::vec2(padding, bars + padding)
            - style::terminal_frame(&self.theme).total_margin().sum();
        TerminalOptions {
            size: terminal_view::grid_size(area, cell).unwrap_or_default(),
            scrollback: SCROLLBACK,
            palette: Palette::from(&self.theme.color.terminal),
        }
    }

    /// The terminal on screen, once its session has one to show.
    pub(super) fn terminal_host(&self) -> Option<&dyn TerminalHost> {
        let session = &self.shown_tab()?.session;
        session
            .has_text()
            .then(|| session.terminal_host(&self.sessions))
            .flatten()
    }

    /// The saved hosts with a running shell.
    pub(super) fn connected_hosts(&self) -> Vec<HostId> {
        self.tabs
            .iter()
            .filter(|tab| tab.session.phase == Phase::Connected)
            .filter_map(|tab| tab.session.saved.as_ref())
            .map(|host| host.id().clone())
            .collect()
    }

    pub(super) fn tab_bar(&mut self, ui: &mut egui::Ui) {
        let items: Vec<Item> = self
            .tabs
            .iter()
            .map(|tab| Item {
                id: tab.id(),
                name: tab.name(),
                mark: mark(
                    &tab.session.phase,
                    tab.session.has_unseen_output(&self.sessions),
                    &tab.files.transfers,
                ),
            })
            .collect();
        let shown = self.shown_tab().map(Tab::id);
        let reveal = std::mem::take(&mut self.reveal_tab);
        match tab_bar::show(ui, &self.theme, &items, shown, reveal) {
            Some(tab_bar::Request::Show(id)) => self.show_screen(Screen::Tab(id)),
            Some(tab_bar::Request::Close(id)) => self.request_close_tab(id),
            None => return,
        }
        ui.ctx().request_repaint();
    }

    /// A tab that has no terminal to show, or not yet.
    pub(super) fn waiting(&mut self, ui: &mut egui::Ui, id: TabId) {
        let Some(tab) = self.tabs.get(id) else {
            return;
        };
        let name = tab.name();
        let session = &tab.session;
        let what = match &session.phase {
            Phase::Failed(reason) => {
                let reason = reason.clone();
                self.failed(ui, id, &name, &reason);
                return;
            }
            Phase::LoggingIn | Phase::AskSecret(_) => "Logging in\u{2026}".to_owned(),
            _ if session.is_local => "Starting\u{2026}".to_owned(),
            _ => format!("Connecting to {}\u{2026}", session.host),
        };
        if connect::progress(ui, &self.theme, &name, &what) {
            self.close_tab(id);
            ui.ctx().request_repaint();
        }
    }

    fn failed(&mut self, ui: &mut egui::Ui, id: TabId, name: &str, reason: &str) {
        let Some(tab) = self.tabs.get(id) else {
            return;
        };
        // A host that has been deleted since cannot be tried again.
        let host = tab
            .session
            .saved
            .as_ref()
            .map(|host| host.id().clone())
            .filter(|host| self.saved.hosts.get(host).is_some());
        let is_local = tab.session.is_local;
        let remedies: &[Remedy] = match (&host, &tab.form) {
            _ if is_local => &[Remedy::TryAgain, Remedy::Close],
            (Some(_), _) => &[Remedy::TryAgain, Remedy::EditHost, Remedy::Close],
            (None, Some(_)) => &[Remedy::BackToForm, Remedy::Close],
            (None, None) => &[Remedy::Close],
        };
        let Some(remedy) = connect::failed(ui, &self.theme, name, reason, remedies) else {
            return;
        };
        let ctx = ui.ctx();
        match (remedy, host) {
            (Remedy::TryAgain, _) if is_local => self.open_again(id),
            (Remedy::TryAgain, Some(host)) => self.connect_host(ctx, &host, Some(id)),
            (Remedy::EditHost, Some(host)) => {
                self.show_screen(Screen::Hosts);
                self.hosts_request(ctx, hosts::Request::Edit(host));
            }
            (Remedy::BackToForm, _) => {
                let form = self.tabs.get_mut(id).and_then(|tab| tab.form.take());
                if let Some(mut form) = form {
                    form.error = Some(reason.to_owned());
                    // What is typed there now may hold a password.
                    self.form.forget_secrets(ctx);
                    self.form = form;
                    self.saved.view = saved::View::Unsaved;
                }
                self.drop_tab(id, Screen::Hosts);
            }
            _ => self.close_tab(id),
        }
        ctx.request_repaint();
    }

    /// The terminal with its header and, once it is over, what happened.
    pub(super) fn terminal(&mut self, ui: &mut egui::Ui, id: TabId) {
        let Some(tab) = self.tabs.get(id) else {
            return;
        };
        let name = tab.session.name();
        let live = tab.session.phase == Phase::Connected;
        let is_local = tab.session.is_local;
        let pasting = tab.pending_paste.is_some();
        let files_open = tab.files.open;
        // Once the shell is gone, the panel can only be opened for what is still
        // being copied, or closed.
        let has_files = files_open || self.can_toggle_files();

        let mut close = false;
        let mut toggle = false;
        egui::Panel::top("session-header")
            .resizable(false)
            .show_separator_line(false)
            .frame(style::bar_frame(&self.theme))
            .show(ui, |ui| {
                widgets::spotlight(ui, &self.theme, ui.clip_rect());
                self.show_notices(ui);
                ui.horizontal(|ui| {
                    ui.set_min_height(self.theme.size.control_height);
                    ui.add(egui::Label::new(&name).truncate());
                    let right = egui::Layout::right_to_left(egui::Align::Center);
                    ui.with_layout(right, |ui| {
                        if live {
                            let (icon, label) = if is_local {
                                (Icon::Close, "Close")
                            } else {
                                (Icon::Disconnect, "Disconnect")
                            };
                            close = widgets::button(ui, &self.theme, icon, label).clicked();
                        }
                        if has_files {
                            let files = widgets::labelled(&self.theme, Some(Icon::Folder), "Files");
                            toggle = widgets::toggle(ui, &self.theme, files_open, files).clicked();
                        }
                    });
                });
            });
        let wish = (!live).then(|| self.ended_bar(ui, id)).flatten();
        match wish {
            Some(Wish::Close) => close = true,
            Some(Wish::Again) => self.connect_again(ui.ctx(), id),
            Some(Wish::OpenAgain) => self.open_again(id),
            Some(Wish::Now) => {
                if let Some(tab) = self.tabs.get(id) {
                    tab.session.connect_now(&self.sessions);
                }
            }
            Some(Wish::Stop) => {
                if let Some(tab) = self.tabs.get(id) {
                    tab.session.stop_connecting(&self.sessions);
                }
            }
            None => {}
        }
        if wish.is_some() {
            ui.ctx().request_repaint();
        }

        if toggle {
            self.toggle_files(ui.ctx());
        }
        self.files_panel(ui, id);

        let state = ViewState {
            zoom: self.zoom,
            take_focus: std::mem::take(&mut self.focus_terminal) && !pasting,
            live,
            in_front: self.wanted_dialog().is_none(),
        };
        egui::CentralPanel::default()
            .frame(style::terminal_frame(&self.theme))
            .show(ui, |ui| {
                if let Some(tab) = self.tabs.get_mut(id)
                    && let Some(host) = tab.session.terminal_host(&self.sessions)
                {
                    tab.view.show(ui, &self.theme, host, state);
                }
            });
        if live {
            self.resize_others(id);
        }

        if close {
            self.request_close_tab(id);
            ui.ctx().request_repaint();
        }
    }

    /// Below a terminal without a shell: what happened, and what can be done.
    fn ended_bar(&self, ui: &mut egui::Ui, id: TabId) -> Option<Wish> {
        let tab = self.tabs.get(id)?;
        let (what, wishes): (String, &[Wish]) = match &tab.session.phase {
            Phase::Waiting { reason, until } => {
                let left = until.saturating_duration_since(Instant::now());
                // Rounded up, so that it ends with 1 and not with 0.
                let seconds = left.as_secs_f32().ceil().max(1.0);
                // When the number changes.
                let next = left.as_secs_f32() - (seconds - 1.0);
                ui.ctx()
                    .request_repaint_after(Duration::from_secs_f32(next.clamp(0.02, 1.0)));
                (
                    format!("{reason} Connecting again in {seconds} s."),
                    &[Wish::Now, Wish::Stop],
                )
            }
            Phase::Finishing(what) => (what.clone(), &[Wish::Close]),
            Phase::Over(what) | Phase::Failed(what) if tab.session.is_local => {
                (what.clone(), &[Wish::OpenAgain, Wish::Close])
            }
            _ if tab.session.is_local => ("Starting\u{2026}".to_owned(), &[Wish::Stop]),
            Phase::Over(what) if self.can_connect_again(tab) => {
                (what.clone(), &[Wish::Again, Wish::Close])
            }
            Phase::Over(what) | Phase::Failed(what) => (what.clone(), &[Wish::Close]),
            _ => (
                format!("Connecting to {} again\u{2026}", tab.session.host),
                &[Wish::Stop],
            ),
        };
        egui::Panel::bottom("session-over")
            .resizable(false)
            .show_separator_line(false)
            .frame(style::bar_frame(&self.theme))
            .show(ui, |ui| {
                widgets::spotlight(ui, &self.theme, ui.clip_rect());
                ui.add(egui::Label::new(what).wrap());
                ui.horizontal(|ui| {
                    let clicked = |wish: &&Wish| {
                        widgets::button(ui, &self.theme, wish.icon(), wish.label()).clicked()
                    };
                    // All of them are shown, also after one that was clicked.
                    let clicked: Vec<&Wish> = wishes.iter().filter(clicked).collect();
                    clicked.first().map(|wish| **wish)
                })
                .inner
            })
            .inner
    }

    /// Whether there is something to connect again with: a saved host, or what was
    /// typed without the secrets.
    fn can_connect_again(&self, tab: &Tab) -> bool {
        let is_saved = |host: &HostProfile| self.saved.hosts.get(host.id()).is_some();
        tab.session
            .saved
            .as_ref()
            .map_or(tab.form.is_some(), is_saved)
    }

    /// Starts another shell on this computer in a tab whose shell is over.
    fn open_again(&mut self, id: TabId) {
        if let Some(tab) = self.tabs.get_mut(id) {
            tab.session.open_again(&self.sessions);
        }
    }

    /// Starts another shell in a tab whose session is over.
    fn connect_again(&mut self, ctx: &egui::Context, id: TabId) {
        let Some(tab) = self.tabs.get_mut(id) else {
            return;
        };
        let Some(old) = &tab.session.saved else {
            // The password has to be typed again: Cairn did not keep it.
            if let Some(form) = &tab.form {
                self.form.forget_secrets(ctx);
                self.form = form.without_secrets();
                self.saved.view = saved::View::Unsaved;
                self.saved.again = Some(id);
                self.show_screen(Screen::Hosts);
            }
            return;
        };
        let Some(host) = self.saved.hosts.get(old.id()).cloned() else {
            return;
        };
        let request = ConnectRequest::to_host(&host);
        if tab.session.is_at(&request) {
            tab.session.saved = Some(host);
            tab.session.connect_again(&self.sessions, request);
        } else {
            // It has another address or user by now, which does not belong below
            // the text of this one.
            self.connect_host(ctx, host.id(), Some(id));
        }
    }

    /// Uses what was typed on the form for the tab that asked for it, if that is
    /// still possible. Returns the request otherwise.
    pub(super) fn connect_in_again(
        &mut self,
        request: ConnectRequest,
        form: ConnectForm,
    ) -> Option<(ConnectRequest, ConnectForm)> {
        let id = self.saved.again.take();
        let tab = id.and_then(|id| self.tabs.get_mut(id)).filter(|tab| {
            matches!(tab.session.phase, Phase::Over(_)) && tab.session.is_at(&request)
        });
        let Some(tab) = tab else {
            return Some((request, form));
        };
        tab.form = Some(form);
        tab.session.connect_again(&self.sessions, request);
        let id = tab.id();
        self.show_screen(Screen::Tab(id));
        None
    }

    /// Gives every other running shell the size of the one on screen, so that it
    /// is already right when the user goes there.
    fn resize_others(&self, shown: TabId) {
        let Some(open) = self.tabs.get(shown).map(|tab| tab.files.open) else {
            return;
        };
        // A tab whose files panel differs gets its size when it is shown.
        let running = |tab: &Tab| tab.session.phase == Phase::Connected && tab.files.open == open;
        let Some(size) = self
            .tabs
            .get(shown)
            .and_then(|tab| tab.session.terminal_host(&self.sessions))
            .map(|host| host.terminal().size())
        else {
            return;
        };
        for tab in self.tabs.iter().filter(|tab| running(tab)) {
            if let Some(host) = tab.session.terminal_host(&self.sessions) {
                let current = host.terminal().size();
                if current != size {
                    host.resize(size);
                }
            }
        }
    }

    /// The same for a shell on this computer.
    #[cfg(test)]
    pub(super) fn attach_local(
        &mut self,
        fake: std::sync::Arc<crate::session::fake::FakeSession>,
    ) -> TabId {
        let id = self.tabs.open(Active::local(Handle::Fake(fake)), None);
        self.show_screen(Screen::Tab(id));
        id
    }

    /// Opens a tab with a stand-in session and shows it.
    #[cfg(test)]
    pub(super) fn attach(
        &mut self,
        fake: std::sync::Arc<crate::session::fake::FakeSession>,
    ) -> TabId {
        let session = Active::new(Handle::Fake(fake), "example.org", 22, "me");
        let id = self.tabs.open(session, None);
        self.show_screen(Screen::Tab(id));
        id
    }
}

/// Where a terminal on this computer starts.
fn home_folder() -> Option<std::path::PathBuf> {
    directories::UserDirs::new().map(|dirs| dirs.home_dir().to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn marks_tell_what_a_tab_is_waiting_for() {
        for (phase, unseen, expected) in [
            (Phase::Connecting, false, Some(Mark::Connecting)),
            (Phase::LoggingIn, false, Some(Mark::Connecting)),
            (Phase::Connected, false, None),
            (Phase::Connected, true, Some(Mark::Output)),
            (
                Phase::Waiting {
                    reason: String::new(),
                    until: Instant::now(),
                },
                true,
                Some(Mark::Connecting),
            ),
            (Phase::Over(String::new()), true, Some(Mark::Ended)),
            (Phase::Failed(String::new()), false, Some(Mark::Ended)),
        ] {
            assert_eq!(mark(&phase, unseen, &[]), expected, "{phase:?} {unseen}");
        }
    }
}
