//! The list of transfers below the files, and the questions that a transfer asks.
//! Nothing is changed here; what the user asks for is returned.

use std::collections::HashSet;
use std::time::{Duration, SystemTime};

use cairn_core::sftp::{
    Answer, Direction, LocalName, Question, Transfer, TransferId, TransferState,
};
use cairn_core::theme::Theme;
use eframe::egui::{
    self, Align, CornerRadius, Id, Key, Layout, Rect, RichText, Role, Sense, Shape, Stroke,
    TextEdit, Ui, WidgetInfo, pos2, vec2,
};

use super::files::{size_text, time_text};
use crate::errors::sentence;
use crate::style;
use crate::widgets::{self, Choice, Dialog, Tone};

/// Something the user asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Request {
    Cancel(TransferId),
    /// Forget the transfers that are over.
    Clear,
}

/// Shows the list in what is left of `ui`. Returns what the user asked for, and
/// the height that all of it would take.
pub fn show(
    ui: &mut Ui,
    theme: &Theme,
    transfers: &[Transfer],
    unfolded: &mut HashSet<TransferId>,
) -> (Vec<Request>, f32) {
    let mut requests = Vec::new();
    let mut height = 0.0;
    ui.with_layout(Layout::right_to_left(Align::Min), |ui| {
        // Next to the list, so that it takes no line of its own.
        if transfers.iter().any(|transfer| transfer.state.is_over()) {
            let button = widgets::button(ui, theme, None, "Clear");
            height = button.rect.height();
            if button.clicked() {
                requests.push(Request::Clear);
            }
        }
        ui.with_layout(Layout::top_down(Align::Min), |ui| {
            let output = egui::ScrollArea::vertical()
                .id_salt("transfers")
                .auto_shrink(false)
                .show(ui, |ui| {
                    for transfer in in_order(transfers) {
                        ui.push_id(transfer.id, |ui| {
                            one(ui, theme, transfer, unfolded, &mut requests);
                        });
                    }
                });
            height = height.max(output.content_size.y.ceil());
        });
    });
    (requests, height)
}

/// What is still to be done comes first, in the order in which it is done, and
/// then what is over, the latest first.
fn in_order(transfers: &[Transfer]) -> impl Iterator<Item = &Transfer> {
    let is_over = |transfer: &&Transfer| transfer.state.is_over();
    let active = transfers.iter().filter(move |transfer| !is_over(transfer));
    active.chain(transfers.iter().rev().filter(is_over))
}

/// A state that fits on the line of the name.
fn short_state(state: &TransferState) -> Option<&'static str> {
    match state {
        TransferState::Waiting => Some("Waiting"),
        TransferState::Preparing => Some("Preparing\u{2026}"),
        TransferState::Done => Some("Done"),
        TransferState::Canceled => Some("Canceled"),
        TransferState::Running | TransferState::Asking(_) | TransferState::Failed(_) => None,
    }
}

fn one(
    ui: &mut Ui,
    theme: &Theme,
    transfer: &Transfer,
    unfolded: &mut HashSet<TransferId>,
    requests: &mut Vec<Request>,
) {
    let over = transfer.state.is_over();
    ui.horizontal(|ui| {
        arrow(ui, theme, transfer.direction);
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if !over {
                let button = widgets::button(ui, theme, None, "Cancel");
                let label = format!("Cancel {}", transfer.name);
                ui.ctx()
                    .accesskit_node_builder(button.id, |node| node.set_label(label));
                if button.clicked() {
                    requests.push(Request::Cancel(transfer.id));
                }
            }
            if let Some(state) = short_state(&transfer.state) {
                widgets::secondary(ui, theme, state);
            }
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                ui.add(egui::Label::new(&transfer.name).truncate())
                    .on_hover_text(&transfer.name);
            });
        });
    });
    match &transfer.state {
        TransferState::Running => {
            progress_bar(ui, theme, transfer);
            widgets::secondary(ui, theme, &progress_text(transfer));
        }
        TransferState::Asking(_) => {
            progress_bar(ui, theme, transfer);
            widgets::secondary(ui, theme, "Needs an answer");
        }
        TransferState::Failed(error) => {
            let color = ui.visuals().error_fg_color;
            let text = format!("{}.", sentence(&**error));
            ui.add(egui::Label::new(RichText::new(text).color(color)).wrap());
        }
        // Next to the name.
        TransferState::Waiting
        | TransferState::Preparing
        | TransferState::Done
        | TransferState::Canceled => {}
    }
    notes(ui, theme, transfer, unfolded);
    // What is one line needs nothing to keep it apart from the next.
    if short_state(&transfer.state).is_none() {
        ui.add_space(theme.spacing.xs);
    }
}

