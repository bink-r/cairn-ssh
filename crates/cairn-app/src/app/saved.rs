//! Saved hosts in the app: which part of the "Hosts" screen is shown, opening,
//! changing, and deleting hosts, and the file picker.

use std::path::Path;
use std::sync::mpsc::{Receiver, TryRecvError};

use cairn_core::hosts::HostId;
use cairn_core::secrets::SecretId;
use cairn_core::ssh::ConnectRequest;
use eframe::egui;

use super::{CairnApp, Screen};
use crate::hosts::Hosts;
use crate::picker::{self, Picker};
use crate::screens::connect;
use crate::screens::host_form::{self, HostForm};
use crate::screens::hosts;
use crate::session::Phase;
use crate::tabs::{Tab, TabId};
use crate::widgets;

/// What the "Hosts" screen shows.
pub(super) enum View {
    Grid,
    /// The form that connects without saving.
    Unsaved,
    Form(Box<HostForm>),
}

/// Whose commands are to be forgotten.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Forget {
    Host(HostId),
    All,
}

/// The state around saved hosts.
pub(super) struct Saved {
    pub(super) hosts: Hosts,
    pub(super) view: View,
    /// The tab that is to connect again with what is typed on the form.
    pub(super) again: Option<TabId>,
    search: String,
    /// The host waiting for the user to confirm its deletion.
    pub(super) delete: Option<HostId>,
    /// The commands waiting for the user to confirm that they are forgotten.
    pub(super) forget: Option<Forget>,
    pub(super) picker: Picker,
    /// The open file picker and the form it was opened for.
    picking: Option<(u64, Receiver<Option<std::path::PathBuf>>)>,
    /// The form that asked for a file in this frame.
    browse: Option<u64>,
    forms_opened: u64,
    /// Forms that were open when another one was opened, the last one on top.
    forms_below: Vec<HostForm>,
}

impl Saved {
    pub(super) fn load(config_dir: &Path) -> Self {
        // A test that forgets to supply its own picker must not open a real one.
        let picker: Picker = if cfg!(test) {
            Box::new(|_, _| Box::pin(std::future::ready(None)))
        } else {
            picker::system()
        };
        Self {
            hosts: Hosts::load(config_dir),
            view: View::Grid,
            again: None,
            search: String::new(),
            delete: None,
            forget: None,
            picker,
            picking: None,
            browse: None,
            forms_opened: 0,
            forms_below: Vec::new(),
        }
    }
}

impl CairnApp {
    /// Whether the form for a saved host is what the screen shows.
    pub(super) fn shows_form(&self) -> bool {
        self.screen == Screen::Hosts && matches!(self.saved.view, View::Form(_))
    }

    /// Shows a form. One that is open already waits below it, so that nothing that
    /// was typed is lost.
    fn open_form(&mut self, form: HostForm) {
        match std::mem::replace(&mut self.saved.view, View::Grid) {
            View::Form(open) if form.editing.is_some() && open.editing == form.editing => {
                self.saved.view = View::Form(open);
                return;
            }
            View::Form(open) => self.saved.forms_below.push(*open),
            View::Grid | View::Unsaved => {}
        }
        self.saved.view = View::Form(Box::new(form));
    }

    /// Leaves the form on screen for the one below it, or for the grid.
    fn close_form(&mut self) {
        self.saved.view = self
            .saved
            .forms_below
            .pop()
            .map_or(View::Grid, |form| View::Form(Box::new(form)));
    }

    /// Whether the grid of saved hosts is what the screen shows.
    pub(super) fn shows_grid(&self) -> bool {
        self.screen == Screen::Hosts && matches!(self.saved.view, View::Grid)
    }

    /// Shows the saved hosts for a new tab, ready to search. A host that is being
    /// edited stays, because nothing may be lost by looking for another one.
    pub(super) fn choose_host(&mut self, ctx: &egui::Context) {
        self.leave_unsaved(ctx);
        self.show_screen(Screen::Hosts);
        if matches!(self.saved.view, View::Grid) {
            // Now for what is typed right away, and again in case the command
            // palette is just closing.
            ctx.memory_mut(|memory| memory.request_focus(hosts::search_id()));
            self.focus_later = Some(hosts::search_id());
        }
        ctx.request_repaint();
    }

    /// Leaves the form for connecting without saving. A password that was typed in
    /// it is not kept.
    fn leave_unsaved(&mut self, ctx: &egui::Context) {
        if matches!(self.saved.view, View::Unsaved) {
            self.form.forget_secrets(ctx);
            self.form.error = None;
            self.saved.view = View::Grid;
            self.saved.again = None;
        }
    }

