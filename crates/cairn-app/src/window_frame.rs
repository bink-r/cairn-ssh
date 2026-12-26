//! The window without the title bar of the system. Cairn moves and resizes the window
//! itself and has its own buttons for it. macOS keeps its three buttons, which lie on
//! the sidebar.

use cairn_core::keymap::Platform;
use cairn_core::theme::Theme;
use eframe::egui::{
    self, Area, CornerRadius, CursorIcon, Id, Order, PointerButton, Pos2, RawInput, Rect,
    ResizeDirection, Role, Sense, Ui, ViewportBuilder, ViewportCommand, WidgetInfo, vec2,
};

use crate::icon::Icon;
use crate::style;

/// How close to the edge of the window the pointer resizes it, in logical pixels.
const EDGE: f32 = 5.0;
/// The same along an edge near a corner, which is harder to hit.
const CORNER: f32 = 14.0;

/// Whether Cairn draws the buttons of the window.
fn has_own_buttons(platform: Platform) -> bool {
    platform != Platform::MacOs
}

/// Takes the title bar of the system away.
pub fn without_title_bar(window: ViewportBuilder, platform: Platform) -> ViewportBuilder {
    if has_own_buttons(platform) {
        window.with_decorations(false)
    } else {
        window
            .with_fullsize_content_view(true)
            .with_titlebar_shown(false)
            .with_title_shown(false)
    }
}

/// The room that the buttons of the system take above the sidebar.
pub fn sidebar_inset(theme: &Theme, platform: Platform) -> f32 {
    if has_own_buttons(platform) {
        0.0
    } else {
        theme.spacing.l
    }
}

fn button_size(theme: &Theme) -> egui::Vec2 {
    vec2(theme.size.control_height * 1.25, theme.size.control_height)
}

/// The width that the buttons take in the top right corner.
pub fn buttons_width(theme: &Theme, platform: Platform) -> f32 {
    if has_own_buttons(platform) {
        button_size(theme).x * 3.0
    } else {
        0.0
    }
}

fn is_maximized(ctx: &egui::Context) -> bool {
    ctx.input(|input| input.viewport().maximized == Some(true))
}

fn is_fullscreen(ctx: &egui::Context) -> bool {
    ctx.input(|input| input.viewport().fullscreen == Some(true))
}

/// Lets the user move the window by `rect`, and maximize it with a double click.
/// Returns whether they did something with it. Call it before the widgets that lie
/// on `rect`, which then take their own clicks.
pub fn handle(ui: &Ui, id: Id, rect: Rect) -> bool {
    // Not a place for the keyboard focus.
    let response = ui.interact(rect, id, Sense::CLICK | Sense::DRAG);
    let ctx = ui.ctx();
    if response.double_clicked_by(PointerButton::Primary) {
        ctx.send_viewport_cmd(ViewportCommand::Maximized(!is_maximized(ctx)));
    } else if response.drag_started_by(PointerButton::Primary) {
        ctx.send_viewport_cmd(ViewportCommand::StartDrag);
    }
    response.clicked() || response.drag_started() || response.drag_stopped()
}

/// The same above a dialog, which otherwise keeps everything below it from the
/// pointer.
pub fn handle_above_dialog(ctx: &egui::Context, rect: Rect) {
    let id = Id::unique("window-handle-above");
    Area::new(id)
        .order(Order::Tooltip)
        .fixed_pos(rect.min)
        .constrain(false)
        .show(ctx, |ui| {
            ui.set_min_size(rect.size());
            handle(ui, id.with("bar"), rect);
        });
}

/// The buttons in the top right corner. They work above a dialog as well, like those
/// of any other window.
pub fn buttons(ctx: &egui::Context, theme: &Theme, platform: Platform) {
    if !has_own_buttons(platform) || is_fullscreen(ctx) {
        return;
    }
    let size = button_size(theme);
    let corner = ctx.content_rect().right_top() - vec2(size.x * 3.0, 0.0);
    let is_maximized = is_maximized(ctx);
    let restore = if is_maximized {
        (Icon::Restore, "Restore window")
    } else {
        (Icon::Maximize, "Maximize window")
    };
    Area::new(Id::unique("window-buttons"))
        .order(Order::Tooltip)
        .fixed_pos(corner)
        .constrain(false)
        .fade_in(false)
        .show(ctx, |ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            ui.horizontal(|ui| {
                for (icon, label, command) in [
                    (
                        Icon::Minimize,
                        "Minimize window",
                        ViewportCommand::Minimized(true),
                    ),
                    (
                        restore.0,
                        restore.1,
                        ViewportCommand::Maximized(!is_maximized),
                    ),
                    // As with the button of the system, the app hears about it and
                    // can ask first.
                    (Icon::Close, "Close window", ViewportCommand::Close),
                ] {
                    if button(ui, theme, icon, label) {
                        ui.ctx().send_viewport_cmd(command);
                    }
                }
            });
        });
}

fn button(ui: &mut Ui, theme: &Theme, icon: Icon, label: &str) -> bool {
    let (rect, response) = ui.allocate_exact_size(button_size(theme), Sense::CLICK);
    response.widget_info(|| WidgetInfo::labeled(Role::Button, ui.is_enabled(), label));
    let colors = &theme.color;
    let (fill, line) = match icon {
        Icon::Close => (colors.status.danger, colors.surface.base),
        _ => (colors.surface.overlay, colors.text.primary),
    };
    let on_the_way = crate::widgets::hover(ui, response.id, response.hovered());
    ui.painter().rect_filled(
        rect,
        CornerRadius::ZERO,
        style::color(fill).gamma_multiply(on_the_way),
    );
    let square = Rect::from_center_size(rect.center(), egui::Vec2::splat(theme.typography.body));
    let line = style::color(colors.text.secondary).lerp_to_gamma(style::color(line), on_the_way);
    icon.paint(ui.painter(), square, line);
    response.clicked()
}

