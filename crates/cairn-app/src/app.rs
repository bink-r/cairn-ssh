//! The application state, startup, input routing, and the window layout.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::Context as _;
use cairn_core::crash::CrashFile;
use cairn_core::hosts::HostId;
use cairn_core::keymap::{Action, KeyChord, KeyContext, Keymap, Platform, PresetId, Resolution};
use cairn_core::known_hosts::{KnownEntry, KnownHosts, KnownHostsError};
use cairn_core::secrets::SecretStore;
use cairn_core::session::{HostKeyQuestion, SecretQuestion, SessionManager};
use cairn_core::settings::ThemeChoice;
use cairn_core::sftp::{Question, TransferId};
use cairn_core::ssh::SecretString;
use cairn_core::suggest::Take;
use cairn_core::terminal::{
    InputModes, Scroll, encode_key, encode_paste, encode_text, paste_needs_confirmation,
};
use cairn_core::theme::Theme;
use eframe::egui::{self, text_edit::TextEditState};

use crate::errors;
use crate::icon::Icon;
use crate::input::{chord_from_egui, moves_focus, text_field_command};
use crate::preferences::Preferences;
use crate::screens::connect::ConnectForm;
use crate::screens::files::Deletion;
use crate::screens::host_key;
use crate::screens::hosts;
use crate::screens::palette::Palette;
use crate::screens::preset_editor::{self, PresetEditor};
use crate::screens::secret;
use crate::screens::settings::{self, KeyTester, Request};
use crate::screens::trusted::{self, TrustedServers};
use crate::session::Phase;
use crate::tabs::{Tab, TabId, Tabs};
use crate::terminal_view;
use crate::{style, widgets, window_frame};

mod files;
mod palette;
mod presets;
mod saved;
mod sessions;

/// The servers the user trusts, in the configuration directory.
/// Says where the last crash was.
pub const CRASH_FILE: &str = "crash.txt";
const KNOWN_HOSTS_FILE: &str = "known_hosts";
/// Holds the commands of saved hosts, encrypted.
const COMMANDS_DIR: &str = "commands";
/// Lines of history a terminal keeps.
const SCROLLBACK: usize = 10_000;
/// One step of zooming, and its limits.
const ZOOM_STEP: f32 = 1.1;
/// The part of the height that notices may take.
const NOTICES_PART: f32 = 0.4;
const ZOOM_MIN: f32 = 0.5;
const ZOOM_MAX: f32 = 3.0;
/// Seconds after a host key dialog, or the question of a transfer, opens in which
/// clicks cannot agree, so that the second click of a double click on "Connect",
/// or a click that was meant for something else, cannot answer it.
const CLICK_DELAY: f64 = 0.5;

/// The screen shown next to the sidebar.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Screen {
    Hosts,
    Settings,
    Tab(TabId),
}

/// What a dialog is about.
enum Subject {
    /// Closing the window while shells are running.
    CloseWindow,
    Palette,
    /// Closing a tab while files are being copied.
    CloseTab(TabId),
    HostKey(TabId, Arc<HostKeyQuestion>),
    /// A password or passphrase is needed.
    Secret(TabId, Arc<SecretQuestion>),
    Paste(TabId),
    /// Deleting files on the server.
    DeleteFiles(TabId, Arc<Deletion>),
    /// A transfer asks what to do.
    Transfer(TabId, TransferId, Arc<Question>),
    Delete(HostId),
    DeletePreset(PresetId),
    ForgetCommands(saved::Forget),
    /// Removing a trusted server.
    Forget(Box<KnownEntry>),
}

impl Subject {
    /// Whether both are the very same question. One that is asked again is not.
    fn is_same(&self, other: &Subject) -> bool {
        match (self, other) {
            (Subject::HostKey(tab, own), Subject::HostKey(other_tab, other)) => {
                tab == other_tab && Arc::ptr_eq(own, other)
            }
            (Subject::Secret(tab, own), Subject::Secret(other_tab, other)) => {
                tab == other_tab && Arc::ptr_eq(own, other)
            }
            (Subject::Paste(own), Subject::Paste(other))
            | (Subject::CloseTab(own), Subject::CloseTab(other)) => own == other,
            (Subject::DeleteFiles(tab, own), Subject::DeleteFiles(other_tab, other)) => {
                tab == other_tab && Arc::ptr_eq(own, other)
            }
            (Subject::Transfer(tab, id, own), Subject::Transfer(other_tab, other_id, other)) => {
                tab == other_tab && id == other_id && Arc::ptr_eq(own, other)
            }
            (Subject::CloseWindow, Subject::CloseWindow) | (Subject::Palette, Subject::Palette) => {
                true
            }
            (Subject::Delete(own), Subject::Delete(other)) => own == other,
            (Subject::DeletePreset(own), Subject::DeletePreset(other)) => own == other,
            (Subject::ForgetCommands(own), Subject::ForgetCommands(other)) => own == other,
            (Subject::Forget(own), Subject::Forget(other)) => own == other,
            _ => false,
        }
    }
}

/// How far closing the window has come.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Closing {
    No,
    /// The user has to say whether the running shells may end.
    Asking,
    /// The user has agreed.
    Agreed,
}

/// The dialog on screen and what the user has done in it.
struct OpenDialog {
    subject: Subject,
    /// Makes the widgets of this dialog differ from those of any other.
    number: u64,
    /// The time of its first frame.
    opened_at: f64,
    /// The box "I have checked the new fingerprint", "Save in the keychain", or
    /// "Do this for all".
    checked: bool,
    /// The password or passphrase being typed, which is wiped with the dialog,
    /// or the name for a file.
    text: String,
    /// What had the keyboard focus before.
    focus_before: Option<egui::Id>,
}

