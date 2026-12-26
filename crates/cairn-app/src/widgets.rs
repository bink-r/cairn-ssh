//! Small widgets shared by the screens.

use std::f32::consts::TAU;
use std::sync::Arc;

use cairn_core::theme::Theme;
use eframe::egui::{
    self, Align2, Button, CornerRadius, CursorIcon, Galley, Id, Key, Mesh, Modal, Modifiers,
    PointerButton, Pos2, Rect, Response, RichText, Role, Sense, Shape, Stroke, StrokeKind,
    TextStyle, Ui, Vec2, WidgetInfo, emath::TSTransform, pos2, text::LayoutJob, vec2,
};

use crate::icon::Icon;
use crate::style;

/// The title of a screen.
pub fn title(ui: &mut Ui, text: &str) {
    heading_label(
        ui,
        RichText::new(text).text_style(style::title_style()),
        text,
    );
}

/// The heading of a section.
pub fn heading(ui: &mut Ui, text: &str) {
    heading_label(ui, RichText::new(text).heading(), text);
}

fn heading_label(ui: &mut Ui, rich: RichText, text: &str) {
    let response = ui.label(rich);
    ui.ctx().accesskit_node_builder(response.id, |node| {
        node.set_role(Role::Heading);
        node.set_label(text);
        node.clear_value();
    });
}

/// Supporting text, wrapped to the available width.
pub fn secondary(ui: &mut Ui, theme: &Theme, text: &str) {
    let color = style::color(theme.color.text.secondary);
    ui.add(egui::Label::new(RichText::new(text).color(color)).wrap());
}

/// A key combination. It is flatter and lower than a button, because it cannot
/// be pressed.
pub fn key_cap(ui: &mut Ui, theme: &Theme, chord: &str) {
    let galley = ui.painter().layout_no_wrap(
        chord.to_owned(),
        style::key_font(theme),
        style::color(theme.color.text.secondary),
    );
    let padding = vec2(theme.spacing.s, theme.spacing.xs);
    let (rect, response) = ui.allocate_exact_size(galley.size() + padding * 2.0, Sense::hover());
    response.widget_info(|| WidgetInfo::labeled(Role::Label, ui.is_enabled(), chord));

    if ui.is_rect_visible(rect) {
        ui.painter().rect(
            rect,
            CornerRadius::from(theme.radius.s),
            style::color(theme.color.surface.panel),
            Stroke::new(theme.size.border, style::color(theme.color.border.subtle)),
            StrokeKind::Inside,
        );
        let color = style::color(theme.color.text.secondary);
        ui.painter().galley(rect.min + padding, galley, color);
    }
}

/// The button for the main thing to do on a screen.
pub fn accent_button(
    ui: &mut Ui,
    theme: &Theme,
    icon: impl Into<Option<Icon>>,
    text: &str,
) -> Response {
    let response = ui
        .scope(|ui| {
            style::accent_widgets(ui, theme);
            button(ui, theme, icon, text)
        })
        .inner;
    // The usual focus ring has the color of the button, so it goes around it,
    // with a gap.
    if response.has_focus() {
        ui.painter().rect_stroke(
            response.rect.expand(theme.size.focus_ring),
            CornerRadius::from(theme.radius.s),
            style::focus_ring(theme),
            StrokeKind::Outside,
        );
    }
    response
}

/// One line of text that ends in an ellipsis if it is too long.
pub fn one_line(
    ui: &Ui,
    text: &str,
    font: egui::FontId,
    color: egui::Color32,
    width: f32,
) -> Arc<Galley> {
    let mut job = LayoutJob::simple_singleline(text.to_owned(), font, color);
    job.wrap.max_width = width.max(0.0);
    job.wrap.max_rows = 1;
    job.wrap.break_anywhere = true;
    ui.painter().layout_job(job)
}