    /// Shows the tab of a saved host, or connects if none is connected or about
    /// to be. A tab in which that failed is used again.
    pub(super) fn open_host(&mut self, ctx: &egui::Context, id: &HostId) {
        let of_host = |tab: &&Tab| {
            let saved = tab.session.saved.as_ref();
            saved.is_some_and(|host| host.id() == id)
        };
        let is_open = |tab: &&Tab| {
            !matches!(
                tab.session.phase,
                Phase::Over(_) | Phase::Failed(_) | Phase::ByUser
            )
        };
        let failed = |tab: &&Tab| matches!(tab.session.phase, Phase::Failed(_));
        let open = self
            .shown_tab()
            .filter(of_host)
            .filter(is_open)
            .or_else(|| self.tabs.iter().filter(of_host).find(is_open));
        if let Some(open) = open.map(Tab::id) {
            self.show_screen(Screen::Tab(open));
            ctx.request_repaint();
            return;
        }
        let place = self.tabs.iter().filter(of_host).find(failed).map(Tab::id);
        self.connect_host(ctx, id, place);
    }

    /// Connects to a saved host in a new tab, or in the tab `place`.
    pub(super) fn connect_host(&mut self, ctx: &egui::Context, id: &HostId, place: Option<TabId>) {
        let Some(profile) = self.saved.hosts.get(id).cloned() else {
            return;
        };
        self.leave_unsaved(ctx);
        let request = ConnectRequest::to_host(&profile);
        self.open_session(ctx, request, Some(profile), None, place);
    }

    /// The "Hosts" screen.
    pub(super) fn hosts_screen(&mut self, ui: &mut egui::Ui) {
        let connected = self.connected_hosts();
        match &mut self.saved.view {
            View::Grid => {
                let view = hosts::View {
                    hosts: self.saved.hosts.list(),
                    problem: self.saved.hosts.problem(),
                    connected: &connected,
                };
                if let Some(request) = hosts::show(ui, &self.theme, &view, &mut self.saved.search) {
                    self.hosts_request(ui.ctx(), request);
                }
            }
            View::Unsaved => match connect::show(ui, &self.theme, &mut self.form) {
                Some(connect::Request::Connect(request)) => {
                    // It holds no secrets any more. The tab keeps it, in case the
                    // connection does not work.
                    let form = std::mem::take(&mut self.form);
                    self.saved.view = View::Grid;
                    if let Some((request, form)) = self.connect_in_again(*request, form) {
                        self.open_session(ui.ctx(), request, None, Some(form), None);
                    }
                    ui.ctx().request_repaint();
                }
                Some(connect::Request::Back) => {
                    self.leave_unsaved(ui.ctx());
                    ui.ctx().request_repaint();
                }
                None => {}
            },
            View::Form(form) => {
                let profile = form
                    .editing
                    .as_ref()
                    .and_then(|id| self.saved.hosts.get(id));
                let saved = profile.map(|profile| host_form::Saved {
                    details: profile.details(),
                    secret: self.sessions.secret_status(&SecretId::of(profile)),
                });
                let picking = self.saved.picking.is_some();
                let request = host_form::show(ui, &self.theme, form, saved.as_ref(), picking);
                if let Some(request) = request {
                    self.form_request(ui.ctx(), request);
                }
            }
        }
    }

    pub(super) fn hosts_request(&mut self, ctx: &egui::Context, request: hosts::Request) {
        match request {
            hosts::Request::Open(id) => self.open_host(ctx, &id),
            hosts::Request::OpenAnother(id) => self.connect_host(ctx, &id, None),
            hosts::Request::Edit(id) => {
                if let Some(profile) = self.saved.hosts.get(&id) {
                    self.sessions.retry_secret_status(&SecretId::of(profile));
                    self.saved.forms_opened += 1;
                    let form = HostForm::edit(self.saved.forms_opened, profile);
                    self.open_form(form);
                }
            }
            hosts::Request::ForgetCommands(id) => self.saved.forget = Some(Forget::Host(id)),
            hosts::Request::Delete(id) => self.saved.delete = Some(id),
            hosts::Request::New => {
                self.saved.forms_opened += 1;
                let form = HostForm::new(self.saved.forms_opened);
                self.open_form(form);
            }
            hosts::Request::ConnectUnsaved => self.saved.view = View::Unsaved,
            hosts::Request::Reload => self.saved.hosts.reload(),
        }
        ctx.request_repaint();
    }