/// The field of the password dialog with this number.
fn secret_field(number: u64) -> egui::Id {
    egui::Id::unique(("secret-field", number))
}

/// The whole application.
pub struct CairnApp {
    theme: Theme,
    /// The dark and the light one.
    themes: Box<(Theme, Theme)>,
    preferences: Preferences,
    tester: KeyTester,
    /// The editor of custom presets on the settings screen.
    editor: PresetEditor,
    screen: Screen,
    /// Messages shown until the user dismisses them.
    notices: Vec<String>,
    sessions: SessionManager,
    tabs: Tabs,
    /// The bar scrolls to the shown tab when it is next drawn.
    reveal_tab: bool,
    form: ConnectForm,
    /// Saved hosts and what is shown of them.
    saved: saved::Saved,
    /// The same for all tabs.
    zoom: f32,
    /// The terminal gets the keyboard focus when it is next shown.
    focus_terminal: bool,
    /// Gets the keyboard focus in the next frame. What is behind a dialog cannot
    /// have it before that.
    focus_later: Option<egui::Id>,
    /// The screen that asked for the clipboard. Its text arrives in a later
    /// frame, and must not reach another tab.
    paste_target: Option<Screen>,
    closing: Closing,
    /// The tab that the user wants to close while it copies files.
    closing_tab: Option<TabId>,
    /// The file pickers for transfers.
    transfers: files::Transfers,
    /// Where the files panel was in the last frame, if there was one.
    files_rect: Option<egui::Rect>,
    /// The command palette, while it is open.
    palette: Option<Palette>,
    /// The last key that was pressed in a dialog. While it is held it means
    /// nothing to what is behind the dialog.
    dialog_key: Option<egui::Key>,
    /// The dialog of the last frame, if there was one.
    dialog: Option<OpenDialog>,
    /// How many dialogs have been opened.
    dialogs_opened: u64,
    /// Cairn's list of trusted servers.
    known_hosts_file: PathBuf,
    /// The same list, to show and remove its entries.
    known_hosts: KnownHosts,
    /// What the settings screen shows of it.
    trusted: TrustedServers,
    /// The area next to the sidebar, for the size of a new terminal.
    content_size: egui::Vec2,
}

impl CairnApp {
    /// Loads the preferences in `config_dir` and styles `ctx`. The servers that
    /// OpenSSH trusts are read from `openssh_known_hosts`, and `secrets` keeps the
    /// passwords of saved hosts. Nothing is written. Problems with the user's files become notices.
    ///
    /// # Errors
    ///
    /// Fails if the assets built into the binary are invalid, or if the threads
    /// for the sessions cannot be started.
    pub fn new(
        ctx: &egui::Context,
        config_dir: &Path,
        openssh_known_hosts: Option<PathBuf>,
        secrets: Arc<dyn SecretStore>,
        platform: Platform,
    ) -> anyhow::Result<Self> {
        let themes = [Theme::dark(), Theme::light()];
        let [dark, light] = themes.map(|theme| theme.context("invalid built-in theme"));
        let (dark, light) = (dark?, light?);
        let (preferences, problems) = Preferences::load(config_dir, platform)?;
        let known_hosts_file = config_dir.join(KNOWN_HOSTS_FILE);
        let known_hosts = KnownHosts::new(known_hosts_file.clone(), openssh_known_hosts);
        let repaint = ctx.clone();
        let sessions = SessionManager::new(
            known_hosts.clone(),
            secrets,
            Arc::new(move || repaint.request_repaint()),
        )
        .context("cannot start the session threads")?
        .remember_commands_in(config_dir.join(COMMANDS_DIR));
        sessions.set_command_options(preferences.commands());

        style::install_fonts(ctx);
        let theme = wanted_theme(ctx, preferences.theme(), &dark, &light).clone();
        style::install(ctx, &theme, preferences.theme(), preferences.animations());
        ctx.options_mut(|options| {
            // Both would act on key presses without asking the Keymap. The
            // default quit shortcut, Ctrl+Q, also belongs to the remote shell.
            options.zoom_with_keyboard = false;
            options.quit_shortcuts.clear();
            if platform == Platform::MacOs {
                // The one key that macOS itself reserves. It comes here because
                // the default menu, which would quit without asking, is off.
                options.quit_shortcuts.push(egui::KeyboardShortcut::new(
                    egui::Modifiers::MAC_CMD,
                    egui::Key::Q,
                ));
            }
        });

        let mut app = Self {
            theme,
            themes: Box::new((dark, light)),
            preferences,
            tester: KeyTester::default(),
            editor: PresetEditor::default(),
            screen: Screen::Hosts,
            notices: Vec::new(),
            sessions,
            tabs: Tabs::default(),
            reveal_tab: false,
            form: ConnectForm::default(),
            saved: saved::Saved::load(config_dir),
            zoom: 1.0,
            focus_terminal: false,
            focus_later: None,
            paste_target: None,
            closing: Closing::No,
            closing_tab: None,
            transfers: files::Transfers::default(),
            files_rect: None,
            palette: None,
            dialog_key: None,
            dialog: None,
            dialogs_opened: 0,
            trusted: TrustedServers::new(known_hosts_file.clone()),
            known_hosts_file,
            known_hosts,
            content_size: egui::Vec2::ZERO,
        };
        for problem in problems {
            app.notify(problem);
        }
        if let Some(place) = CrashFile::new(config_dir.join(CRASH_FILE)).take() {
            app.notify(format!(
                "Something in Cairn crashed the last time (version {place}). Your saved hosts \
                 and settings are not affected. If it happens again, report that line."
            ));
        }
        Ok(app)
    }