/// An entry in the sidebar.
pub fn nav_item(ui: &mut Ui, theme: &Theme, icon: Icon, label: &str, active: bool) -> Response {
    let size = vec2(ui.available_width(), theme.size.control_height);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    response.widget_info(|| WidgetInfo::selected(Role::Button, ui.is_enabled(), active, label));

    if ui.is_rect_visible(rect) {
        let colors = &theme.color;
        let on_the_way = hover(ui, response.id, response.hovered());
        let fill = if active {
            style::color(colors.surface.overlay)
        } else {
            style::color(colors.surface.overlay).gamma_multiply(on_the_way * 0.6)
        };
        let text = if active {
            colors.text.primary
        } else {
            colors.text.secondary
        };
        let radius = CornerRadius::from(theme.radius.s);
        let font = TextStyle::Button.resolve(ui.style());
        let painter = ui.painter();
        if active {
            lift(ui, theme, rect, radius);
        }
        painter.rect_filled(rect, radius, fill);
        let side = theme.typography.heading;
        let left = rect.left() + theme.spacing.m;
        let middle = pos2(left + side / 2.0, rect.center().y);
        let square = Rect::from_center_size(middle, vec2(side, side));
        let mark = if active { colors.accent.text } else { text };
        icon.paint(painter, square, style::color(mark));
        painter.text(
            pos2(square.right() + theme.spacing.s, rect.center().y),
            Align2::LEFT_CENTER,
            label,
            font,
            style::color(text),
        );
        if response.has_focus() {
            painter.rect_stroke(rect, radius, style::focus_ring(theme), StrokeKind::Inside);
        }
    }

    response.on_hover_cursor(CursorIcon::PointingHand)
}

/// Text that may hold an error from a file. Those errors quote the file and
/// point at a column, which only lines up in a monospace font.
pub fn message_label(ui: &mut Ui, theme: &Theme, message: RichText) {
    let message = if message.text().contains('\n') {
        message.font(style::key_font(theme))
    } else {
        message
    };
    ui.add(egui::Label::new(message).wrap());
}

/// A message the user can dismiss. Returns whether they did.
pub fn notice(ui: &mut Ui, theme: &Theme, message: &str) -> bool {
    style::notice_frame(theme)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            message_label(ui, theme, RichText::new(message));
            button(ui, theme, Icon::Close, "Dismiss").clicked()
        })
        .inner
}

/// How alarming a dialog is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    /// An everyday question.
    Plain,
    /// Something may be wrong: the outline and the title are in the danger color.
    Danger,
}

/// A modal question with a "Cancel" button, which has the focus at first, and
/// any number of buttons that agree.
pub struct Dialog<'a> {
    /// Tells this question from any other, so that no press or focus carries
    /// over from one to the next.
    pub id: Id,
    pub title: &'a str,
    pub tone: Tone,
    /// The labels of the buttons that agree, after "Cancel".
    pub agree: &'a [&'a str],
    /// True in the first frame of the question.
    pub opened: bool,
    /// Pointer clicks on the agreeing buttons do not count yet. They look and
    /// otherwise act as usual.
    pub ignore_clicks: bool,
}

/// What the user chose in a [`Dialog`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Choice {
    Cancel,
    /// The index in [`Dialog::agree`].
    Agree(usize),
}

/// Shows a dialog and returns the choice, if one was made. Escape cancels;
/// clicking outside does nothing.
///
/// `body` scrolls if the window is too low for it. `footer` stays in view above
/// the buttons and returns whether the agreeing buttons can be used.
pub fn dialog(
    ctx: &egui::Context,
    theme: &Theme,
    dialog: Dialog<'_>,
    body: impl FnOnce(&mut Ui),
    footer: impl FnOnce(&mut Ui) -> bool,
) -> Option<Choice> {
    modal(ctx, theme, dialog, None, 0, body, footer)
}

/// A [`dialog`] whose first agreeing button can always be used, also while
/// `footer` says that the others cannot.
pub fn dialog_with_open_choice(
    ctx: &egui::Context,
    theme: &Theme,
    dialog: Dialog<'_>,
    body: impl FnOnce(&mut Ui),
    footer: impl FnOnce(&mut Ui) -> bool,
) -> Option<Choice> {
    modal(ctx, theme, dialog, None, 1, body, footer)
}

