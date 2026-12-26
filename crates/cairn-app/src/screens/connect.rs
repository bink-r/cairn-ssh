//! Connecting: the form and the progress.
//!
//! The form holds passwords as plain text while they are typed, so none of the
//! types here can be printed.

use cairn_core::ssh::{ConnectRequest, Credentials, SecretString};
use cairn_core::theme::Theme;
use eframe::egui::{
    self, Align2, Id, Key, RichText, TextEdit, Ui, text_edit::TextEditState, widgets::Label,
};

use crate::errors::sentence;
use crate::icon::Icon;
use crate::widgets;

/// How to log in.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum Method {
    #[default]
    Password,
    PrivateKey,
}

/// What the user has typed.
pub struct ConnectForm {
    host: String,
    port: String,
    user: String,
    method: Method,
    password: String,
    key_file: String,
    passphrase: String,
    /// Why the last attempt did not work.
    pub error: Option<String>,
}

impl Default for ConnectForm {
    fn default() -> Self {
        Self {
            host: String::new(),
            port: "22".to_owned(),
            user: String::new(),
            method: Method::default(),
            password: String::new(),
            key_file: String::new(),
            passphrase: String::new(),
            error: None,
        }
    }
}

fn password_id() -> Id {
    Id::unique("connect-password")
}

fn passphrase_id() -> Id {
    Id::unique("connect-passphrase")
}

impl ConnectForm {
    /// Turns the form into a request. On success the secrets move into it and
    /// nothing of them stays in the form or in egui's memory.
    fn submit(&mut self, ctx: &egui::Context) -> Option<ConnectRequest> {
        // Not a number is reported like any other port that cannot be used.
        let port = self.port.trim().parse().unwrap_or(0);
        // "Copy as path" on Windows puts quotes around the path.
        let key_file = self.key_file.trim().trim_matches('"');
        let credentials = |password: String, passphrase: String| match self.method {
            Method::Password => Credentials::Password(SecretString::from(password)),
            Method::PrivateKey => Credentials::PrivateKey {
                path: key_file.into(),
                passphrase: (!passphrase.is_empty()).then(|| SecretString::from(passphrase)),
            },
        };
        let request = |credentials| ConnectRequest::new(&self.host, port, &self.user, credentials);

        // Checked without the secrets first: they are moved only when the
        // request is going to be accepted.
        if let Err(error) = request(credentials(String::new(), String::new())) {
            self.error = Some(format!("{}.", sentence(&error)));
            return None;
        }
        let secrets = credentials(
            std::mem::take(&mut self.password),
            std::mem::take(&mut self.passphrase),
        );
        let request = request(secrets).ok();
        // The one that was not used.
        self.forget_secrets(ctx);
        self.error = None;
        request
    }

    /// Wipes the password and passphrase, also from egui's memory.
    pub fn forget_secrets(&mut self, ctx: &egui::Context) {
        self.password.clear();
        self.passphrase.clear();
        // Among other things the undo history, which holds earlier contents.
        ctx.data_mut(|data| {
            data.remove::<TextEditState>(password_id());
            data.remove::<TextEditState>(passphrase_id());
        });
    }

    /// A copy that holds no password or passphrase.
    pub fn without_secrets(&self) -> Self {
        Self {
            host: self.host.clone(),
            port: self.port.clone(),
            user: self.user.clone(),
            method: self.method,
            key_file: self.key_file.clone(),
            ..Self::default()
        }
    }

    /// Whether a password or passphrase is still held.
    #[cfg(test)]
    pub fn holds_secrets(&self) -> bool {
        !self.password.is_empty() || !self.passphrase.is_empty()
    }
}

/// A labelled text field. Returns whether Enter was pressed in it.
pub(super) fn field(ui: &mut Ui, label: &str, edit: TextEdit<'_>) -> bool {
    let label = ui.label(label);
    let edit = edit.align(Align2::LEFT_CENTER);
    let response = ui.add(edit).labelled_by(label.id);
    // Keeps a label closer to its own field than to the one above it.
    ui.add_space(ui.spacing().item_spacing.y);
    response.lost_focus() && ui.input(|input| input.key_pressed(Key::Enter))
}