fn notes(ui: &mut Ui, theme: &Theme, transfer: &Transfer, unfolded: &mut HashSet<TransferId>) {
    let count = transfer.notes.len() + transfer.more_notes;
    if count == 0 {
        return;
    }
    let text = match count {
        1 => "1 note".to_owned(),
        count => format!("{count} notes"),
    };
    let mut open = unfolded.contains(&transfer.id);
    if ui.toggle_value(&mut open, text).changed() {
        if open {
            unfolded.insert(transfer.id);
        } else {
            unfolded.remove(&transfer.id);
        }
        ui.ctx().request_repaint();
    }
    if !open {
        return;
    }
    for note in &transfer.notes {
        widgets::secondary(ui, theme, &note.to_string());
    }
    if transfer.more_notes > 0 {
        widgets::secondary(ui, theme, &format!("and {} more", transfer.more_notes));
    }
}

/// An arrow up for an upload, down for a download.
fn arrow(ui: &mut Ui, theme: &Theme, direction: Direction) {
    let side = theme.spacing.m;
    let (rect, response) = ui.allocate_exact_size(vec2(side, side), Sense::hover());
    let (label, sign) = match direction {
        Direction::Upload => ("Uploading", -1.0),
        Direction::Download => ("Downloading", 1.0),
    };
    response.widget_info(|| WidgetInfo::labeled(Role::Image, ui.is_enabled(), label));
    let color = style::color(theme.color.text.secondary);
    let stroke = Stroke::new(theme.size.focus_ring * 0.75, color);
    let half = vec2(0.0, side / 2.0 * sign);
    let tip = rect.center() + half;
    ui.painter()
        .line_segment([rect.center() - half, tip], stroke);
    ui.painter().add(Shape::line(
        vec![
            tip + vec2(-side / 3.0, -side / 3.0 * sign),
            tip,
            tip + vec2(side / 3.0, -side / 3.0 * sign),
        ],
        stroke,
    ));
}

/// How far a transfer is, from 0 to 1.
fn fraction(transfer: &Transfer) -> f32 {
    let (done, all) = if transfer.bytes > 0 {
        (transfer.bytes_done as f64, transfer.bytes as f64)
    } else {
        (transfer.files_done as f64, transfer.files as f64)
    };
    if all > 0.0 {
        (done / all).min(1.0) as f32
    } else {
        0.0
    }
}

fn progress_bar(ui: &mut Ui, theme: &Theme, transfer: &Transfer) {
    let size = vec2(ui.available_width(), theme.spacing.xs);
    let (rect, response) = ui.allocate_exact_size(size, Sense::hover());
    let fraction = fraction(transfer);
    let label = format!("Progress of {}", transfer.name);
    response.widget_info(|| {
        let mut info = WidgetInfo::labeled(Role::ProgressIndicator, ui.is_enabled(), &label);
        info.value = Some(f64::from(fraction));
        info
    });
    let radius = CornerRadius::from(theme.radius.s);
    ui.painter()
        .rect_filled(rect, radius, style::color(theme.color.surface.overlay));
    let done = Rect::from_min_max(
        rect.min,
        pos2(rect.left() + rect.width() * fraction, rect.bottom()),
    );
    ui.painter()
        .rect_filled(done, radius, style::color(theme.color.accent.text));
}

/// Such as "3 of 12 files · 12 MB of 40 MB · 3.4 MB/s · 2 min left".
fn progress_text(transfer: &Transfer) -> String {
    let mut parts = Vec::new();
    if transfer.files > 1 {
        parts.push(format!(
            "{} of {} files",
            transfer.files_done, transfer.files
        ));
    }
    parts.push(format!(
        "{} of {}",
        size_text(transfer.bytes_done),
        size_text(transfer.bytes)
    ));
    if let Some(speed) = transfer.speed {
        parts.push(format!("{}/s", size_text(speed)));
    }
    if let Some(left) = transfer.time_left {
        parts.push(left_text(left));
    }
    parts.join(" \u{b7} ")
}

fn left_text(left: Duration) -> String {
    let seconds = left.as_secs();
    match seconds {
        0..60 => format!("{seconds} s left"),
        60..3600 => format!("{} min left", seconds.div_ceil(60)),
        _ => format!("{} h {} min left", seconds / 3600, seconds / 60 % 60),
    }
}