/// A [`dialog`] in which the field `focus`, shown by `footer`, has the focus at
/// first instead of "Cancel".
pub fn dialog_with_field(
    ctx: &egui::Context,
    theme: &Theme,
    dialog: Dialog<'_>,
    focus: Id,
    body: impl FnOnce(&mut Ui),
    footer: impl FnOnce(&mut Ui) -> bool,
) -> Option<Choice> {
    modal(ctx, theme, dialog, Some(focus), 0, body, footer)
}

fn modal(
    ctx: &egui::Context,
    theme: &Theme,
    dialog: Dialog<'_>,
    field: Option<Id>,
    always: usize,
    body: impl FnOnce(&mut Ui),
    footer: impl FnOnce(&mut Ui) -> bool,
) -> Option<Choice> {
    let margins = theme.spacing.xl * 2.0;
    let screen = ctx.content_rect();
    let width = (screen.width() - margins * 2.0).min(theme.size.content_max_width);
    let frame = match dialog.tone {
        Tone::Plain => style::dialog_frame(theme),
        Tone::Danger => style::danger_dialog_frame(theme),
    };
    let modal = Modal::new(dialog.id)
        .backdrop_color(style::backdrop(theme))
        .frame(frame);
    let response = modal.show(ctx, |ui| {
        ui.set_width(width);
        let top = ui.cursor().top();
        match dialog.tone {
            Tone::Plain => heading(ui, dialog.title),
            Tone::Danger => {
                let color = ui.visuals().error_fg_color;
                let text = RichText::new(dialog.title).heading().color(color);
                heading_label(ui, text, dialog.title);
            }
        }

        // The height below the body is known from the frame before.
        let footer_id = dialog.id.with("footer");
        let footer_height = ui
            .data(|data| data.get_temp::<f32>(footer_id))
            .unwrap_or(theme.size.control_height);
        // The frame's own margin, and a little of the window on both sides.
        let around = (theme.spacing.m + theme.spacing.l) * 2.0;
        let used = ui.cursor().top() - top + footer_height + ui.spacing().item_spacing.y;
        let height = (screen.height() - around - used).max(theme.size.control_height);
        ui.scope(|ui| {
            style::scroll_handles_on_dialog(ui, theme);
            egui::ScrollArea::vertical()
                .max_height(height)
                .min_scrolled_height(height)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    scroll_by_page(ui, theme, height);
                    body(ui);
                });
        });

        let below = ui.vertical(|ui| {
            ui.add_space(theme.spacing.m);
            let enabled = footer(ui);
            ui.horizontal_wrapped(|ui| {
                let cancel = button(ui, theme, None, "Cancel");
                // The dialog is not laid out in its first frame and may lose a
                // focus requested then.
                if dialog.opened || ui.memory(|memory| memory.focused().is_none()) {
                    match field {
                        Some(field) => ui.memory_mut(|memory| memory.request_focus(field)),
                        None => cancel.request_focus(),
                    }
                    ui.ctx().request_repaint();
                }
                let mut choice = None;
                for (index, label) in dialog.agree.iter().enumerate() {
                    let usable = enabled || index < always;
                    let agree = button_if(ui, theme, usable, None, label);
                    let by_pointer = agree.clicked_by(PointerButton::Primary);
                    if agree.clicked() && !(dialog.ignore_clicks && by_pointer) {
                        choice = Some(Choice::Agree(index));
                    }
                }
                if cancel.clicked() {
                    choice = Some(Choice::Cancel);
                }
                choice
            })
            .inner
        });
        let measured = below.response.rect.height();
        if (measured - footer_height).abs() > 0.5 {
            ui.data_mut(|data| data.insert_temp(footer_id, measured));
            ui.ctx().request_repaint();
        }
        below.inner
    });
    if ctx.input_mut(|input| input.consume_key(Modifiers::NONE, Key::Escape)) {
        return Some(Choice::Cancel);
    }
    response.inner
}

