//! The question for the password or passphrase of a saved host.
//!
//! The text is held by the caller, which also wipes it. None of this can be
//! printed.

use cairn_core::secrets::SecretKind;
use cairn_core::session::{AskReason, SecretQuestion};
use cairn_core::theme::Theme;
use eframe::egui::{self, Id, Key, RichText, TextEdit, Ui, widgets::Label};

use crate::errors::describe;
use crate::widgets::{self, Choice, Dialog, Tone};

/// One question, as it is on screen.
pub struct Prompt<'a> {
    pub id: Id,
    pub field: Id,
    /// `user@host` of the session that asks.
    pub name: &'a str,
    pub question: &'a SecretQuestion,
    /// See [`Dialog::opened`].
    pub opened: bool,
}

/// Shows the question. Returns [`Choice::Agree`] when the user wants to log in
/// with `text`.
pub fn show(
    ctx: &egui::Context,
    theme: &Theme,
    prompt: &Prompt<'_>,
    text: &mut String,
    save: &mut bool,
) -> Option<Choice> {
    let question = prompt.question;
    let (title, label, rejected) = match question.kind() {
        SecretKind::Password => (
            format!("Password for {}", prompt.name),
            "Password",
            "That password was not accepted.",
        ),
        SecretKind::Passphrase => (
            "Passphrase for the key".to_owned(),
            "Passphrase",
            "That passphrase does not fit the key.",
        ),
    };
    let dialog = Dialog {
        id: prompt.id,
        title: &title,
        tone: Tone::Plain,
        agree: &["Log in"],
        opened: prompt.opened,
        ignore_clicks: false,
    };
    let mut entered = false;
    let choice = widgets::dialog_with_field(
        ctx,
        theme,
        dialog,
        prompt.field,
        |ui| {
            if let Some(path) = question.key_file() {
                paragraph(ui, &format!("The key {} is protected.", path.display()));
            }
            if *question.reason() == AskReason::Rejected {
                let color = ui.visuals().error_fg_color;
                ui.add(Label::new(RichText::new(rejected).color(color)).wrap());
            }
        },
        |ui| {
            let label = ui.label(label);
            let edit = TextEdit::singleline(text)
                .id(prompt.field)
                .password(true)
                .desired_width(f32::INFINITY)
                .align(egui::Align2::LEFT_CENTER);
            let response = ui.add(edit).labelled_by(label.id);
            entered = response.lost_focus()
                && ui.input(|input| input.key_pressed(Key::Enter))
                && !text.is_empty();
            match question.unavailable() {
                Some(reason) => {
                    let reason = describe(reason);
                    let reason = reason.trim_end_matches('.');
                    widgets::secondary(ui, theme, &format!("It cannot be saved: {reason}."));
                }
                None => {
                    widgets::checkbox(ui, theme, save, "Save in the keychain");
                }
            }
            ui.add_space(theme.spacing.s);
            !text.is_empty()
        },
    );
    if entered {
        return Some(Choice::Agree(0));
    }
    choice
}

fn paragraph(ui: &mut Ui, text: &str) {
    ui.add(Label::new(text).wrap());
}