    /// Uses another theme if the user or the operating system wants one, also in
    /// terminals that are open.
    fn follow_theme(&mut self, ctx: &egui::Context) {
        let (dark, light) = &*self.themes;
        let wanted = wanted_theme(ctx, self.preferences.theme(), dark, light);
        if wanted.mode == self.theme.mode {
            return;
        }
        self.theme = wanted.clone();
        self.install_style(ctx);
        let palette = cairn_core::terminal::Palette::from(&self.theme.color.terminal);
        for tab in self.tabs.iter() {
            if let Some(host) = tab.session.terminal_host(&self.sessions) {
                host.terminal().set_palette(palette.clone());
            }
        }
        ctx.request_repaint();
    }

    fn install_style(&self, ctx: &egui::Context) {
        let choice = self.preferences.theme();
        style::install(ctx, &self.theme, choice, self.preferences.animations());
    }

    /// Shows a notice, unless the same one is already there.
    fn notify(&mut self, notice: String) {
        if !self.notices.contains(&notice) {
            self.notices.push(notice);
        }
    }

    /// The dialog that should be on screen. Of the tabs, only the shown one asks.
    fn wanted_dialog(&self) -> Option<Subject> {
        if self.closing == Closing::Asking {
            return Some(Subject::CloseWindow);
        }
        // A question that comes up meanwhile waits, so that it does not get what
        // the user types here.
        if self.palette.is_some() {
            return Some(Subject::Palette);
        }
        if let Some(id) = self.closing_tab.filter(|id| self.tabs.get(*id).is_some()) {
            return Some(Subject::CloseTab(id));
        }
        let of_tab = self.shown_tab().and_then(|tab| match &tab.session.phase {
            Phase::Confirm(question) => Some(Subject::HostKey(tab.id(), Arc::clone(question))),
            Phase::AskSecret(question) => Some(Subject::Secret(tab.id(), Arc::clone(question))),
            // What the user opened stays in front of what a transfer asks.
            _ => tab
                .pending_paste
                .is_some()
                .then_some(Subject::Paste(tab.id()))
                .or_else(|| {
                    let deletion = tab.files.deletion.clone()?;
                    Some(Subject::DeleteFiles(tab.id(), deletion))
                })
                .or_else(|| files::question_of(tab)),
        });
        of_tab
            .or_else(|| self.saved.delete.clone().map(Subject::Delete))
            .or_else(|| self.saved.forget.clone().map(Subject::ForgetCommands))
            .or_else(|| self.trusted.pending.clone().map(Subject::Forget))
            .or_else(|| {
                self.editor
                    .pending_delete
                    .clone()
                    .map(Subject::DeletePreset)
            })
    }

    /// Whether `subject` was already on screen in the last frame.
    fn is_shown(&self, subject: &Subject) -> bool {
        self.dialog
            .as_ref()
            .is_some_and(|dialog| dialog.subject.is_same(subject))
    }

    /// What has to happen also while the window cannot be seen.
    fn logic_without_frame(&mut self, ctx: &egui::Context) {
        if ctx.input(|input| input.viewport().close_requested()) {
            self.close_requested(ctx);
        }
    }

    /// Whether the dialog came up by itself just now, so that a key that is pressed
    /// is probably still meant for the shell.
    fn is_dialog_sudden(&self, ctx: &egui::Context) -> bool {
        let now = ctx.input(|input| input.time);
        self.dialog.as_ref().is_some_and(|dialog| {
            matches!(dialog.subject, Subject::Transfer(..)) && now - dialog.opened_at < CLICK_DELAY
        })
    }

    /// Whether the dialog that should be on screen is not there yet.
    fn is_dialog_new(&self) -> bool {
        self.wanted_dialog()
            .is_some_and(|subject| !self.is_shown(&subject))
    }

    fn focus(&self, ctx: &egui::Context) -> Focus {
        if self.wanted_dialog().is_some() {
            Focus::Dialog
        } else if self.screen == Screen::Settings
            && ctx.memory(|memory| {
                memory.has_focus(settings::tester_id())
                    || memory.has_focus(preset_editor::recorder_id())
            })
        {
            Focus::KeyTester
        } else if ctx.text_edit_focused() {
            Focus::TextField
        } else if self.is_in_files(ctx) {
            Focus::Files
        } else if self.terminal_host().is_some()
            && ctx.memory(|memory| memory.has_focus(terminal_view::id()))
        {
            Focus::Terminal
        } else {
            Focus::Elsewhere
        }
    }

