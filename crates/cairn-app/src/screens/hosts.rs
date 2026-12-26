//! The saved hosts: the grid of the "Hosts" screen and the list in the sidebar.
//! Nothing is changed here; what the user asks for is returned as a
//! [`Request`].
//!
//! Only the rows that are in view are laid out, so that hundreds of hosts scroll
//! smoothly.

use std::collections::BTreeSet;

use cairn_core::hosts::{HostDetails, HostId, HostProfile};
use cairn_core::theme::Theme;
use eframe::egui::{
    self, Align2, CornerRadius, CursorIcon, EventFilter, Id, Key, Modifiers, Popup, Rect, Response,
    RichText, Role, Sense, StrokeKind, TextEdit, TextStyle, Ui, UiBuilder, WidgetInfo, pos2, vec2,
};

use crate::icon::Icon;
use crate::{style, widgets};

/// Something the user asked for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Request {
    Open(HostId),
    /// Another session, also if there is one already.
    OpenAnother(HostId),
    Edit(HostId),
    ForgetCommands(HostId),
    Delete(HostId),
    New,
    ConnectUnsaved,
    /// Read the hosts file again.
    Reload,
}

/// What the screen shows.
pub struct View<'a> {
    pub hosts: &'a [HostProfile],
    /// Why the hosts file cannot be used.
    pub problem: Option<&'a str>,
    /// The hosts with a running shell.
    pub connected: &'a [HostId],
}

/// `user@host`, with the port if it is not the usual one.
pub fn address(details: &HostDetails) -> String {
    let (user, host, port) = (details.user(), details.host(), details.port());
    match port {
        22 => format!("{user}@{host}"),
        _ if host.contains(':') => format!("{user}@[{host}]:{port}"),
        _ => format!("{user}@{host}:{port}"),
    }
}

/// Whether the host is one that is searched for.
fn matches(details: &HostDetails, search: &str) -> bool {
    let search = search.trim().to_lowercase();
    [
        details.name().unwrap_or_default(),
        details.host(),
        details.user(),
    ]
    .iter()
    .any(|text| text.to_lowercase().contains(&search))
}

/// The id of the search field, which is there once there are hosts.
pub fn search_id() -> Id {
    Id::unique("host-search")
}

fn card_id(id: &HostId) -> Id {
    Id::unique(("host-card", id))
}

/// Shows the screen.
pub fn show(ui: &mut Ui, theme: &Theme, view: &View<'_>, search: &mut String) -> Option<Request> {
    let mut request = None;
    widgets::title(ui, "Hosts");
    ui.add_space(theme.spacing.m);

    if let Some(problem) = view.problem {
        style::notice_frame(theme).show(ui, |ui| {
            ui.set_width(ui.available_width());
            widgets::message_label(ui, theme, RichText::new(problem));
            if widgets::button(ui, theme, Icon::Reload, "Try again").clicked() {
                request = Some(Request::Reload);
            }
        });
        ui.add_space(theme.spacing.m);
    }

    let empty = view.hosts.is_empty();
    if empty && view.problem.is_none() {
        ui.label("No saved hosts yet.");
        widgets::secondary(ui, theme, "Add a server once and open it with one click.");
        ui.add_space(theme.spacing.s);
    }
    ui.horizontal_wrapped(|ui| {
        if !empty {
            let edit = TextEdit::singleline(search)
                .id(search_id())
                // Narrow enough to share a line with both buttons in the
                // smallest window.
                .desired_width(theme.size.sidebar_width - theme.spacing.xl)
                .min_size(vec2(0.0, theme.size.control_height))
                .align(Align2::LEFT_CENTER)
                .hint_text("Search hosts");
            let response = ui.add(edit);
            ui.ctx()
                .accesskit_node_builder(response.id, |node| node.set_label("Search hosts"));
        }
        ui.add_enabled_ui(view.problem.is_none(), |ui| {
            if widgets::accent_button(ui, theme, Icon::Plus, "New host").clicked() {
                request = Some(Request::New);
            }
        });
        if widgets::button(ui, theme, Icon::Connect, "Connect without saving").clicked() {
            request = Some(Request::ConnectUnsaved);
        }
    });
    if empty {
        return request;
    }

    ui.add_space(theme.spacing.m);
    let found: Vec<&HostProfile> = view
        .hosts
        .iter()
        .filter(|host| matches(host.details(), search))
        .collect();
    if found.is_empty() {
        widgets::secondary(ui, theme, "No saved host matches.");
        return request;
    }
    grid(ui, theme, &found, view.connected).or(request)
}

