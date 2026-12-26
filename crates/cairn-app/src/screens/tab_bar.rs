//! The bar with the open tabs. Nothing is changed here; what the user asks for is
//! returned as a [`Request`].

use cairn_core::theme::Theme;
use eframe::egui::{
    self, Align2, CornerRadius, CursorIcon, Id, PointerButton, Pos2, Rect, Response, Role, Sense,
    Stroke, StrokeKind, TextStyle, Ui, WidgetInfo, pos2, vec2,
};

use crate::tabs::TabId;
use crate::{style, widgets};

/// Something the user asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Request {
    Show(TabId),
    Close(TabId),
}

/// What a tab wants the user to know. Each mark has its own shape.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mark {
    /// Reaching the server or logging in.
    Connecting,
    /// The session waits for the user.
    Question,
    /// Files are being copied.
    Transfer,
    /// There was output that nobody has seen.
    Output,
    /// There is no shell any more, or there never was.
    Ended,
}

impl Mark {
    /// What a screen reader says.
    fn description(self) -> &'static str {
        match self {
            Mark::Connecting => "connecting",
            Mark::Question => "needs an answer",
            Mark::Transfer => "copying files",
            Mark::Output => "new output",
            Mark::Ended => "ended",
        }
    }
}

/// A tab as the bar shows it.
pub struct Item {
    pub id: TabId,
    pub name: String,
    pub mark: Option<Mark>,
}

/// The height of the bar with its margins.
pub fn height(theme: &Theme) -> f32 {
    theme.size.control_height + theme.spacing.s * 2.0
}

/// Shows the bar. With `reveal` it scrolls to the tab that is shown.
pub fn show(
    ui: &mut Ui,
    theme: &Theme,
    items: &[Item],
    shown: Option<TabId>,
    reveal: bool,
) -> Option<Request> {
    let mut request = None;
    // There is nothing else to scroll here, so any wheel will do.
    ui.style_mut().always_scroll_the_only_direction = true;
    egui::ScrollArea::horizontal()
        .id_salt("tabs")
        // The rest of the bar moves the window.
        .auto_shrink([true, true])
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = theme.spacing.xs;
                for item in items {
                    let is_shown = shown == Some(item.id);
                    let (response, asked) = tab(ui, theme, item, is_shown);
                    if is_shown && reveal {
                        response.scroll_to_me(None);
                    }
                    request = asked.or(request);
                }
            });
        });
    request
}

fn tab(ui: &mut Ui, theme: &Theme, item: &Item, shown: bool) -> (Response, Option<Request>) {
    let colors = &theme.color;
    let height = theme.size.control_height;
    let padding = theme.spacing.s;
    let mark_width = theme.spacing.xs * 2.0;
    let around = padding * 3.0 + mark_width + height;
    let text = widgets::one_line(
        ui,
        &item.name,
        TextStyle::Button.resolve(ui.style()),
        egui::Color32::PLACEHOLDER,
        theme.size.sidebar_width - around,
    );
    let elided = text.elided;

    let size = vec2(text.size().x + around, height);
    // It takes drags as well, or the bar below it would move the window for them.
    let (rect, response) = ui.allocate_exact_size(size, Sense::click_and_drag());
    response
        .widget_info(|| WidgetInfo::selected(Role::Tab, ui.is_enabled(), shown, item.name.clone()));
    ui.ctx().accesskit_node_builder(response.id, |node| {
        node.set_selected(shown);
        if let Some(mark) = item.mark {
            node.set_description(mark.description());
        }
    });
    if response.gained_focus() {
        response.scroll_to_me(None);
    }

    // The one under the pointer is only on its way to be shown.
    let strength = match (shown, response.contains_pointer()) {
        (true, _) => 1.0,
        (false, true) => 0.6,
        (false, false) => 0.0,
    };
    let color = style::color(if shown {
        colors.text.primary
    } else {
        colors.text.secondary
    });
    let radius = CornerRadius::from(theme.radius.s);
    if shown {
        widgets::lift(ui, theme, rect, radius);
    }
    let fill = style::color(colors.surface.raised).gamma_multiply(strength);
    ui.painter().rect_filled(rect, radius, fill);
    if let Some(mark) = item.mark {
        let center = pos2(rect.left() + padding + mark_width / 2.0, rect.center().y);
        paint_mark(ui, theme, center, mark);
    }
    let left = rect.left() + padding * 2.0 + mark_width;
    let at = pos2(left, rect.center().y - text.size().y / 2.0);
    ui.painter().galley(at, text, color);
    if response.has_focus() {
        ui.painter()
            .rect_stroke(rect, radius, style::focus_ring(theme), StrokeKind::Inside);
    }

    let mut request = None;
    if response.clicked() {
        request = Some(Request::Show(item.id));
    }
    if response.clicked_by(PointerButton::Middle) {
        request = Some(Request::Close(item.id));
    }
    let mut response = response.on_hover_cursor(CursorIcon::PointingHand);
    if elided {
        response = response.on_hover_text(&item.name);
    }

    // After the tab, so that it lies on top and takes its own clicks.
    let area = Rect::from_min_max(pos2(rect.right() - height, rect.top()), rect.max);
    if close_button(ui, theme, item, area) {
        request = Some(Request::Close(item.id));
    }
    (response, request)
}