    /// Takes the input that means something to the app or the shell out of the
    /// input, in order, and acts on it. All other events stay for the widgets.
    fn handle_input(&mut self, ctx: &egui::Context) {
        let mut focus = self.focus(ctx);
        let mut opening = self.is_dialog_new();
        let platform = self.preferences.platform();
        let events = ctx.input_mut(|input| std::mem::take(&mut input.events));
        let mut kept = Vec::with_capacity(events.len());
        let mut alt = ctx.input(|input| input.modifiers.alt);
        // The last key press already did something, so the text it typed must
        // not reach the shell as well. The text follows the press directly.
        let mut used = false;

        for event in events {
            let text_used = std::mem::take(&mut used);
            match event {
                egui::Event::Key {
                    key,
                    pressed: true,
                    repeat,
                    modifiers,
                    ..
                } if focus == Focus::Dialog => {
                    self.dialog_key = Some(key);
                    // Cut, copy, and paste work in a field of a dialog too.
                    if ctx.text_edit_focused()
                        && let Some(command) = text_field_command(key, modifiers, platform)
                    {
                        // Whatever was asked for before, this one is for the field.
                        self.paste_target = None;
                        ctx.send_viewport_cmd(command);
                        continue;
                    }
                    // A held key, or one pressed for what was there before,
                    // must not press a button of the dialog.
                    let is_sudden = self.is_dialog_sudden(ctx);
                    let presses =
                        matches!(key, egui::Key::Enter | egui::Key::Space | egui::Key::Escape);
                    if !(presses && (repeat || opening || is_sudden)) {
                        kept.push(egui::Event::Key {
                            key,
                            physical_key: None,
                            pressed: true,
                            repeat,
                            modifiers,
                        });
                    }
                }
                egui::Event::Key {
                    key,
                    pressed: true,
                    repeat,
                    modifiers,
                    ..
                } => {
                    alt = modifiers.alt;
                    if repeat && self.dialog_key == Some(key) {
                        used = true;
                        continue;
                    }
                    self.dialog_key = None;
                    let has_selection = self
                        .terminal_host()
                        .is_some_and(|host| host.terminal().has_selection());
                    let route = route(
                        key,
                        modifiers,
                        focus,
                        self.preferences.keymap(),
                        platform,
                        KeyContext {
                            has_selection,
                            has_suggestion: focus == Focus::Terminal
                                && self
                                    .terminal_host()
                                    .is_some_and(|host| host.line_hint().suggestion.is_some()),
                            is_full_screen: focus == Focus::Terminal
                                && self.terminal_host().is_some_and(|host| {
                                    host.terminal().input_modes().alternate_screen
                                }),
                        },
                    );
                    match route {
                        Route::Widgets => kept.push(event),
                        Route::Clipboard(command) => ctx.send_viewport_cmd(command),
                        Route::Test(chord) => self.test_key(ctx, chord),
                        Route::Dispatch(action) => {
                            used = true;
                            // Holding the keys must not close one tab after
                            // the other.
                            if !(repeat && acts_once(action)) {
                                self.dispatch(ctx, action);
                                // The rest of the input is for what the user
                                // sees from here on.
                                focus = self.focus(ctx);
                                opening = self.is_dialog_new();
                            }
                        }
                        Route::Shell(chord) => {
                            used = self.send(|modes| encode_key(chord, modes));
                        }
                    }
                }
                egui::Event::Text(_) if text_used => {}
                egui::Event::Text(text) if focus == Focus::Terminal => {
                    // Option composes characters on macOS.
                    let alt = alt && platform != Platform::MacOs;
                    self.send(|_| Some(encode_text(&text, alt)));
                }
                egui::Event::Ime(ime) if focus == Focus::Terminal => {
                    if let egui::ImeEvent::Commit(text) = ime {
                        self.send(|_| Some(encode_text(&text, false)));
                    }
                }
                // For the field of a dialog, also if there is a terminal behind it. Not
                // what was asked for in the shell just before the dialog opened.
                egui::Event::Paste(_)
                    if focus == Focus::Dialog
                        && self.paste_target.is_none()
                        && ctx.text_edit_focused() =>
                {
                    kept.push(event);
                }
                egui::Event::Paste(text)
                    if !matches!(focus, Focus::TextField | Focus::Files)
                        && self.terminal_host().is_some() =>
                {
                    let target = self.paste_target.take();
                    let is_meant = target.is_none_or(|screen| screen == self.screen);
                    // Ignored while a dialog is open.
                    if is_meant && focus != Focus::Dialog {
                        self.paste(text);
                    }
                }
                event => kept.push(event),
            }
        }
        ctx.input_mut(|input| input.events = kept);
    }

    /// Sends what `encode` makes of the input to the shell, shows the newest
    /// output, and clears the selection. Returns whether there was anything to send.
    fn send(&self, encode: impl FnOnce(InputModes) -> Option<Vec<u8>>) -> bool {
        let Some(host) = self.terminal_host() else {
            return false;
        };
        let modes = host.terminal().input_modes();
        let Some(bytes) = encode(modes).filter(|bytes| !bytes.is_empty()) else {
            return false;
        };
        {
            let mut terminal = host.terminal();
            terminal.scroll(Scroll::Bottom);
            // Whoever types is done with the selection. Ctrl+C then interrupts
            // again in the Windows preset.
            terminal.clear_selection();
        }
        host.send(bytes);
        true
    }

    fn paste(&mut self, text: String) {
        let Some(host) = self.terminal_host() else {
            return;
        };
        let modes = host.terminal().input_modes();
        if paste_needs_confirmation(&text, modes) {
            if let Screen::Tab(id) = self.screen
                && let Some(tab) = self.tabs.get_mut(id)
            {
                tab.pending_paste = Some(text);
            }
        } else {
            self.send(|modes| Some(encode_paste(&text, modes)));
        }
    }

    fn copy(&self, ctx: &egui::Context) {
        let Some(host) = self.terminal_host() else {
            return;
        };
        let text = {
            let mut terminal = host.terminal();
            let text = terminal.selected_text();
            if text.is_some() {
                // A second Ctrl+C then interrupts in the Windows preset.
                terminal.clear_selection();
            }
            text
        };
        if let Some(text) = text {
            ctx.copy_text(text);
            ctx.request_repaint();
        }
    }

