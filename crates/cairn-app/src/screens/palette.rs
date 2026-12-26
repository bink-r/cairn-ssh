//! The command palette: a field and what it finds. Nothing is done here; what the
//! user chose is returned.

use cairn_core::palette::{Entry, find};
use cairn_core::theme::Theme;
use eframe::egui::{
    self, Align2, CornerRadius, CursorIcon, Id, Key, Modal, Modifiers, Role, Sense, TextEdit,
    TextStyle, Ui, WidgetInfo, pos2, vec2,
};

use crate::{style, widgets};

/// Rows that are in view at once, if the window is high enough.
const ROWS: f32 = 10.0;

/// What the user has typed and which row Enter chooses.
#[derive(Debug)]
pub struct Palette {
    query: String,
    selected: usize,
    /// What had the focus before.
    pub focus_before: Option<Id>,
}

impl Palette {
    pub fn new(focus_before: Option<Id>) -> Self {
        Self {
            query: String::new(),
            selected: 0,
            focus_before,
        }
    }
}

/// How the palette closes.
#[derive(Debug, PartialEq, Eq)]
pub enum Outcome<T> {
    Canceled,
    Chosen(T),
}

/// Shows the palette on top of everything else. `id` is new every time it opens.
pub fn show<T: Clone>(
    ctx: &egui::Context,
    theme: &Theme,
    id: Id,
    palette: &mut Palette,
    entries: &[Entry<T>],
) -> Option<Outcome<T>> {
    // Before the field sees them.
    let pressed = |key| ctx.input_mut(|input| input.consume_key(Modifiers::NONE, key));
    if pressed(Key::Escape) {
        return Some(Outcome::Canceled);
    }
    let enter = pressed(Key::Enter);
    let (up, down) = (pressed(Key::ArrowUp), pressed(Key::ArrowDown));

    let screen = ctx.content_rect();
    let margins = theme.spacing.xl * 2.0;
    let width = (screen.width() - margins * 2.0).min(theme.size.content_max_width);
    let row = theme.size.control_height;
    // The field, the frame, and some of the window around it.
    let around = row + theme.spacing.l * 4.0 + theme.spacing.s;
    let height = (row * ROWS).min(screen.height() - around).max(row);

    let modal = Modal::new(id)
        .backdrop_color(style::backdrop(theme))
        .frame(style::dialog_frame(theme));
    let response = modal.show(ctx, |ui| {
        ui.set_width(width);
        let field = id.with("field");
        let edit = TextEdit::singleline(&mut palette.query)
            .id(field)
            .desired_width(f32::INFINITY)
            .min_size(vec2(0.0, row))
            .align(Align2::LEFT_CENTER)
            .hint_text("Find an action, a tab, or a host");
        let response = ui.add(edit);
        ui.ctx()
            .accesskit_node_builder(field, |node| node.set_label("Command palette"));
        // Everything is done from the field, so it always has the focus.
        if !response.has_focus() {
            response.request_focus();
            ui.ctx().request_repaint();
        }
        ui.add_space(theme.spacing.s);

        let found = find(entries, &palette.query);
        let count = found.len();
        if response.changed() {
            palette.selected = 0;
        }
        palette.selected = palette.selected.min(count.saturating_sub(1));
        if count > 0 && up {
            palette.selected = palette.selected.checked_sub(1).unwrap_or(count - 1);
        }
        if count > 0 && down {
            palette.selected = (palette.selected + 1) % count;
        }

        let mut chosen = enter.then_some(palette.selected);
        ui.scope(|ui| {
            style::scroll_handles_on_dialog(ui, theme);
            ui.spacing_mut().item_spacing.y = 0.0;
            // The list always has the same height, so that nothing jumps while
            // typing.
            ui.set_min_height(height);
            if count == 0 {
                widgets::secondary(ui, theme, "Nothing found.");
                return;
            }
            let mut area = egui::ScrollArea::vertical()
                .id_salt(id.with("list"))
                .max_height(height)
                .min_scrolled_height(height)
                .auto_shrink([false, false]);
            if up || down || response.changed() {
                let offset = area_offset(ui, id, palette.selected as f32 * row, row, height);
                area = area.vertical_scroll_offset(offset);
            }
            let shown = area.show_rows(ui, row, count, |ui, rows| {
                for index in rows {
                    if let Some(entry) = found.get(index)
                        && show_row(ui, theme, entry, index == palette.selected)
                    {
                        chosen = Some(index);
                    }
                }
            });
            ui.data_mut(|data| data.insert_temp(id.with("offset"), shown.state.clamped_offset().y));
        });
        chosen
            .and_then(|index| found.get(index))
            .map(|entry| entry.target.clone())
    });
    if let Some(target) = response.inner {
        return Some(Outcome::Chosen(target));
    }
    response
        .backdrop_response
        .clicked()
        .then_some(Outcome::Canceled)
}

/// The scroll offset closest to the current one that has the row at `top` in view.
fn area_offset(ui: &Ui, id: Id, top: f32, row: f32, height: f32) -> f32 {
    let current = ui
        .data(|data| data.get_temp::<f32>(id.with("offset")))
        .unwrap_or_default();
    current.min(top).max(top + row - height)
}

/// One entry. Returns whether it was clicked.
fn show_row<T>(ui: &mut Ui, theme: &Theme, entry: &Entry<T>, selected: bool) -> bool {
    let size = vec2(ui.available_width(), theme.size.control_height);
    let (rect, response) = ui.allocate_exact_size(size, Sense::CLICK);
    response.widget_info(|| {
        WidgetInfo::selected(Role::ListBoxOption, ui.is_enabled(), selected, &entry.label)
    });
    ui.ctx()
        .accesskit_node_builder(response.id, |node| node.set_selected(selected));
    let colors = &theme.color;
    let fill = if selected {
        Some(colors.accent.subtle)
    } else if response.hovered() {
        Some(colors.surface.raised)
    } else {
        None
    };
    if let Some(fill) = fill {
        let radius = CornerRadius::from(theme.radius.s);
        ui.painter().rect_filled(rect, radius, style::color(fill));
    }

    let inner = rect.shrink2(vec2(theme.spacing.s, 0.0));
    let font = TextStyle::Body.resolve(ui.style());
    let secondary = style::color(colors.text.secondary);
    // The name matters more, so it gets its room first.
    let most = inner.width() * 0.6;
    let label = widgets::one_line(
        ui,
        &entry.label,
        font.clone(),
        style::color(colors.text.primary),
        most,
    );
    let rest = inner.width() - label.size().x - theme.spacing.l;
    let detail = widgets::one_line(ui, &entry.detail, font, secondary, rest);
    let top = |height: f32| rect.center().y - height / 2.0;
    let label_at = pos2(inner.left(), top(label.size().y));
    let detail_at = pos2(inner.right() - detail.size().x, top(detail.size().y));
    ui.painter()
        .galley(label_at, label, style::color(colors.text.primary));
    ui.painter().galley(detail_at, detail, secondary);
    response.on_hover_cursor(CursorIcon::PointingHand).clicked()
}