/// Page Up and Page Down read a long dialog without a mouse: its text holds
/// nothing that could take the focus.
fn scroll_by_page(ui: &mut Ui, theme: &Theme, height: f32) {
    let page = height - theme.size.control_height;
    let delta = ui.input_mut(|input| {
        if input.consume_key(Modifiers::NONE, Key::PageDown) {
            -page
        } else if input.consume_key(Modifiers::NONE, Key::PageUp) {
            page
        } else {
            0.0
        }
    });
    if delta != 0.0 {
        ui.scroll_with_delta(vec2(0.0, delta));
    }
}

/// The Cairn mark on the sidebar.
pub fn logo(ui: &mut Ui, theme: &Theme) {
    let side = theme.size.control_height;
    let (area, _) = ui.allocate_exact_size(vec2(side, side), Sense::hover());
    crate::logo::paint(ui.painter(), theme, area, theme.color.surface.panel);
}

/// How far something is on the way to its look under the pointer, from 0 to 1.
pub fn hover(ui: &Ui, id: Id, is_hovered: bool) -> f32 {
    ui.ctx().animate_bool(id.with("hover"), is_hovered)
}

/// The shadow below something that lies on the window. Paint it before the thing
/// itself.
pub fn lift(ui: &Ui, theme: &Theme, rect: Rect, radius: CornerRadius) {
    ui.painter().add(shadows(theme, rect, radius));
}

fn shadows(theme: &Theme, rect: Rect, radius: CornerRadius) -> Shape {
    let shadows = style::low_shadows(theme);
    let shapes = shadows.map(|shadow| shadow.as_shape(rect, radius).into());
    Shape::Vec(shapes.into())
}

/// A button with an icon in front of its text, or without one.
pub fn button(ui: &mut Ui, theme: &Theme, icon: impl Into<Option<Icon>>, text: &str) -> Response {
    button_if(ui, theme, true, icon, text)
}

/// A [`button`] that can only be used if `enabled`.
pub fn button_if(
    ui: &mut Ui,
    theme: &Theme,
    enabled: bool,
    icon: impl Into<Option<Icon>>,
    text: &str,
) -> Response {
    push(ui, theme, enabled, labelled(theme, icon.into(), text))
}

/// The contents of a button, for those that need more than [`button`].
pub fn labelled<'a>(theme: &Theme, icon: Option<Icon>, text: &'a str) -> Button<'a> {
    match icon {
        Some(icon) => Button::new((icon.atom(theme.typography.body), text)),
        None => Button::new(text),
    }
}

/// A button that stays down while `selected`, so that it does not stand out then.
pub fn toggle(ui: &mut Ui, theme: &Theme, selected: bool, button: Button<'_>) -> Response {
    let button = button.selected(selected);
    if selected {
        ui.add(button)
    } else {
        push(ui, theme, true, button)
    }
}

/// Adds a button that stands out a little and sinks when it is pressed.
pub fn push(ui: &mut Ui, theme: &Theme, enabled: bool, button: Button<'_>) -> Response {
    let enabled = enabled && ui.is_enabled();
    let id = ui.next_auto_id();
    // As it was in the last frame, which is also what egui styles it by.
    let last = ui.ctx().read_response(id).filter(|_| enabled);
    let is_down = last
        .as_ref()
        .is_some_and(Response::is_pointer_button_down_on);
    let is_hovered = last.is_some_and(|last| last.hovered());
    let on_the_way = hover(ui, id, is_hovered);

    let usual = ui.visuals().widgets.clone();
    let (from, to) = (&usual.inactive, &usual.hovered);
    let fill = from.weak_bg_fill.lerp_to_gamma(to.weak_bg_fill, on_the_way);
    let outline = from
        .bg_stroke
        .color
        .lerp_to_gamma(to.bg_stroke.color, on_the_way);
    let widgets = &mut ui.visuals_mut().widgets;
    for state in [&mut widgets.inactive, &mut widgets.hovered] {
        state.weak_bg_fill = fill;
        state.bg_stroke.color = outline;
    }

    let below = ui.painter().add(Shape::Noop);
    let response = ui.add_enabled(enabled, button);
    ui.visuals_mut().widgets = usual;
    if is_down {
        // Not with a scope, which would not wrap to the next line.
        let sink = TSTransform::from_translation(vec2(0.0, theme.size.border));
        ui.ctx().graphics_mut(|graphics| {
            let list = graphics.entry(ui.layer_id());
            let end = list.next_idx();
            list.transform_range(below, end, sink);
        });
    }

    if enabled && !is_down && ui.is_rect_visible(response.rect) {
        let radius = CornerRadius::from(theme.radius.s);
        ui.painter()
            .set(below, shadows(theme, response.rect, radius));
    }
    response
}