    fn zoom(&mut self, ctx: &egui::Context, zoom: f32) {
        self.zoom = zoom.clamp(ZOOM_MIN, ZOOM_MAX);
        ctx.request_repaint();
    }

    fn show_screen(&mut self, screen: Screen) {
        let changes = screen != self.screen;
        if changes
            && let Screen::Tab(id) = self.screen
            && let Some(tab) = self.tabs.get_mut(id)
        {
            if let Some(host) = tab.session.terminal_host(&self.sessions) {
                tab.view.release_buttons(host);
            }
            tab.session.set_shown(&self.sessions, false);
        }
        self.screen = screen;
        if screen != Screen::Settings {
            self.editor.close();
        }
        match screen {
            Screen::Tab(_) => {
                if let Some(tab) = self.shown_tab() {
                    tab.session.set_shown(&self.sessions, true);
                }
                self.focus_terminal = true;
                self.reveal_tab = true;
            }
            Screen::Settings if changes => self.read_trusted(),
            _ => {}
        }
    }

    fn dispatch(&mut self, ctx: &egui::Context, action: Action) {
        match action {
            Action::OpenSettings => self.show_screen(Screen::Settings),
            Action::Copy => self.copy(ctx),
            // The text arrives as an event in a later frame.
            Action::Paste => {
                self.paste_target = Some(self.screen);
                ctx.send_viewport_cmd(egui::ViewportCommand::RequestPaste);
            }
            Action::ZoomIn => self.zoom(ctx, self.zoom * ZOOM_STEP),
            Action::ZoomOut => self.zoom(ctx, self.zoom / ZOOM_STEP),
            Action::ZoomReset => self.zoom(ctx, 1.0),
            Action::NewTab => self.choose_host(ctx),
            Action::LocalTerminal => self.open_local(ctx),
            Action::CloseTab => {
                if let Some(id) = self.shown_tab().map(Tab::id) {
                    self.request_close_tab(id);
                }
            }
            Action::NextTab => self.step_tab(true),
            Action::PreviousTab => self.step_tab(false),
            Action::ShowFiles => self.toggle_files(ctx),
            Action::TakeSuggestion => self.take_suggestion(ctx, Take::All),
            Action::TakeSuggestedWord => self.take_suggestion(ctx, Take::Word),
            Action::CommandPalette => self.open_palette(ctx),
        }
    }

    fn take_suggestion(&self, ctx: &egui::Context, take: Take) {
        if let Some(host) = self.terminal_host() {
            host.take_suggestion(take);
            ctx.request_repaint();
        }
    }

    /// Lets the user move the window by `rect`.
    fn window_handle(&mut self, ui: &egui::Ui, id: &str, rect: egui::Rect) {
        if window_frame::handle(ui, egui::Id::unique(id), rect) && self.terminal_host().is_some() {
            // Whoever moves the window wants to go on typing.
            self.focus_terminal = true;
        }
    }

    fn sidebar(&mut self, ui: &mut egui::Ui) {
        let platform = self.preferences.platform();
        ui.add_space(window_frame::sidebar_inset(&self.theme, platform));
        let whole = ui.clip_rect();
        let height = ui.cursor().top() - whole.top() + self.theme.size.control_height;
        self.window_handle(ui, "sidebar-handle", whole.with_max_y(whole.top() + height));
        ui.horizontal(|ui| {
            widgets::logo(ui, &self.theme);
            widgets::heading(ui, "Cairn");
        });
        ui.add_space(self.theme.spacing.l);

        let on_hosts = self.screen == Screen::Hosts;
        if widgets::nav_item(ui, &self.theme, Icon::Server, "Hosts", on_hosts).clicked() {
            self.show_screen(Screen::Hosts);
        }
        // The saved hosts scroll, so that what is below them stays in reach.
        let below = (self.theme.size.control_height + ui.spacing().item_spacing.y) * 2.0
            + ui.spacing().item_spacing.y;
        let height = (ui.available_height() - below).max(0.0);
        let clicked = hosts::sidebar_list(
            ui,
            &self.theme,
            self.saved.hosts.list(),
            &self.connected_hosts(),
            height,
        );
        let local = widgets::nav_item(ui, &self.theme, Icon::Terminal, "Local terminal", false);
        if local.clicked() {
            self.open_local(ui.ctx());
        }
        let on_settings = self.screen == Screen::Settings;
        if widgets::nav_item(ui, &self.theme, Icon::Settings, "Settings", on_settings).clicked() {
            self.show_screen(Screen::Settings);
        }
        if let Some(id) = clicked {
            self.open_host(ui.ctx(), &id);
        }
    }

    fn content(&mut self, ui: &mut egui::Ui) {
        // Only ever narrower: a larger maximum would widen the column past
        // the window.
        // The grid of hosts uses the whole width; text is easier to read in a
        // narrower column.
        if !self.shows_grid() {
            let width = ui.available_width().min(self.theme.size.content_max_width);
            ui.set_max_width(width);
        }

        match self.screen {
            Screen::Hosts => self.hosts_screen(ui),
            Screen::Tab(id) => self.waiting(ui, id),
            Screen::Settings => {
                let request = settings::show(
                    ui,
                    &self.theme,
                    &self.preferences,
                    &mut self.tester,
                    &mut self.editor,
                    &mut self.trusted,
                    self.sessions.commands_problem().as_deref(),
                );
                if let Some(request) = request {
                    self.apply(ui.ctx(), request);
                    // Show the result of the request without waiting for input.
                    ui.ctx().request_repaint();
                }
            }
        }
    }

