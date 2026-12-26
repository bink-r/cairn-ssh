//! The form for a new or changed saved host. It holds no secret: passwords are
//! asked for when connecting.

use cairn_core::hosts::{HostDetails, HostId, HostLogin, HostProfile};
use cairn_core::secrets::SecretStatus;
use cairn_core::theme::Theme;
use eframe::egui::{self, Align2, Key, RichText, TextEdit, Ui};

use super::connect::{Method, field};
use super::hosts::address;
use crate::errors::sentence;
use crate::icon::Icon;
use crate::widgets;

/// What the user has typed.
pub struct HostForm {
    /// Tells this form from any other, so that a late file choice does not go
    /// into the wrong one.
    pub number: u64,
    /// The host being changed, or `None` for a new one.
    pub editing: Option<HostId>,
    name: String,
    host: String,
    port: String,
    user: String,
    method: Method,
    pub key_file: String,
    /// Why the last attempt to save did not work.
    pub error: Option<String>,
}

/// Something the user asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Request {
    Save,
    SaveAndConnect,
    Cancel,
    /// Choose the key file.
    Browse,
    /// Delete the saved secret.
    Forget,
}

impl HostForm {
    pub fn new(number: u64) -> Self {
        Self {
            number,
            editing: None,
            name: String::new(),
            host: String::new(),
            port: "22".to_owned(),
            user: String::new(),
            method: Method::default(),
            key_file: String::new(),
            error: None,
        }
    }

    pub fn edit(number: u64, profile: &HostProfile) -> Self {
        let details = profile.details();
        Self {
            number,
            editing: Some(profile.id().clone()),
            name: details.name().unwrap_or_default().to_owned(),
            host: details.host().to_owned(),
            port: details.port().to_string(),
            user: details.user().to_owned(),
            method: match details.login() {
                HostLogin::Password => Method::Password,
                HostLogin::Key { .. } => Method::PrivateKey,
            },
            key_file: details
                .key_file()
                .map(|path| path.display().to_string())
                .unwrap_or_default(),
            error: None,
        }
    }

    /// The port as typed. Not a number is reported like any other port that
    /// cannot be used.
    fn port(&self) -> u16 {
        self.port.trim().parse().unwrap_or(0)
    }

    /// The checked details, or what is wrong as a sentence.
    pub fn details(&self) -> Result<HostDetails, String> {
        let login = match self.method {
            Method::Password => HostLogin::Password,
            // "Copy as path" on Windows puts quotes around the path.
            Method::PrivateKey => HostLogin::Key {
                path: self.key_file.trim().trim_matches('"').into(),
            },
        };
        HostDetails::new(&self.name, &self.host, self.port(), &self.user, login)
            .map_err(|error| format!("{}.", sentence(&error)))
    }

    /// Whether the address or user differ, to which a saved secret belongs.
    fn moves_away_from(&self, saved: &HostDetails) -> bool {
        let host = self.host.trim();
        let host = host
            .strip_prefix('[')
            .and_then(|rest| rest.strip_suffix(']'))
            .unwrap_or(host);
        !host.eq_ignore_ascii_case(saved.host())
            || self.port() != saved.port()
            || self.user != saved.user()
    }
}

/// What is saved for the host being changed.
pub struct Saved<'a> {
    pub details: &'a HostDetails,
    pub secret: SecretStatus,
}

/// Shows the form. `saved` is given when a host is changed; `picking` while the
/// file picker is open.
pub fn show(
    ui: &mut Ui,
    theme: &Theme,
    form: &mut HostForm,
    saved: Option<&Saved<'_>>,
    picking: bool,
) -> Option<Request> {
    // The buttons below what scrolls, so that they are always in sight.
    let footer = theme.size.control_height + theme.spacing.s + ui.spacing().item_spacing.y * 2.0;
    let asked = egui::ScrollArea::vertical()
        .id_salt(("host-form", form.number))
        .max_height((ui.available_height() - footer).max(theme.size.control_height))
        .auto_shrink([false, true])
        .show(ui, |ui| fields(ui, theme, form, saved, picking))
        .inner;
    let mut request = None;
    ui.add_space(theme.spacing.s);
    ui.horizontal_wrapped(|ui| {
        if widgets::accent_button(ui, theme, None, "Save").clicked() {
            request = Some(Request::Save);
        }
        if form.editing.is_none()
            && widgets::button(ui, theme, Icon::Connect, "Save and connect").clicked()
        {
            request = Some(Request::SaveAndConnect);
        }
        if widgets::button(ui, theme, None, "Cancel").clicked() {
            request = Some(Request::Cancel);
        }
    });
    request.or(asked)
}