/// A cross. It is drawn, because a font may lack such a character.
fn close_button(ui: &Ui, theme: &Theme, item: &Item, area: Rect) -> bool {
    let response = ui.interact(area, Id::unique(("close-tab", item.id)), Sense::click());
    let name = format!("Close {}", item.name);
    response.widget_info(|| WidgetInfo::labeled(Role::Button, ui.is_enabled(), &name));
    if response.gained_focus() {
        response.scroll_to_me(None);
    }
    let button = area.shrink(theme.spacing.xs);
    let radius = CornerRadius::from(theme.radius.s);
    if response.hovered() {
        let fill = style::color(theme.color.surface.base);
        ui.painter().rect_filled(button, radius, fill);
    }
    let color = style::color(theme.color.text.secondary);
    let stroke = Stroke::new(theme.size.focus_ring * 0.75, color);
    let cross = Rect::from_center_size(area.center(), vec2(theme.spacing.s, theme.spacing.s));
    ui.painter()
        .line_segment([cross.left_top(), cross.right_bottom()], stroke);
    ui.painter()
        .line_segment([cross.right_top(), cross.left_bottom()], stroke);
    if response.has_focus() {
        ui.painter()
            .rect_stroke(button, radius, style::focus_ring(theme), StrokeKind::Inside);
    }
    response.on_hover_cursor(CursorIcon::PointingHand).clicked()
}

fn paint_mark(ui: &Ui, theme: &Theme, center: Pos2, mark: Mark) {
    let colors = &theme.color;
    let radius = theme.spacing.xs;
    let line = theme.size.focus_ring * 0.75;
    let painter = ui.painter();
    match mark {
        Mark::Connecting => {
            let stroke = Stroke::new(line, style::color(colors.text.secondary));
            painter.circle_stroke(center, radius - line / 2.0, stroke);
        }
        Mark::Question => {
            painter.text(
                center,
                Align2::CENTER_CENTER,
                "?",
                style::strong_font(theme),
                style::color(colors.status.warning),
            );
        }
        // An arrow up next to an arrow down.
        Mark::Transfer => {
            let stroke = Stroke::new(line, style::color(colors.accent.text));
            for (side, sign) in [(-0.5, -1.0), (0.5, 1.0)] {
                let middle = center + vec2(side * radius * 1.4, 0.0);
                let tip = middle + vec2(0.0, sign * radius);
                painter.line_segment([middle - vec2(0.0, sign * radius), tip], stroke);
                for wing in [-1.0, 1.0] {
                    let end = tip + vec2(wing * radius / 2.0, -sign * radius / 2.0);
                    painter.line_segment([tip, end], stroke);
                }
            }
        }
        Mark::Output => {
            painter.circle_filled(center, radius, style::color(colors.accent.text));
        }
        Mark::Ended => {
            let half = vec2(radius, line / 2.0);
            let dash = Rect::from_min_max(center - half, center + half);
            painter.rect_filled(
                dash,
                CornerRadius::ZERO,
                style::color(colors.text.secondary),
            );
        }
    }
}