/// An entry of a menu.
pub fn menu_item(ui: &mut Ui, theme: &Theme, icon: Icon, text: &str) -> Response {
    style::menu_widgets(ui, theme);
    ui.add(labelled(theme, Some(icon), text))
}

/// Runs `add` with the outline that a check box or a radio button needs: it is known
/// by nothing else.
fn outlined(ui: &mut Ui, theme: &Theme, add: impl FnOnce(&mut Ui) -> Response) -> Response {
    let usual = ui.visuals().widgets.clone();
    let widgets = &mut ui.visuals_mut().widgets;
    for state in [&mut widgets.inactive, &mut widgets.hovered] {
        state.bg_fill = style::color(theme.color.surface.raised);
        state.bg_stroke.color = style::color(theme.color.border.control);
    }
    for state in [
        &mut widgets.inactive,
        &mut widgets.hovered,
        &mut widgets.active,
    ] {
        // The box is much smaller than a button.
        state.corner_radius = CornerRadius::from(theme.radius.s / 2.0);
    }
    let response = add(ui);
    ui.visuals_mut().widgets = usual;
    response
}

/// A check box.
pub fn checkbox(ui: &mut Ui, theme: &Theme, checked: &mut bool, text: &str) -> Response {
    outlined(ui, theme, |ui| ui.checkbox(checked, text))
}

/// A radio button that stands for `this` value.
pub fn radio<T: PartialEq>(
    ui: &mut Ui,
    theme: &Theme,
    value: &mut T,
    this: T,
    text: &str,
) -> Response {
    outlined(ui, theme, |ui| ui.radio_value(value, this, text))
}

/// Where the light that follows the pointer is, and how strong.
#[derive(Clone, Copy)]
struct Light {
    at: Pos2,
    strength: f32,
}

fn light_id() -> Id {
    Id::unique("spotlight")
}

/// Moves the light to the pointer. Once for each frame, before [`spotlight`].
/// Without animations there is none.
pub fn follow_pointer(ctx: &egui::Context) {
    let pointer = ctx
        .input(|input| input.pointer.hover_pos())
        .filter(|_| ctx.global_style().animation_time > 0.0);
    let strength = ctx.animate_bool(light_id(), pointer.is_some());
    ctx.data_mut(|data| {
        let last: Option<Light> = data.get_temp(light_id());
        // It fades out where it was.
        match pointer.or(last.map(|last| last.at)) {
            Some(at) if strength > 0.0 => {
                data.insert_temp(light_id(), Light { at, strength });
            }
            _ => data.remove::<Light>(light_id()),
        }
    });
}

/// Lights up the part of `rect` around the pointer. Paint it after the background
/// and before what is on it.
pub fn spotlight(ui: &Ui, theme: &Theme, rect: Rect) {
    round_spotlight(ui, theme, rect, CornerRadius::ZERO);
}