    fn form_request(&mut self, ctx: &egui::Context, request: host_form::Request) {
        let View::Form(form) = &mut self.saved.view else {
            return;
        };
        ctx.request_repaint();
        match request {
            host_form::Request::Cancel => self.close_form(),
            host_form::Request::Browse => self.saved.browse = Some(form.number),
            host_form::Request::Forget => {
                if let Some(profile) = form
                    .editing
                    .as_ref()
                    .and_then(|id| self.saved.hosts.get(id))
                {
                    self.sessions.forget_secrets(vec![SecretId::of(profile)]);
                }
            }
            host_form::Request::Save | host_form::Request::SaveAndConnect => {
                let saved = form.details().and_then(|details| match &form.editing {
                    Some(id) => self.saved.hosts.update(id, details),
                    None => self
                        .saved
                        .hosts
                        .add(details)
                        .map(|profile| (profile, Vec::new())),
                });
                match saved {
                    Ok((profile, orphaned)) => {
                        self.sessions.forget_secrets(orphaned);
                        self.close_form();
                        if request == host_form::Request::SaveAndConnect {
                            self.open_host(ctx, profile.id());
                        }
                    }
                    Err(error) => form.error = Some(error),
                }
            }
        }
    }

    /// Deletes a saved host, its secrets, and its commands. A session with it goes on.
    pub(super) fn delete_host(&mut self, id: &HostId) {
        match self.saved.hosts.remove(id) {
            Ok(orphaned) => {
                self.sessions.forget_secrets(orphaned);
                self.sessions.forget_commands(id);
            }
            Err(error) => self.notify(error),
        }
    }

    /// Opens the file picker that was asked for, and takes over its choice.
    pub(super) fn update_picker(&mut self, ctx: &egui::Context, frame: &eframe::Frame) {
        if let Some(number) = self.saved.browse.take()
            && self.saved.picking.is_none()
            && let View::Form(form) = &self.saved.view
        {
            let picked = (self.saved.picker)(&form.key_file, frame);
            self.saved.picking = Some((number, picker::wait(picked, ctx)));
        }
        let Some((number, receiver)) = &self.saved.picking else {
            return;
        };
        let choice = match receiver.try_recv() {
            Ok(choice) => choice,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => None,
        };
        // A choice for a form that is gone is dropped.
        if let View::Form(form) = &mut self.saved.view
            && form.number == *number
            && let Some(path) = choice
        {
            form.key_file = path.display().to_string();
        }
        self.saved.picking = None;
        ctx.request_repaint();
    }

    /// The question before deleting a host.
    pub(super) fn delete_dialog(
        &mut self,
        ctx: &egui::Context,
        id: egui::Id,
        host: &HostId,
        opened: bool,
    ) -> bool {
        let Some(profile) = self.saved.hosts.get(host) else {
            self.saved.delete = None;
            return true;
        };
        let details = profile.details();
        let what = match details.key_file() {
            None => "password",
            Some(_) => "passphrase",
        };
        let choice = widgets::dialog(
            ctx,
            &self.theme,
            widgets::Dialog {
                id,
                title: &format!("Delete {}?", details.label()),
                tone: widgets::Tone::Danger,
                agree: &["Delete"],
                opened,
                ignore_clicks: false,
            },
            |ui| {
                let text = format!(
                    "This also deletes its {what} from the keychain, and the commands that Cairn \
                     remembers for it."
                );
                ui.add(egui::Label::new(text).wrap());
            },
            |_| true,
        );
        let Some(choice) = choice else {
            return false;
        };
        self.saved.delete = None;
        if choice == widgets::Choice::Agree(0) {
            self.delete_host(host);
        }
        true
    }
    /// Asks whether to forget commands. Returns whether the dialog is done.
    pub(super) fn forget_commands_dialog(
        &mut self,
        ctx: &egui::Context,
        id: egui::Id,
        what: &Forget,
        opened: bool,
    ) -> bool {
        let whose = match what {
            Forget::All => "all servers".to_owned(),
            Forget::Host(host) => match self.saved.hosts.get(host) {
                Some(profile) => profile.details().label().to_string(),
                None => {
                    self.saved.forget = None;
                    return true;
                }
            },
        };
        let choice = widgets::dialog(
            ctx,
            &self.theme,
            widgets::Dialog {
                id,
                title: &format!("Forget the commands of {whose}?"),
                tone: widgets::Tone::Danger,
                agree: &["Forget"],
                opened,
                ignore_clicks: false,
            },
            |ui| {
                let text = "Cairn no longer suggests them. The history on the server itself stays.";
                ui.add(egui::Label::new(text).wrap());
            },
            |_| true,
        );
        let Some(choice) = choice else {
            return false;
        };
        self.saved.forget = None;
        if choice == widgets::Choice::Agree(0) {
            match what {
                Forget::All => self.sessions.forget_all_commands(),
                Forget::Host(host) => self.sessions.forget_commands(host),
            }
        }
        true
    }
}