/// The edge or corner of a window with this `rect` that is at `at`.
fn edge_at(rect: Rect, at: Pos2) -> Option<ResizeDirection> {
    if !rect.contains(at) {
        return None;
    }
    let [left, right] = [at.x - rect.left(), rect.right() - at.x];
    let [top, bottom] = [at.y - rect.top(), rect.bottom() - at.y];
    let nearest = left.min(right).min(top).min(bottom);
    if nearest > EDGE {
        return None;
    }
    let (west, east) = (left <= CORNER, right <= CORNER);
    let (north, south) = (top <= CORNER, bottom <= CORNER);
    Some(match (north, south, west, east) {
        (true, _, true, _) => ResizeDirection::NorthWest,
        (true, _, _, true) => ResizeDirection::NorthEast,
        (_, true, true, _) => ResizeDirection::SouthWest,
        (_, true, _, true) => ResizeDirection::SouthEast,
        (true, ..) => ResizeDirection::North,
        (_, true, ..) => ResizeDirection::South,
        (_, _, true, _) => ResizeDirection::West,
        _ => ResizeDirection::East,
    })
}

fn can_resize(ctx: &egui::Context, platform: Platform) -> bool {
    has_own_buttons(platform) && !is_maximized(ctx) && !is_fullscreen(ctx)
}

/// Starts to resize the window for a press at its edge. The press is taken out of
/// `raw`, so that nothing below it acts on it as well.
pub fn resize(ctx: &egui::Context, raw: &mut RawInput, platform: Platform) {
    if !can_resize(ctx, platform) {
        return;
    }
    let rect = raw.screen_rect.unwrap_or_else(|| ctx.content_rect());
    raw.events.retain(|event| {
        if let egui::Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed: true,
            ..
        } = event
            && let Some(edge) = edge_at(rect, *pos)
        {
            ctx.send_viewport_cmd(ViewportCommand::BeginResize(edge));
            return false;
        }
        true
    });
}

/// Shows by the pointer where the window can be resized. Call it last in a frame.
pub fn resize_cursor(ctx: &egui::Context, platform: Platform) {
    let pointer = ctx.input(|input| {
        let is_free = !input.pointer.any_down();
        input.pointer.hover_pos().filter(|_| is_free)
    });
    let edge = pointer
        .filter(|_| can_resize(ctx, platform))
        .and_then(|at| edge_at(ctx.content_rect(), at));
    if let Some(edge) = edge {
        ctx.set_cursor_icon(match edge {
            ResizeDirection::North => CursorIcon::ResizeNorth,
            ResizeDirection::South => CursorIcon::ResizeSouth,
            ResizeDirection::East => CursorIcon::ResizeEast,
            ResizeDirection::West => CursorIcon::ResizeWest,
            ResizeDirection::NorthEast => CursorIcon::ResizeNorthEast,
            ResizeDirection::SouthEast => CursorIcon::ResizeSouthEast,
            ResizeDirection::NorthWest => CursorIcon::ResizeNorthWest,
            ResizeDirection::SouthWest => CursorIcon::ResizeSouthWest,
        });
    }
}

#[cfg(test)]
mod tests {
    use eframe::egui::pos2;

    use super::*;

    #[test]
    fn only_the_edges_resize() {
        let rect = Rect::from_min_size(Pos2::ZERO, vec2(200.0, 100.0));
        for (x, y, expected) in [
            (100.0, 50.0, None),
            (100.0, 6.0, None),
            (12.0, 12.0, None),
            (100.0, 1.0, Some(ResizeDirection::North)),
            (100.0, 99.0, Some(ResizeDirection::South)),
            (1.0, 50.0, Some(ResizeDirection::West)),
            (199.0, 50.0, Some(ResizeDirection::East)),
            (1.0, 1.0, Some(ResizeDirection::NorthWest)),
            (12.0, 1.0, Some(ResizeDirection::NorthWest)),
            (199.0, 12.0, Some(ResizeDirection::NorthEast)),
            (1.0, 95.0, Some(ResizeDirection::SouthWest)),
            (190.0, 99.0, Some(ResizeDirection::SouthEast)),
            (201.0, 50.0, None),
        ] {
            assert_eq!(edge_at(rect, pos2(x, y)), expected, "{x} {y}");
        }
    }

    #[test]
    fn a_press_at_the_edge_reaches_nothing_else() {
        let press = |x: f32, button| egui::Event::PointerButton {
            pos: pos2(x, 50.0),
            button,
            pressed: true,
            modifiers: egui::Modifiers::NONE,
        };
        let raw = || RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(200.0, 100.0))),
            events: vec![
                press(1.0, PointerButton::Primary),
                press(1.0, PointerButton::Secondary),
                press(50.0, PointerButton::Primary),
            ],
            ..RawInput::default()
        };
        let ctx = egui::Context::default();
        for (platform, left) in [
            (Platform::Windows, 2),
            (Platform::Linux, 2),
            (Platform::MacOs, 3),
        ] {
            let mut raw = raw();
            resize(&ctx, &mut raw, platform);
            assert_eq!(raw.events.len(), left, "{platform:?}");
        }
    }
}