/// Everything above the buttons.
fn fields(
    ui: &mut Ui,
    theme: &Theme,
    form: &mut HostForm,
    saved: Option<&Saved<'_>>,
    picking: bool,
) -> Option<Request> {
    widgets::title(ui, "Hosts");
    ui.add_space(theme.spacing.m);
    widgets::heading(
        ui,
        if form.editing.is_some() {
            "Edit host"
        } else {
            "New host"
        },
    );
    if let Some(error) = &form.error {
        let color = ui.visuals().error_fg_color;
        widgets::message_label(ui, theme, RichText::new(error).color(color));
    }

    let mut request = None;
    let width = theme.size.content_max_width / 2.0;
    let port_width = theme.size.control_height * 3.0;
    let text = |value| TextEdit::singleline(value).desired_width(width);

    let user = form.user.trim();
    let host = form.host.trim();
    let hint = if user.is_empty() || host.is_empty() {
        "user@host".to_owned()
    } else {
        format!("{user}@{host}")
    };
    let mut submitted = field(ui, "Name (optional)", text(&mut form.name).hint_text(hint));
    submitted |= field(ui, "Host", text(&mut form.host));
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
    if form.method == Method::PrivateKey {
        let label = ui.label("Key file");
        ui.horizontal(|ui| {
            let edit = text(&mut form.key_file).align(Align2::LEFT_CENTER);
            let response = ui.add(edit).labelled_by(label.id);
            submitted |= response.lost_focus() && ui.input(|input| input.key_pressed(Key::Enter));
            if widgets::button_if(ui, theme, !picking, Icon::Folder, "Choose file").clicked() {
                request = Some(Request::Browse);
            }
        });
        ui.add_space(ui.spacing().item_spacing.y);
    }

    match saved {
        None => {
            let note = match form.method {
                Method::Password => {
                    "Cairn asks for the password when you connect, and can save it in the keychain."
                }
                Method::PrivateKey => {
                    "If the key has a passphrase, Cairn asks for it when you connect, and can \
                     save it in the keychain."
                }
            };
            widgets::secondary(ui, theme, note);
        }
        Some(saved) => {
            if secret_state(ui, theme, form, saved) {
                request = Some(Request::Forget);
            }
        }
    }

    request.or(submitted.then_some(Request::Save))
}

/// What the keychain holds for the host as saved. Returns whether the user asked
/// to delete it.
fn secret_state(ui: &mut Ui, theme: &Theme, form: &HostForm, saved: &Saved<'_>) -> bool {
    let (what, title) = match saved.details.login() {
        HostLogin::Password => ("password", "Password"),
        HostLogin::Key { .. } => ("passphrase", "Passphrase"),
    };
    let mut forget = false;
    match &saved.secret {
        SecretStatus::Checking => {
            widgets::secondary(ui, theme, "Looking in the keychain\u{2026}");
        }
        SecretStatus::Saved => {
            ui.horizontal_wrapped(|ui| {
                ui.label(format!("{title} saved in the keychain."));
                forget = widgets::button(ui, theme, Icon::Delete, "Forget").clicked();
            });
            if form.moves_away_from(saved.details) {
                let text = format!(
                    "Saving forgets the saved {what}, because it belongs to {}.",
                    address(saved.details)
                );
                let color = ui.visuals().warn_fg_color;
                widgets::message_label(ui, theme, RichText::new(text).color(color));
            }
        }
        SecretStatus::Missing => {
            widgets::secondary(ui, theme, &format!("No {what} saved."));
        }
        SecretStatus::Failed(error) => {
            let color = ui.visuals().warn_fg_color;
            let text = format!("{}.", sentence(error));
            widgets::message_label(ui, theme, RichText::new(text).color(color));
        }
    }
    forget
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_change_of_address_or_user_moves_away() {
        let details = HostDetails::new("", "a.example", 22, "me", HostLogin::Password).unwrap();
        let mut form = HostForm::new(1);
        for (host, port, user, moves) in [
            (" A.Example ", "22", "me", false),
            ("[a.example]", " 22", "me", false),
            ("b.example", "22", "me", true),
            ("a.example", "23", "me", true),
            ("a.example", "22", "Me", true),
        ] {
            (form.host, form.port, form.user) = (host.into(), port.into(), user.into());
            assert_eq!(
                form.moves_away_from(&details),
                moves,
                "{host} {port} {user}"
            );
        }
    }
}
