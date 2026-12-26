//! The host key question: is this the right server, or has its key changed?
//!
//! Core decides which answers there are. These dialogs only show the question
//! and return what the user did.

use std::path::Path;

use cairn_core::known_hosts::{Gap, KnownHostsError};
use cairn_core::session::{HostKeyQuestion, Trust};
use cairn_core::ssh::HostKey;
use cairn_core::theme::Theme;
use eframe::egui::{self, Id, RichText, Ui, widgets::Label};

use crate::errors::sentence;
use crate::icon::Icon;
use crate::session::Answer;
use crate::widgets::{self, Choice, Dialog, Tone};

/// One question, as it is on screen.
pub struct Prompt<'a> {
    pub id: Id,
    pub host: &'a str,
    pub port: u16,
    pub question: &'a HostKeyQuestion,
    /// Cairn's own list of trusted servers.
    pub own_file: &'a Path,
    /// See [`Dialog::opened`].
    pub opened: bool,
    /// See [`Dialog::ignore_clicks`].
    pub ignore_clicks: bool,
}

/// Shows the question and returns the answer, if one was given. `checked` is
/// the box that a changed key needs before it can be saved.
pub fn show(
    ctx: &egui::Context,
    theme: &Theme,
    prompt: &Prompt<'_>,
    checked: &mut bool,
) -> Option<Answer> {
    let question = prompt.question;
    let changed = question.doubt().is_change();
    let openssh_only = changed
        && question
            .doubt()
            .saved()
            .iter()
            .all(|saved| saved.path() != prompt.own_file);

    let offered: &[(&str, Trust)] = if !changed {
        &[
            ("Connect once", Trust::Once),
            ("Save and connect", Trust::Save),
        ]
    } else if openssh_only {
        &[("Save new key and connect", Trust::Save)]
    } else {
        &[("Replace key and connect", Trust::Save)]
    };
    let (labels, trusts): (Vec<&str>, Vec<Trust>) = offered
        .iter()
        .copied()
        .filter(|(_, trust)| question.allows(*trust))
        .unzip();
    // A changed key can only be saved after the box is ticked.
    let needs_check = changed && !labels.is_empty();

    let dialog = Dialog {
        id: prompt.id,
        title: if changed {
            "The key of this server has changed"
        } else {
            "Is this the right server?"
        },
        tone: if changed { Tone::Danger } else { Tone::Plain },
        agree: &labels,
        opened: prompt.opened,
        ignore_clicks: prompt.ignore_clicks,
    };
    let choice = widgets::dialog(
        ctx,
        theme,
        dialog,
        |ui| {
            if let Some(problem) = question.problem() {
                let color = ui.visuals().error_fg_color;
                let text = RichText::new(problem_text(problem)).color(color);
                widgets::message_label(ui, theme, text);
                ui.add_space(theme.spacing.s);
            }
            if changed {
                changed_body(ui, theme, prompt, openssh_only);
                if !needs_check {
                    new_key(ui, theme, question.key());
                }
            } else {
                unknown_body(ui, theme, prompt);
            }
        },
        |ui| {
            if !needs_check {
                return true;
            }
            // Next to the box, where it cannot be scrolled out of sight: this is
            // what the user says to have checked.
            new_key(ui, theme, question.key());
            widgets::checkbox(ui, theme, checked, "I have checked the new fingerprint");
            *checked
        },
    )?;
    match choice {
        Choice::Cancel => Some(Answer::Cancel),
        Choice::Agree(index) => trusts.get(index).copied().map(Answer::Trust),
    }
}

fn unknown_body(ui: &mut Ui, theme: &Theme, prompt: &Prompt<'_>) {
    paragraph(
        ui,
        "Compare this fingerprint with one you got from the server's administrator. If they \
         differ, someone may be intercepting the connection.",
    );
    gaps(ui, prompt.question.doubt().gaps());
    ui.add_space(theme.spacing.s);
    server(ui, prompt);
    key(ui, prompt.question.key());
    copy_button(ui, theme, prompt.question.key());
    ui.add_space(theme.spacing.s);
    widgets::secondary(
        ui,
        theme,
        "Save the key if you trust this server. Cairn then connects without asking, and warns \
         you if the key ever changes.",
    );
}