/// Like [`spotlight`], but leaves out what is beyond round corners.
pub fn round_spotlight(ui: &Ui, theme: &Theme, rect: Rect, radius: CornerRadius) {
    /// Enough to look round.
    const CORNERS: u32 = 48;
    /// The strength at these parts of the way from the middle to the edge.
    const RINGS: [(f32, f32); 4] = [(0.25, 0.8), (0.5, 0.42), (0.75, 0.13), (1.0, 0.0)];

    let color = theme.spotlight.color;
    let Some(light) = ui.data(|data| data.get_temp::<Light>(light_id())) else {
        return;
    };
    if color.a == 0 || rect.distance_to_pos(light.at) >= theme.spotlight.radius {
        return;
    }
    let color = style::color(color).gamma_multiply(light.strength);
    let mut mesh = Mesh::default();
    mesh.colored_vertex(light.at, color);
    for (ring, (part, strength)) in (0..).zip(RINGS) {
        let color = color.gamma_multiply(strength);
        for corner in 0..CORNERS {
            let angle = TAU * corner as f32 / CORNERS as f32;
            let away = Vec2::angled(angle) * theme.spotlight.radius * part;
            mesh.colored_vertex(light.at + away, color);
            // The first ring starts after the middle.
            let this = |corner: u32| 1 + ring * CORNERS + corner % CORNERS;
            let (here, next) = (this(corner), this(corner + 1));
            if ring == 0 {
                mesh.add_triangle(0, here, next);
            } else {
                mesh.add_triangle(here - CORNERS, here, next);
                mesh.add_triangle(here - CORNERS, next, next - CORNERS);
            }
        }
    }
    let mesh = Arc::new(mesh);
    for part in rows(rect, radius) {
        if part.distance_to_pos(light.at) < theme.spotlight.radius {
            ui.painter_at(part).add(Shape::Mesh(mesh.clone()));
        }
    }
}

/// `rect` without what is beyond its round corners: rows of a pixel for the corners,
/// and one part for all that is between them.
fn rows(rect: Rect, radius: CornerRadius) -> Vec<Rect> {
    /// How far a corner reaches into the row that is `row` away from the edge.
    fn inset(radius: u8, row: u8) -> f32 {
        let radius = f32::from(radius);
        let up = (radius - f32::from(row) - 0.5).max(0.0);
        radius - (radius * radius - up * up).sqrt()
    }

    let top = radius.nw.max(radius.ne);
    let bottom = radius.sw.max(radius.se);
    let mut middle = rect;
    middle.min.y += f32::from(top);
    middle.max.y -= f32::from(bottom);
    let part = |y: f32, left: f32, right: f32| {
        Rect::from_min_max(
            pos2(rect.left() + left, y),
            pos2(rect.right() - right, y + 1.0),
        )
    };
    let above = (0..top).map(|row| {
        let y = rect.top() + f32::from(row);
        part(y, inset(radius.nw, row), inset(radius.ne, row))
    });
    let below = (0..bottom).map(|row| {
        let y = rect.bottom() - f32::from(row) - 1.0;
        part(y, inset(radius.sw, row), inset(radius.se, row))
    });
    let mut parts: Vec<Rect> = above.chain(below).collect();
    parts.push(middle);
    parts
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn light_stays_within_round_corners() {
        let rect = Rect::from_min_max(pos2(10.0, 20.0), pos2(110.0, 90.0));
        let radius = CornerRadius {
            ne: 14,
            se: 8,
            ..CornerRadius::ZERO
        };
        let parts = rows(rect, radius);
        let lit = |x: f32, y: f32| {
            parts
                .iter()
                .filter(|part| part.contains(pos2(x, y)))
                .count()
        };

        assert!(parts.iter().all(|part| rect.contains_rect(*part)));
        for (x, y) in [(109.5, 20.5), (109.5, 89.5)] {
            assert_eq!(lit(x, y), 0, "{x}, {y} is beyond a round corner");
        }
        for (x, y) in [(10.5, 20.5), (10.5, 89.5), (90.5, 20.5), (109.5, 50.5)] {
            assert_eq!(lit(x, y), 1, "{x}, {y} is lit once");
        }
    }
}