/// Shows the question of a transfer. `text` is the name being typed, and
/// `for_all` the box "Do this for all".
#[allow(clippy::too_many_arguments, reason = "what the dialog needs")]
pub fn question(
    ctx: &egui::Context,
    theme: &Theme,
    id: Id,
    question: &Question,
    text: &mut String,
    for_all: &mut bool,
    opened: bool,
    ignore_clicks: bool,
) -> Option<Answer> {
    match question {
        Question::Exists {
            place,
            old,
            new,
            has_more,
        } => {
            let name = place.rsplit(['/', '\\']).next().unwrap_or(place);
            let dialog = Dialog {
                id,
                title: &format!("Replace {name}?"),
                tone: Tone::Plain,
                agree: &["Skip", "Replace"],
                opened,
                ignore_clicks,
            };
            let choice = widgets::dialog(
                ctx,
                theme,
                dialog,
                |ui| {
                    ui.add(egui::Label::new(format!("{place} exists already.")).wrap());
                    compare(ui, theme, *old, *new);
                },
                |ui| {
                    for_all_box(ui, theme, *has_more, for_all);
                    true
                },
            )?;
            let for_all = *for_all;
            Some(match choice {
                Choice::Cancel => Answer::Cancel,
                Choice::Agree(0) => Answer::Skip { for_all },
                Choice::Agree(_) => Answer::Replace { for_all },
            })
        }
        Question::UnusableName { name, has_more, .. } => {
            let dialog = Dialog {
                id,
                title: "This name cannot be used",
                tone: Tone::Plain,
                agree: &["Skip", "Save"],
                opened,
                ignore_clicks,
            };
            let field = id.with("name");
            let mut entered = false;
            let choice = widgets::dialog_with_open_choice(
                ctx,
                theme,
                dialog,
                |ui| {
                    let explanation = format!(
                        "\u{201c}{name}\u{201d} cannot be the name of a file on this computer. \
                         Save it under another name, or skip it."
                    );
                    ui.add(egui::Label::new(explanation).wrap());
                },
                |ui| {
                    let label = ui.label("Name on this computer");
                    let edit = TextEdit::singleline(text)
                        .id(field)
                        .desired_width(f32::INFINITY)
                        .align(egui::Align2::LEFT_CENTER);
                    let response = ui.add(edit).labelled_by(label.id);
                    let usable = LocalName::new(text).is_some();
                    entered = usable
                        && response.lost_focus()
                        && ui.input(|input| input.key_pressed(Key::Enter));
                    for_all_box(ui, theme, *has_more, for_all);
                    usable
                },
            );
            let choice = if entered {
                Some(Choice::Agree(1))
            } else {
                choice
            };
            let for_all = *for_all;
            Some(match choice? {
                Choice::Cancel => Answer::Cancel,
                Choice::Agree(0) => Answer::Skip { for_all },
                Choice::Agree(_) => Answer::SaveAs {
                    name: LocalName::new(text)?,
                    for_all,
                },
            })
        }
    }
}

fn for_all_box(ui: &mut Ui, theme: &Theme, has_more: bool, for_all: &mut bool) {
    if has_more {
        widgets::checkbox(ui, theme, for_all, "Do this for all");
        ui.add_space(ui.spacing().item_spacing.y);
    }
}

/// The size and time of the file that is there and of the one that would take
/// its place, next to each other.
fn compare(
    ui: &mut Ui,
    theme: &Theme,
    old: (Option<u64>, Option<SystemTime>),
    new: (Option<u64>, Option<SystemTime>),
) {
    let unknown = || "Unknown".to_owned();
    let size = |size: Option<u64>| size.map_or_else(unknown, size_text);
    let time = |time: Option<SystemTime>| time.and_then(time_text).unwrap_or_else(unknown);
    ui.add_space(theme.spacing.s);
    egui::Grid::new("compare")
        .num_columns(3)
        .spacing(vec2(theme.spacing.l, theme.spacing.xs))
        .show(ui, |ui| {
            for row in [
                [String::new(), "Existing file".into(), "New file".into()],
                ["Size".into(), size(old.0), size(new.0)],
                ["Changed".into(), time(old.1), time(new.1)],
            ] {
                for cell in row {
                    ui.label(cell);
                }
                ui.end_row();
            }
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn says_how_long_it_will_take() {
        for (seconds, text) in [
            (0, "0 s left"),
            (59, "59 s left"),
            (61, "2 min left"),
            (3720, "1 h 2 min left"),
        ] {
            assert_eq!(left_text(Duration::from_secs(seconds)), text);
        }
    }
}