fn changed_body(ui: &mut Ui, theme: &Theme, prompt: &Prompt<'_>, openssh_only: bool) {
    let doubt = prompt.question.doubt();
    paragraph(
        ui,
        "Someone may be intercepting the connection. It can also mean that the server was \
         reinstalled or got a new key. Ask the server's administrator before you continue.",
    );
    // Says why there is no button to agree, so it comes before the details.
    for saved in doubt.saved().iter().filter(|saved| saved.is_by_pattern()) {
        paragraph(
            ui,
            &format!(
                "The saved key applies to a pattern of names. Edit line {} of {} to change it.",
                saved.line(),
                saved.path().display()
            ),
        );
    }
    if openssh_only {
        widgets::secondary(
            ui,
            theme,
            "Cairn keeps the new key in its own list and does not change OpenSSH's file.",
        );
    }
    gaps(ui, doubt.gaps());
    ui.add_space(theme.spacing.s);
    server(ui, prompt);

    ui.add_space(theme.spacing.s);
    widgets::heading(
        ui,
        if doubt.saved().len() == 1 {
            "Saved key"
        } else {
            "Saved keys"
        },
    );
    for saved in doubt.saved() {
        key(ui, saved.key());
        let place = format!("line {} of {}", saved.line(), saved.path().display());
        widgets::secondary(ui, theme, &place);
        ui.add_space(theme.spacing.s);
    }
}

/// The presented key, in as little height as possible.
fn new_key(ui: &mut Ui, theme: &Theme, key: &HostKey) {
    widgets::heading(ui, "New key");
    paragraph(ui, &format!("Key type: {}", key.algorithm()));
    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new(key.fingerprint()).monospace());
        copy_button(ui, theme, key);
    });
}

fn paragraph(ui: &mut Ui, text: &str) {
    ui.add(Label::new(text).wrap());
}

fn server(ui: &mut Ui, prompt: &Prompt<'_>) {
    paragraph(ui, &format!("Host: {}, port {}", prompt.host, prompt.port));
}

fn key(ui: &mut Ui, key: &HostKey) {
    paragraph(ui, &format!("Key type: {}", key.algorithm()));
    ui.add(Label::new(RichText::new(key.fingerprint()).monospace()).wrap());
}

fn copy_button(ui: &mut Ui, theme: &Theme, key: &HostKey) {
    let button = widgets::button(ui, theme, Icon::Copy, "Copy fingerprint");
    if button.gained_focus() {
        button.scroll_to_me(None);
    }
    if button.clicked() {
        ui.ctx().copy_text(key.fingerprint().to_owned());
    }
}

/// A warning for each thing that could not be read.
fn gaps(ui: &mut Ui, gaps: &[Gap]) {
    for gap in gaps {
        let text = match gap {
            Gap::Lines { path, count: 1 } => {
                format!("1 line of {} could not be read.", path.display())
            }
            Gap::Lines { path, count } => {
                format!("{count} lines of {} could not be read.", path.display())
            }
            Gap::File { path, reason } => format!(
                "{} could not be read: {}.",
                path.display(),
                reason.trim_end_matches('.')
            ),
        };
        let color = ui.visuals().warn_fg_color;
        ui.add(Label::new(RichText::new(text).color(color)).wrap());
    }
}

fn problem_text(problem: &KnownHostsError) -> String {
    match problem {
        KnownHostsError::Outdated => {
            "The list of trusted servers has just changed. Please check again.".to_owned()
        }
        error => format!(
            "The key was not saved: {}.",
            sentence(error).trim_end_matches('.')
        ),
    }
}