    fn dialogs(&mut self, ctx: &egui::Context) {
        let Some(subject) = self.wanted_dialog() else {
            self.close_dialog(ctx);
            return;
        };
        let now = ctx.input(|input| input.time);
        let opened = !self.is_shown(&subject);
        if opened {
            self.close_dialog(ctx);
            self.dialogs_opened += 1;
            let checked = matches!(&subject, Subject::Secret(_, question) if question.was_saved());
            let text = match &subject {
                Subject::Transfer(_, _, question) => match &**question {
                    Question::UnusableName { suggestion, .. } => suggestion.as_str().to_owned(),
                    Question::Exists { .. } => String::new(),
                },
                _ => String::new(),
            };
            self.dialog = Some(OpenDialog {
                subject,
                number: self.dialogs_opened,
                opened_at: now,
                checked,
                text,
                focus_before: ctx.memory(|memory| memory.focused()),
            });
        }
        let Some(dialog) = &mut self.dialog else {
            return;
        };
        let number = dialog.number;
        let id = egui::Id::unique(("dialog", number));

        match &dialog.subject {
            Subject::Palette => {
                if self.show_palette(ctx, id) {
                    self.close_dialog(ctx);
                    ctx.request_repaint();
                }
            }
            Subject::CloseWindow => {
                if self.ask_to_close(ctx, id, opened) {
                    self.close_dialog(ctx);
                    ctx.request_repaint();
                }
            }
            Subject::CloseTab(tab) => {
                let tab = *tab;
                if self.close_tab_dialog(ctx, id, tab, opened) {
                    self.close_dialog(ctx);
                    ctx.request_repaint();
                }
            }
            Subject::DeleteFiles(tab, deletion) => {
                let (tab, deletion) = (*tab, Arc::clone(deletion));
                if self.delete_files_dialog(ctx, id, tab, &deletion, opened) {
                    self.close_dialog(ctx);
                    ctx.request_repaint();
                }
            }
            Subject::Transfer(tab, transfer, question) => {
                let (tab, transfer, question) = (*tab, *transfer, Arc::clone(question));
                let answer = crate::screens::transfers::question(
                    ctx,
                    &self.theme,
                    id,
                    &question,
                    &mut dialog.text,
                    &mut dialog.checked,
                    opened,
                    now - dialog.opened_at < CLICK_DELAY,
                );
                if let Some(answer) = answer {
                    let focus = dialog.focus_before;
                    self.answer_transfer(tab, transfer, &question, answer, focus);
                    self.close_dialog(ctx);
                    ctx.request_repaint();
                }
            }
            Subject::Secret(tab, question) => {
                let tab = *tab;
                let Some(session) = self.tabs.get_mut(tab).map(|tab| &mut tab.session) else {
                    return;
                };
                let name = session.name();
                let prompt = secret::Prompt {
                    id,
                    field: secret_field(number),
                    name: &name,
                    question,
                    opened,
                };
                let choice = secret::show(
                    ctx,
                    &self.theme,
                    &prompt,
                    &mut dialog.text,
                    &mut dialog.checked,
                );
                if let Some(choice) = choice {
                    let answer = (choice == widgets::Choice::Agree(0)).then(|| {
                        let secret = SecretString::from(std::mem::take(&mut dialog.text));
                        (secret, dialog.checked)
                    });
                    let refused = answer.is_none();
                    session.answer_secret(&self.sessions, answer);
                    self.close_dialog(ctx);
                    if refused {
                        self.close_tab(tab);
                    }
                    ctx.request_repaint();
                }
            }
            Subject::Delete(host) => {
                let host = host.clone();
                if self.delete_dialog(ctx, id, &host, opened) {
                    self.close_dialog(ctx);
                    ctx.request_repaint();
                }
            }
            Subject::ForgetCommands(what) => {
                let what = what.clone();
                if self.forget_commands_dialog(ctx, id, &what, opened) {
                    self.close_dialog(ctx);
                    ctx.request_repaint();
                }
            }
            Subject::DeletePreset(preset) => {
                let preset = preset.clone();
                if self.delete_preset_dialog(ctx, id, &preset, opened) {
                    self.close_dialog(ctx);
                    ctx.request_repaint();
                }
            }
            Subject::HostKey(tab, question) => {
                let Some(session) = self.tabs.get_mut(*tab).map(|tab| &mut tab.session) else {
                    return;
                };
                let prompt = host_key::Prompt {
                    id,
                    host: &session.host,
                    port: session.port,
                    question,
                    own_file: &self.known_hosts_file,
                    opened,
                    ignore_clicks: now - dialog.opened_at < CLICK_DELAY,
                };
                let answer = host_key::show(ctx, &self.theme, &prompt, &mut dialog.checked);
                if let Some(answer) = answer {
                    session.decide(&self.sessions, answer);
                    self.dialog = None;
                    ctx.request_repaint();
                }
            }
            Subject::Forget(entry) => {
                let choice = trusted::confirm(ctx, &self.theme, id, entry, opened);
                if let Some(choice) = choice {
                    self.dialog = None;
                    if let Some(entry) = self.trusted.pending.take()
                        && choice == widgets::Choice::Agree(0)
                    {
                        self.forget(&entry);
                    }
                    ctx.request_repaint();
                }
            }
            Subject::Paste(tab) => {
                let Some(tab) = self.tabs.get_mut(*tab) else {
                    return;
                };
                let lines = tab.pending_paste.as_deref().map_or(0, line_count);
                let title = match lines {
                    1 => "Paste 1 line?".to_owned(),
                    _ => format!("Paste {lines} lines?"),
                };
                let choice = widgets::dialog(
                    ctx,
                    &self.theme,
                    widgets::Dialog {
                        id,
                        title: &title,
                        tone: widgets::Tone::Plain,
                        agree: &["Paste"],
                        opened,
                        ignore_clicks: false,
                    },
                    |ui| {
                        ui.label("Each line runs as soon as it is pasted.");
                    },
                    |_| true,
                );
                if let Some(choice) = choice {
                    // The dialog is only there while its tab is on screen, which
                    // is therefore where the text goes.
                    if let Some(text) = tab.pending_paste.take()
                        && choice == widgets::Choice::Agree(0)
                    {
                        self.send(|modes| Some(encode_paste(&text, modes)));
                    }
                    self.dialog = None;
                    self.focus_terminal = true;
                    ctx.request_repaint();
                }
            }
        }
    }