/// Something the user asked for on the form.
pub enum Request {
    Connect(Box<ConnectRequest>),
    /// Back to the saved hosts.
    Back,
}

/// Shows the form and returns what the user asked for.
pub fn show(ui: &mut Ui, theme: &Theme, form: &mut ConnectForm) -> Option<Request> {
    widgets::title(ui, "Hosts");
    ui.add_space(theme.spacing.m);
    let back = widgets::button(ui, theme, Icon::Back, "Back").clicked();
    ui.add_space(theme.spacing.s);
    widgets::heading(ui, "Connect");

    if let Some(error) = &form.error {
        let color = ui.visuals().error_fg_color;
        widgets::message_label(ui, theme, RichText::new(error).color(color));
    }

    let width = theme.size.content_max_width / 2.0;
    let port_width = theme.size.control_height * 3.0;
    let text = |value| TextEdit::singleline(value).desired_width(width);

    let mut submitted = field(ui, "Host", text(&mut form.host));
    submitted |= field(
        ui,
        "Port",
        TextEdit::singleline(&mut form.port).desired_width(port_width),
    );
    submitted |= field(ui, "User name", text(&mut form.user));

    ui.horizontal(|ui| {
        ui.label("Log in with");
        widgets::radio(ui, theme, &mut form.method, Method::Password, "Password");
        widgets::radio(
            ui,
            theme,
            &mut form.method,
            Method::PrivateKey,
            "Private key",
        );
    });
    match form.method {
        Method::Password => {
            let edit = text(&mut form.password).password(true).id(password_id());
            submitted |= field(ui, "Password", edit);
        }
        Method::PrivateKey => {
            submitted |= field(ui, "Key file", text(&mut form.key_file));
            let edit = text(&mut form.passphrase)
                .password(true)
                .id(passphrase_id());
            submitted |= field(ui, "Passphrase", edit);
            widgets::secondary(ui, theme, "Only if the key has one.");
        }
    }

    ui.add_space(theme.spacing.s);
    submitted |= widgets::button(ui, theme, Icon::Connect, "Connect").clicked();
    if back {
        return Some(Request::Back);
    }
    let request = submitted.then(|| form.submit(ui.ctx())).flatten();
    request.map(|request| Request::Connect(Box::new(request)))
}

/// Shows that something is going on with the server called `name`. Returns
/// whether the user cancelled.
pub fn progress(ui: &mut Ui, theme: &Theme, name: &str, what: &str) -> bool {
    widgets::title(ui, name);
    ui.add_space(theme.spacing.m);
    ui.add(Label::new(what).wrap());
    widgets::button(ui, theme, None, "Cancel").clicked()
}

/// What the user can do about a connection that did not work.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Remedy {
    TryAgain,
    EditHost,
    BackToForm,
    Close,
}

impl Remedy {
    fn icon(self) -> Icon {
        match self {
            Remedy::TryAgain => Icon::Reload,
            Remedy::EditHost => Icon::Rename,
            Remedy::BackToForm => Icon::Back,
            Remedy::Close => Icon::Close,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Remedy::TryAgain => "Try again",
            Remedy::EditHost => "Edit host",
            Remedy::BackToForm => "Back to the form",
            Remedy::Close => "Close",
        }
    }
}

/// Shows why there is no session with the server called `name`. Returns what the
/// user chose out of `remedies`.
pub fn failed(
    ui: &mut Ui,
    theme: &Theme,
    name: &str,
    reason: &str,
    remedies: &[Remedy],
) -> Option<Remedy> {
    widgets::title(ui, name);
    ui.add_space(theme.spacing.m);
    let color = ui.visuals().error_fg_color;
    widgets::message_label(ui, theme, RichText::new(reason).color(color));
    ui.add_space(theme.spacing.s);
    ui.horizontal_wrapped(|ui| {
        let mut chosen = None;
        for &remedy in remedies {
            if widgets::button(ui, theme, remedy.icon(), remedy.label()).clicked() {
                chosen = Some(remedy);
            }
        }
        chosen
    })
    .inner
}