/// Where the cards are.
struct Layout {
    area: Rect,
    columns: usize,
    size: egui::Vec2,
    gap: f32,
}

impl Layout {
    fn card(&self, index: usize) -> Rect {
        let step = self.size + egui::Vec2::splat(self.gap);
        let offset = vec2(
            step.x * (index % self.columns) as f32,
            step.y * (index / self.columns) as f32,
        );
        Rect::from_min_size(self.area.min + offset, self.size)
    }
}

/// The rows that are in view, one more on each side so that Tab can walk on, and
/// the one with the focus, which would otherwise lose it.
fn rows_in_view(ui: &Ui, top: f32, step: f32, rows: usize, focused: Option<usize>) -> Vec<usize> {
    let clip = ui.clip_rect();
    // Negative values become zero.
    let first = (((clip.top() - top) / step).floor() as usize).saturating_sub(1);
    let end = (((clip.bottom() - top) / step).ceil().max(0.0) as usize + 1).min(rows);
    let mut wanted: BTreeSet<usize> = (first.min(end)..end).collect();
    wanted.extend(focused);
    wanted.into_iter().collect()
}

fn grid(
    ui: &mut Ui,
    theme: &Theme,
    hosts: &[&HostProfile],
    connected: &[HostId],
) -> Option<Request> {
    let gap = theme.spacing.m;
    let smallest = theme.size.sidebar_width + theme.spacing.xl;
    let width = ui.available_width();
    let columns = (((width + gap) / (smallest + gap)).floor() as usize).max(1);
    let line = ui.text_style_height(&TextStyle::Body);
    let size = vec2(
        (width - gap * (columns - 1) as f32) / columns as f32,
        (theme.spacing.m * 2.0 + line + theme.spacing.xs + line).ceil(),
    );
    let rows = hosts.len().div_ceil(columns);
    let height = rows as f32 * (size.y + gap) - gap;
    let (area, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
    let layout = Layout {
        area,
        columns,
        size,
        gap,
    };

    let focus = ui.memory(|memory| memory.focused());
    let mut focused =
        focus.and_then(|focus| hosts.iter().position(|host| card_id(host.id()) == focus));
    if let Some(index) = focused {
        let target = move_focus(ui, index, hosts.len(), columns);
        if target != index {
            ui.memory_mut(|memory| memory.request_focus(card_id(hosts[target].id())));
            ui.scroll_to_rect(layout.card(target), None);
            focused = Some(target);
        }
    }

    let mut request = None;
    let focused_row = focused.map(|index| index / columns);
    for row in rows_in_view(ui, area.top(), size.y + gap, rows, focused_row) {
        let in_row = hosts.iter().enumerate().skip(row * columns).take(columns);
        for (index, host) in in_row {
            let is_connected = connected.contains(host.id());
            request = card(ui, theme, host, layout.card(index), is_connected).or(request);
        }
    }
    request
}

/// The card that the arrow keys, Home, and End lead to.
fn move_focus(ui: &Ui, index: usize, count: usize, columns: usize) -> usize {
    let pressed = |key| ui.input_mut(|input| input.consume_key(Modifiers::NONE, key));
    let last = count - 1;
    if pressed(Key::Home) {
        0
    } else if pressed(Key::End) {
        last
    } else if pressed(Key::ArrowLeft) {
        index.saturating_sub(1)
    } else if pressed(Key::ArrowRight) {
        (index + 1).min(last)
    } else if pressed(Key::ArrowUp) {
        index.checked_sub(columns).unwrap_or(index)
    } else if pressed(Key::ArrowDown) {
        // Below a full row the last row may be shorter.
        if index / columns < last / columns {
            (index + columns).min(last)
        } else {
            index
        }
    } else {
        index
    }
}

fn card(
    ui: &mut Ui,
    theme: &Theme,
    host: &HostProfile,
    rect: Rect,
    connected: bool,
) -> Option<Request> {
    let details = host.details();
    let label = details.label();
    let address = address(details);
    let id = card_id(host.id());
    let response = ui.interact(rect, id, Sense::click());
    response.widget_info(|| WidgetInfo::labeled(Role::Button, ui.is_enabled(), &label));
    if connected {
        ui.ctx()
            .accesskit_node_builder(id, |node| node.set_description("connected"));
    }
    if response.gained_focus() {
        response.scroll_to_me(None);
    }
    if response.has_focus() {
        // The grid moves the focus itself.
        ui.memory_mut(|memory| {
            memory.set_focus_lock_filter(
                id,
                EventFilter {
                    tab: false,
                    horizontal_arrows: true,
                    vertical_arrows: true,
                    escape: false,
                },
            );
        });
    }

    let button = theme.size.control_height;
    let more_rect = Rect::from_min_size(
        pos2(
            rect.right() - theme.spacing.xs - button,
            rect.top() + theme.spacing.xs,
        ),
        vec2(button, button),
    );

    let colors = &theme.color;
    let radius = CornerRadius::from(theme.radius.m);
    let on_the_way = widgets::hover(ui, response.id, response.contains_pointer());
    let fill = style::color(colors.surface.raised)
        .lerp_to_gamma(style::color(colors.surface.overlay), on_the_way);
    widgets::lift(ui, theme, rect, radius);
    ui.painter().rect_filled(rect, radius, fill);
    widgets::round_spotlight(ui, theme, rect, radius);

    let inner = rect.shrink(theme.spacing.m);
    let dot = theme.spacing.xs;
    let indent = if connected {
        dot * 2.0 + theme.spacing.s
    } else {
        0.0
    };
    let title = widgets::one_line(
        ui,
        &label,
        style::strong_font(theme),
        style::color(colors.text.primary),
        more_rect.left() - inner.left() - indent,
    );
    let below = widgets::one_line(
        ui,
        &address,
        TextStyle::Body.resolve(ui.style()),
        style::color(colors.text.secondary),
        inner.width(),
    );
    let truncated = title.elided || below.elided;
    if connected {
        let center = pos2(inner.left() + dot, inner.top() + title.size().y / 2.0);
        ui.painter()
            .circle_filled(center, dot, style::color(colors.accent.text));
    }
    let title_at = inner.min + vec2(indent, 0.0);
    let below_at = pos2(inner.left(), inner.bottom() - below.size().y);
    ui.painter()
        .galley(title_at, title, style::color(colors.text.primary));
    ui.painter()
        .galley(below_at, below, style::color(colors.text.secondary));
    if response.has_focus() {
        ui.painter()
            .rect_stroke(rect, radius, style::focus_ring(theme), StrokeKind::Inside);
    }

    let mut request = response.clicked().then(|| Request::Open(host.id().clone()));
    let mut response = response.on_hover_cursor(CursorIcon::PointingHand);
    if truncated {
        response = response.on_hover_text(format!("{label}\n{address}"));
    }
    Popup::context_menu(&response).show(|ui| menu(ui, theme, host.id(), &mut request));

    // After the card, so that it lies on top and takes its own clicks.
    let more = ui
        .scope_builder(UiBuilder::new().max_rect(more_rect), |ui| {
            more_button(ui, theme, host.id(), more_rect, &label)
        })
        .inner;
    Popup::menu(&more).show(|ui| menu(ui, theme, host.id(), &mut request));
    request
}

/// Three dots. They are drawn, because a font may lack such a character.
fn more_button(ui: &mut Ui, theme: &Theme, host: &HostId, rect: Rect, label: &str) -> Response {
    let response = ui.interact(rect, Id::unique(("host-menu", host)), Sense::click());
    let name = format!("More actions for {label}");
    response.widget_info(|| WidgetInfo::labeled(Role::Button, ui.is_enabled(), &name));
    if response.gained_focus() {
        response.scroll_to_me(None);
    }
    let radius = CornerRadius::from(theme.radius.s);
    if response.hovered() {
        ui.painter()
            .rect_filled(rect, radius, style::color(theme.color.surface.base));
    }
    let color = style::color(theme.color.text.secondary);
    for offset in [-1.0, 0.0, 1.0] {
        let center = rect.center() + vec2(offset * theme.spacing.s * 0.75, 0.0);
        ui.painter()
            .circle_filled(center, theme.spacing.xs / 2.0, color);
    }
    if response.has_focus() {
        ui.painter()
            .rect_stroke(rect, radius, style::focus_ring(theme), StrokeKind::Inside);
    }
    response.on_hover_cursor(CursorIcon::PointingHand)
}

fn menu(ui: &mut Ui, theme: &Theme, host: &HostId, request: &mut Option<Request>) {
    for (icon, label, make) in [
        (
            Icon::Connect,
            "Connect",
            Request::Open as fn(HostId) -> Request,
        ),
        (Icon::Plus, "Connect in new tab", Request::OpenAnother),
        (Icon::Rename, "Edit", Request::Edit),
        (Icon::Close, "Forget commands", Request::ForgetCommands),
        (Icon::Delete, "Delete", Request::Delete),
    ] {
        if widgets::menu_item(ui, theme, icon, label).clicked() {
            *request = Some(make(host.clone()));
        }
    }
}

/// The hosts below "Hosts" in the sidebar, in a scroll area of `height`. Returns
/// the one that was clicked.
pub fn sidebar_list(
    ui: &mut Ui,
    theme: &Theme,
    hosts: &[HostProfile],
    connected: &[HostId],
    height: f32,
) -> Option<HostId> {
    let item = theme.size.control_height - theme.spacing.xs;
    let step = item + theme.spacing.xs;
    let item_id = |host: &HostProfile| Id::unique(("sidebar-host", host.id()));
    let mut clicked = None;
    egui::ScrollArea::vertical()
        .id_salt("sidebar-hosts")
        .max_height(height)
        .min_scrolled_height(height)
        .auto_shrink(false)
        .show(ui, |ui| {
            if hosts.is_empty() {
                return;
            }
            let width = ui.available_width();
            let total = hosts.len() as f32 * step - theme.spacing.xs;
            let (area, _) = ui.allocate_exact_size(vec2(width, total), Sense::hover());
            let focus = ui.memory(|memory| memory.focused());
            let focused =
                focus.and_then(|focus| hosts.iter().position(|host| item_id(host) == focus));
            for index in rows_in_view(ui, area.top(), step, hosts.len(), focused) {
                let host = &hosts[index];
                let rect = Rect::from_min_size(
                    area.min + vec2(0.0, step * index as f32),
                    vec2(width, item),
                );
                let is_connected = connected.contains(host.id());
                if sidebar_item(ui, theme, host, item_id(host), rect, is_connected).clicked() {
                    clicked = Some(host.id().clone());
                }
            }
        });
    clicked
}

fn sidebar_item(
    ui: &mut Ui,
    theme: &Theme,
    host: &HostProfile,
    id: Id,
    rect: Rect,
    connected: bool,
) -> Response {
    let label = host.details().label();
    let response = ui.interact(rect, id, Sense::click());
    response.widget_info(|| WidgetInfo::labeled(Role::Button, ui.is_enabled(), &label));
    if connected {
        ui.ctx()
            .accesskit_node_builder(id, |node| node.set_description("connected"));
    }
    if response.gained_focus() {
        response.scroll_to_me(None);
    }

    let colors = &theme.color;
    let radius = CornerRadius::from(theme.radius.s);
    if response.hovered() {
        ui.painter()
            .rect_filled(rect, radius, style::color(colors.surface.overlay));
    }
    let dot = theme.spacing.xs;
    // The dot has its place also without one, so that the names line up.
    let left = rect.left() + theme.spacing.m + dot * 2.0 + theme.spacing.s;
    if connected {
        let center = pos2(rect.left() + theme.spacing.m + dot, rect.center().y);
        ui.painter()
            .circle_filled(center, dot, style::color(colors.accent.text));
    }
    let color = style::color(colors.text.secondary);
    let text = widgets::one_line(
        ui,
        &label,
        TextStyle::Small.resolve(ui.style()),
        color,
        rect.right() - theme.spacing.s - left,
    );
    let truncated = text.elided;
    let at = Align2::LEFT_CENTER
        .anchor_size(pos2(left, rect.center().y), text.size())
        .min;
    ui.painter().galley(at, text, color);
    if response.has_focus() {
        ui.painter()
            .rect_stroke(rect, radius, style::focus_ring(theme), StrokeKind::Inside);
    }

    let response = response.on_hover_cursor(CursorIcon::PointingHand);
    if truncated {
        response.on_hover_text(label)
    } else {
        response
    }
}

#[cfg(test)]
mod tests {
    use cairn_core::hosts::HostLogin;

    use super::*;

    fn details(name: &str, host: &str, port: u16) -> HostDetails {
        HostDetails::new(name, host, port, "Deploy", HostLogin::Password).unwrap()
    }

    #[test]
    fn shows_the_port_only_if_it_is_unusual() {
        assert_eq!(address(&details("", "a.example", 22)), "Deploy@a.example");
        assert_eq!(address(&details("", "a.example", 2)), "Deploy@a.example:2");
        assert_eq!(address(&details("", "::1", 2)), "Deploy@[::1]:2");
    }

    #[test]
    fn searches_name_host_and_user_without_regard_to_case() {
        let host = details("Web Server", "a.example", 2222);
        for search in ["", " web ", "SERVER", "A.Ex", "deploy"] {
            assert!(matches(&host, search), "{search}");
        }
        for search in ["2222", "mail"] {
            assert!(!matches(&host, search), "{search}");
        }
    }
}