    fn read_trusted(&mut self) {
        self.trusted.set(self.known_hosts.entries());
    }

    /// Removes an entry from the list of trusted servers and reads it again.
    fn forget(&mut self, entry: &KnownEntry) {
        match self.known_hosts.remove(entry) {
            Ok(()) => self.read_trusted(),
            Err(KnownHostsError::Outdated) => {
                self.read_trusted();
                self.notify(
                    "The list of trusted servers has changed. Please try again.".to_owned(),
                );
            }
            Err(error) => self.notify(format!("{}.", errors::sentence(&error))),
        }
    }

    /// Forgets the dialog on screen, and what was typed in it.
    fn close_dialog(&mut self, ctx: &egui::Context) {
        if let Some(dialog) = self.dialog.take()
            && matches!(dialog.subject, Subject::Secret(..))
        {
            // Among other things the undo history, which holds earlier contents.
            ctx.data_mut(|data| {
                data.remove::<TextEditState>(secret_field(dialog.number));
            });
        }
    }

    fn apply(&mut self, ctx: &egui::Context, request: Request) {
        let notice = match request {
            Request::ChooseTheme(theme) => {
                let notice = self.preferences.choose_theme(theme);
                self.install_style(ctx);
                notice
            }
            Request::SetAnimations(animations) => {
                let notice = self.preferences.set_animations(animations);
                self.install_style(ctx);
                notice
            }
            Request::SetCommands(options) => {
                self.sessions.set_command_options(options);
                self.preferences.set_commands(options)
            }
            Request::ForgetCommands => {
                self.saved.forget = Some(saved::Forget::All);
                None
            }
            Request::ChoosePreset(id) => self.preferences.choose(id),
            Request::ReloadPresets => self.preferences.reload(),
            Request::Preset(request) => self.apply_preset(request),
            Request::Trusted(trusted::Request::Reload) => {
                self.read_trusted();
                None
            }
            Request::Trusted(trusted::Request::Remove(entry)) => {
                self.trusted.pending = Some(entry);
                None
            }
        };
        if let Some(notice) = notice {
            self.notify(notice);
        }
    }

    fn show_notices(&mut self, ui: &mut egui::Ui) {
        if self.notices.is_empty() {
            return;
        }
        let mut dismissed = None;
        // Above what scrolls, so that they are always in sight, but never so many
        // that nothing else is.
        egui::ScrollArea::vertical()
            .id_salt("notices")
            .max_height(ui.available_height() * NOTICES_PART)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                for (index, notice) in self.notices.iter().enumerate() {
                    if widgets::notice(ui, &self.theme, notice) {
                        dismissed = Some(index);
                    }
                    ui.add_space(self.theme.spacing.s);
                }
            });
        if let Some(index) = dismissed {
            self.notices.remove(index);
        }
    }
}

/// Whether holding the keys of `action` counts as pressing them once.
fn acts_once(action: Action) -> bool {
    matches!(
        action,
        Action::NewTab
            | Action::LocalTerminal
            | Action::CloseTab
            | Action::CommandPalette
            | Action::ShowFiles
    )
}

/// How many lines pasting `text` runs or starts.
fn line_count(text: &str) -> usize {
    let unified = text.replace("\r\n", "\n").replace('\r', "\n");
    unified
        .strip_suffix('\n')
        .unwrap_or(&unified)
        .split('\n')
        .count()
}

/// The theme for `choice`. If the operating system does not say what it uses, that
/// is the dark one.
fn wanted_theme<'a>(
    ctx: &egui::Context,
    choice: ThemeChoice,
    dark: &'a Theme,
    light: &'a Theme,
) -> &'a Theme {
    match choice {
        ThemeChoice::Dark => dark,
        ThemeChoice::Light => light,
        ThemeChoice::System => match ctx.system_theme() {
            Some(egui::Theme::Light) => light,
            Some(egui::Theme::Dark) | None => dark,
        },
    }
}

impl eframe::App for CairnApp {
    // The only place that hears about it while the window is minimized. Without an
    // answer here it closes.
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.logic_without_frame(ctx);
    }

    // Keys are handled here and not in `logic`, which also runs while the
    // window is hidden and would then see the last frame's input again.
    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        self.follow_theme(ui.ctx());
        widgets::follow_pointer(ui.ctx());
        let platform = self.preferences.platform();
        self.update_sessions();
        self.handle_input(ui.ctx());

        let whole = ui.max_rect();
        let sidebar = whole.with_max_x(whole.left() + self.theme.size.sidebar_width);
        let shadow = style::sidebar_shadow(&self.theme, sidebar);
        // For the space at its round corners.
        ui.painter().add(shadow.clone());
        egui::Panel::left("sidebar")
            .exact_size(self.theme.size.sidebar_width)
            .resizable(false)
            .show_separator_line(false)
            .frame(style::sidebar_frame(&self.theme))
            .show(ui, |ui| {
                let radius = style::round_right(self.theme.radius.l);
                widgets::round_spotlight(ui, &self.theme, sidebar, radius);
                self.sidebar(ui);
            });

        if !self.tabs.is_empty() {
            egui::Panel::top("tab-bar")
                .resizable(false)
                .show_separator_line(false)
                .frame(style::bar_frame(&self.theme))
                .show(ui, |ui| {
                    widgets::spotlight(ui, &self.theme, ui.clip_rect());
                    self.window_handle(ui, "tab-bar-handle", ui.clip_rect());
                    let buttons = window_frame::buttons_width(&self.theme, platform);
                    ui.set_max_width((ui.available_width() - buttons).max(0.0));
                    self.tab_bar(ui);
                });
        } else {
            // Room for the buttons of the window. It looks like the page below it.
            egui::Panel::top("window-handle")
                .exact_size(self.theme.size.control_height)
                .resizable(false)
                .show_separator_line(false)
                .frame(style::strip_frame(&self.theme))
                .show(ui, |ui| {
                    widgets::spotlight(ui, &self.theme, ui.clip_rect());
                    self.window_handle(ui, "empty-handle", ui.clip_rect());
                });
        }

        self.content_size = ui.available_size();
        self.files_rect = None;
        if let Screen::Tab(id) = self.screen
            && self.terminal_host().is_some()
        {
            egui::CentralPanel::default()
                .frame(style::strip_frame(&self.theme))
                .show(ui, |ui| self.terminal(ui, id));
        } else {
            egui::CentralPanel::default()
                .frame(style::content_frame(&self.theme))
                .show(ui, |ui| {
                    widgets::spotlight(ui, &self.theme, ui.clip_rect());
                    self.show_notices(ui);
                    if self.shows_form() {
                        // It scrolls by itself, so that its buttons stay in sight.
                        self.content(ui);
                        return;
                    }
                    egui::ScrollArea::vertical()
                        // Each screen keeps its own scroll position.
                        .id_salt(self.screen)
                        .auto_shrink(false)
                        .show(ui, |ui| self.content(ui));
                });
        }
        // Over everything next to the sidebar, which looks as if it goes on below it.
        ui.painter_at(whole.with_min_x(sidebar.right())).add(shadow);
        if let Some(id) = self.focus_later.take() {
            ui.memory_mut(|memory| memory.request_focus(id));
        }
        self.drop_files(ui.ctx());
        self.dialogs(ui.ctx());
        self.update_picker(ui.ctx(), frame);
        self.update_transfer_picker(ui.ctx(), frame);
        if self.dialog.is_some() {
            let whole = ui.ctx().content_rect();
            let height = self.theme.size.control_height;
            let width = whole.width() - window_frame::buttons_width(&self.theme, platform);
            let bar = egui::Rect::from_min_size(whole.min, egui::vec2(width, height));
            window_frame::handle_above_dialog(ui.ctx(), bar);
        }
        window_frame::buttons(ui.ctx(), &self.theme, platform);
        window_frame::resize_cursor(ui.ctx(), platform);
    }

    fn raw_input_hook(&mut self, ctx: &egui::Context, raw: &mut egui::RawInput) {
        window_frame::resize(ctx, raw, self.preferences.platform());
    }

    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        style::color(self.theme.color.surface.base).to_normalized_gamma_f32()
    }
}

/// Which widget, as far as key presses care, has the keyboard focus.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Focus {
    Dialog,
    KeyTester,
    TextField,
    Terminal,
    /// In the files panel.
    Files,
    Elsewhere,
}

/// Where a key press goes.
#[derive(Debug, PartialEq)]
enum Route {
    /// Left in the input for egui.
    Widgets,
    /// A standard clipboard key in a text field.
    Clipboard(egui::ViewportCommand),
    /// Recorded by the key tester, without acting on it.
    Test(KeyChord),
    /// An action of the app.
    Dispatch(Action),
    /// Passed through to the shell.
    Shell(KeyChord),
}

fn route(
    key: egui::Key,
    modifiers: egui::Modifiers,
    focus: Focus,
    keymap: &Keymap,
    platform: Platform,
    context: KeyContext,
) -> Route {
    if focus == Focus::TextField
        && let Some(command) = text_field_command(key, modifiers, platform)
    {
        return Route::Clipboard(command);
    }
    let Some(chord) = chord_from_egui(key, modifiers) else {
        return Route::Widgets;
    };
    if focus == Focus::KeyTester {
        return if moves_focus(key, modifiers) {
            Route::Widgets
        } else {
            Route::Test(chord)
        };
    }
    match keymap.resolve(chord, context) {
        Resolution::Action(action) => Route::Dispatch(action),
        Resolution::PassThrough if focus == Focus::Terminal => Route::Shell(chord),
        Resolution::PassThrough => Route::Widgets,
    }
}

#[cfg(test)]
mod tests;
