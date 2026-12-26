//! The files of a server, below the terminal. Nothing on the server or on this
//! computer is changed here; what the user asks for is returned as a
//! [`Request`]. What only concerns the panel, such as the selection and the sort
//! order, is kept in [`FilesPanel`].
//!
//! Only the rows that are in view are laid out, so that folders with a great
//! many entries scroll smoothly.

use std::collections::{BTreeSet, HashSet};
use std::sync::Arc;
use std::time::SystemTime;

use cairn_core::sftp::{
    Entry, EntryKind, FilesState, FilesView, Folder, RemoteName, RemotePath, SortBy, Transfer,
    TransferId,
};
use cairn_core::theme::Theme;
use eframe::egui::scroll_area::ScrollBarVisibility;
use eframe::egui::style::ScrollAnimation;
use eframe::egui::{
    self, Align, Align2, Color32, CornerRadius, CursorIcon, Event, EventFilter, Id, Key, Layout,
    Modifiers, Popup, Rect, Response, RichText, Role, Sense, Shape, Stroke, StrokeKind, TextEdit,
    TextStyle, Ui, UiBuilder, WidgetInfo, pos2, vec2,
};
use jiff::Timestamp;
use jiff::tz::TimeZone;

use super::transfers;
use crate::errors::sentence;
use crate::icon::Icon;
use crate::tabs::TabId;
use crate::{style, widgets};

/// Height of the list of transfers, in controls.
const TRANSFER_CONTROLS: f32 = 4.0;
/// The panel is at least as high as its buttons and this many rows.
pub const MIN_ROWS: f32 = 5.0;

/// Something the user asked for.
#[derive(Debug, Clone)]
pub enum Request {
    Go(RemotePath),
    GoTyped(String),
    Up,
    Reload,
    /// Ask for the files again after it did not work.
    TryAgain,
    DismissProblem,
    /// A new folder in the first path.
    MakeFolder(RemotePath, String),
    Rename(RemotePath, String),
    /// Ask whether to delete these.
    Delete(Deletion),
    /// Ask where to, and copy these to this computer.
    Download(Vec<RemotePath>),
    /// Ask which files, and copy them to this folder.
    Upload(RemotePath),
    /// The same for a folder of this computer.
    UploadFolder(RemotePath),
    Transfer(transfers::Request),
}

/// What waits for the user to confirm that it goes.
#[derive(Debug, Clone)]
pub struct Deletion {
    pub paths: Vec<RemotePath>,
    /// The names, ready to be shown, in the order of `paths`.
    pub names: Vec<String>,
}

/// The row in which a name is typed.
struct Edit {
    what: EditWhat,
    text: String,
    /// The field gets the focus when it is first shown.
    is_new: bool,
}

enum EditWhat {
    NewFolder(RemotePath),
    Rename(RemotePath),
}

/// The positions of the shown entries, kept until the folder or the order
/// changes.
struct Arranged {
    folder: Arc<Folder>,
    by: SortBy,
    descending: bool,
    hidden: bool,
    order: Vec<usize>,
}

/// The panel of one session.
#[derive(Default)]
pub struct FilesPanel {
    pub open: bool,
    /// Read once per frame, so that a frame shows one state.
    pub view: FilesView,
    /// The same for the transfers.
    pub transfers: Vec<Transfer>,
    /// What waits for the user to confirm its deletion.
    pub deletion: Option<Arc<Deletion>>,
    /// Tells this panel from one of another session in the same tab.
    pub token: Arc<()>,
    /// The list gets the keyboard focus when it is next drawn.
    pub take_focus: bool,
    by: SortBy,
    descending: bool,
    show_hidden: bool,
    arranged: Option<Arranged>,
    /// By name, so that it stays when the folder is read again.
    selection: BTreeSet<RemoteName>,
    /// The row that the keys act on.
    cursor: Option<RemoteName>,
    /// Where a selection with Shift starts.
    anchor: Option<RemoteName>,
    /// The folder that the fields above were last set for.
    folder: Option<Arc<Folder>>,
    path: String,
    path_edited: bool,
    edit: Option<Edit>,
    /// A row to scroll to, by its position in the list.
    reveal: Option<usize>,
    /// How many rows Page Up and Page Down go.
    page: usize,
    /// The height of what is above the list, measured in the last frame.
    pub toolbar_height: f32,
    actions_width: f32,
    transfers_height: f32,
    /// Transfers whose notes are shown.
    unfolded: HashSet<TransferId>,
}

/// What the panel needs to know besides its own state.
pub struct Context {
    pub tab: TabId,
    /// The shell and the files are gone; only the transfers are left.
    pub over: bool,
    /// They come back once the connection does.
    pub returns: bool,
    /// A file picker is open.
    pub picking: bool,
    /// Files that can be dropped here are over the window.
    pub dropping: bool,
}

/// The id of the list, which holds the keyboard focus of the panel.
pub fn list_id(tab: TabId) -> Id {
    Id::unique(("files-list", tab))
}

fn path_id(tab: TabId) -> Id {
    Id::unique(("files-path", tab))
}

fn edit_id(tab: TabId) -> Id {
    Id::unique(("files-name", tab))
}

/// The height of a row of the list.
pub fn row_height(theme: &Theme) -> f32 {
    theme.size.control_height - theme.spacing.xs
}

/// A size with decimal units, such as "1.2 MB".
pub fn size_text(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["kB", "MB", "GB", "TB", "PB"];
    if bytes < 1000 {
        return format!("{bytes} B");
    }
    // The precision that is lost is far below what is shown.
    let mut value = bytes as f64 / 1000.0;
    let mut unit = 0;
    while value >= 999.5 && unit + 1 < UNITS.len() {
        value /= 1000.0;
        unit += 1;
    }
    if value < 9.95 {
        format!("{value:.1} {}", UNITS[unit])
    } else {
        format!("{value:.0} {}", UNITS[unit])
    }
}

/// The time in the time zone of this computer, such as "2026-12-25 20:15".
pub fn time_text(time: SystemTime) -> Option<String> {
    let timestamp = Timestamp::try_from(time).ok()?;
    let local = timestamp.to_zoned_datetime(TimeZone::system());
    Some(local.strftime("%Y-%m-%d %H:%M").to_string())
}

fn kind_text(kind: EntryKind) -> &'static str {
    match kind {
        EntryKind::Folder => "folder",
        EntryKind::File => "file",
        EntryKind::Link => "link",
        EntryKind::Other => "special file",
    }
}

fn opens(kind: EntryKind) -> bool {
    matches!(kind, EntryKind::Folder | EntryKind::Link)
}

impl FilesPanel {
    /// The panel now belongs to another connection. What the user began for the
    /// one before is dropped; where they were stays.
    pub fn start_over(&mut self) {
        self.token = Arc::default();
        self.deletion = None;
        self.edit = None;
    }

    /// Brings the selection, the path, and the order up to date with the folder.
    fn sync(&mut self, path_focused: bool) {
        let Some(folder) = self.view.folder.clone() else {
            return;
        };
        let old = self.folder.clone();
        let is_new = old.as_ref().is_none_or(|old| !Arc::ptr_eq(old, &folder));
        let mut came_from = None;
        if is_new {
            let moved = old.as_ref().is_none_or(|old| old.path != folder.path);
            if moved {
                self.selection.clear();
                self.cursor = None;
                self.anchor = None;
                self.edit = None;
                self.reveal = Some(0);
                // The folder that was left, if it is below this one.
                let mut below = old.map(|old| old.path.clone());
                while let Some(path) = below {
                    let above = path.parent();
                    if above.as_ref() == Some(&folder.path) {
                        came_from = path.name();
                    }
                    below = above;
                }
            }
            if !(path_focused && self.path_edited) {
                self.path = folder.path.to_string();
                self.path_edited = false;
            }
            self.folder = Some(Arc::clone(&folder));
        }

        let fits = self.arranged.as_ref().is_some_and(|arranged| {
            Arc::ptr_eq(&arranged.folder, &folder)
                && arranged.by == self.by
                && arranged.descending == self.descending
                && arranged.hidden == self.show_hidden
        });
        if !fits {
            let order = folder.arranged(self.by, self.descending, self.show_hidden);
            self.arranged = Some(Arranged {
                folder: Arc::clone(&folder),
                by: self.by,
                descending: self.descending,
                hidden: self.show_hidden,
                order,
            });
            self.forget_what_is_gone();
        }

        if let Some(name) = came_from
            && let Some(position) = self.position(&name)
        {
            self.select_only(name);
            self.reveal = Some(position);
        }
    }

    /// Nothing that cannot be seen stays selected, so that "Delete" never takes
    /// something that is not on screen.
    fn forget_what_is_gone(&mut self) {
        let Some(arranged) = &self.arranged else {
            return;
        };
        if self.selection.is_empty() && self.cursor.is_none() && self.anchor.is_none() {
            return;
        }
        let mut selection = BTreeSet::new();
        let (mut cursor, mut anchor) = (None, None);
        for &index in &arranged.order {
            let name = &arranged.folder.entries[index].name;
            if self.selection.contains(name) {
                selection.insert(name.clone());
            }
            if self.cursor.as_ref() == Some(name) {
                cursor = Some(name.clone());
            }
            if self.anchor.as_ref() == Some(name) {
                anchor = Some(name.clone());
            }
        }
        self.selection = selection;
        self.cursor = cursor;
        self.anchor = anchor;
    }

    /// How many entries are shown.
    fn count(&self) -> usize {
        self.arranged
            .as_ref()
            .map_or(0, |arranged| arranged.order.len())
    }

    fn entry(&self, position: usize) -> Option<&Entry> {
        let arranged = self.arranged.as_ref()?;
        arranged.folder.entries.get(*arranged.order.get(position)?)
    }

    fn position(&self, name: &RemoteName) -> Option<usize> {
        let arranged = self.arranged.as_ref()?;
        arranged
            .order
            .iter()
            .position(|&index| arranged.folder.entries[index].name == *name)
    }

    fn select_only(&mut self, name: RemoteName) {
        self.selection = BTreeSet::from([name.clone()]);
        self.cursor = Some(name.clone());
        self.anchor = Some(name);
    }

    /// Selects from the anchor to `position`.
    fn extend_to(&mut self, position: usize) {
        let Some(name) = self.entry(position).map(|entry| entry.name.clone()) else {
            return;
        };
        let anchor = self.anchor.as_ref().or(self.cursor.as_ref());
        let from = anchor.and_then(|anchor| self.position(anchor));
        let from = from.unwrap_or(position);
        self.anchor = self.entry(from).map(|entry| entry.name.clone());
        self.selection = (from.min(position)..=from.max(position))
            .filter_map(|position| self.entry(position))
            .map(|entry| entry.name.clone())
            .collect();
        self.cursor = Some(name);
    }

    fn toggle(&mut self, name: RemoteName) {
        if !self.selection.remove(&name) {
            self.selection.insert(name.clone());
        }
        self.cursor = Some(name.clone());
        self.anchor = Some(name);
    }

    /// The selected entries in the order of the list.
    fn selected(&self) -> Vec<(RemotePath, String)> {
        let Some(arranged) = &self.arranged else {
            return Vec::new();
        };
        let folder = &arranged.folder;
        arranged
            .order
            .iter()
            .map(|&index| &folder.entries[index].name)
            .filter(|name| self.selection.contains(name))
            .map(|name| (folder.path.join(name), name.to_string()))
            .collect()
    }

    fn selected_paths(&self) -> Vec<RemotePath> {
        self.selected().into_iter().map(|(path, _)| path).collect()
    }

    fn delete_selected(&self) -> Option<Request> {
        let (paths, names): (Vec<_>, Vec<_>) = self.selected().into_iter().unzip();
        (!paths.is_empty()).then_some(Request::Delete(Deletion { paths, names }))
    }

    fn path_of(&self, name: &RemoteName) -> Option<RemotePath> {
        self.arranged
            .as_ref()
            .map(|arranged| arranged.folder.path.join(name))
    }

    /// What Enter or a double click on the entry does.
    fn activate(&self, name: &RemoteName, picking: bool) -> Option<Request> {
        let entry = self.entry(self.position(name)?)?;
        let path = self.path_of(name)?;
        match entry.kind {
            kind if opens(kind) => Some(Request::Go(path)),
            EntryKind::File if !picking => {
                let paths = if self.selection.contains(name) {
                    self.selected_paths()
                } else {
                    vec![path]
                };
                Some(Request::Download(paths))
            }
            _ => None,
        }
    }

    fn rename(&mut self, name: &RemoteName) {
        let Some(path) = self.path_of(name) else {
            return;
        };
        // Only a name that looks as it is goes into the field as it is.
        let text = std::str::from_utf8(name.as_bytes())
            .ok()
            .filter(|text| *text == name.to_string())
            .unwrap_or_default()
            .to_owned();
        self.edit = Some(Edit {
            what: EditWhat::Rename(path),
            text,
            is_new: true,
        });
    }

    /// The keys of the list. They are the usual ones of a list and not part of
    /// the Keymap.
    fn keys(&mut self, ui: &Ui, picking: bool) -> Vec<Request> {
        let mut pressed = Vec::new();
        ui.input_mut(|input| {
            input.events.retain(|event| {
                let Event::Key {
                    key,
                    pressed: true,
                    repeat,
                    modifiers,
                    ..
                } = event
                else {
                    return true;
                };
                let plain = modifiers.is_none();
                let shift = modifiers.shift_only();
                let moves = matches!(
                    key,
                    Key::ArrowUp
                        | Key::ArrowDown
                        | Key::Home
                        | Key::End
                        | Key::PageUp
                        | Key::PageDown
                );
                let acts = matches!(
                    key,
                    Key::Enter | Key::Space | Key::Backspace | Key::Delete | Key::F2
                );
                let selects_all = *key == Key::A && modifiers.command && !modifiers.shift;
                if (moves && (plain || shift)) || (acts && plain) || selects_all {
                    pressed.push((*key, shift, *repeat));
                    return false;
                }
                true
            });
        });

        let mut requests = Vec::new();
        for (key, shift, repeat) in pressed {
            if let Some(request) = self.key(key, shift, repeat, picking) {
                requests.push(request);
                // What follows is for what the user sees after it.
                break;
            }
        }
        requests
    }

    fn key(&mut self, key: Key, shift: bool, repeat: bool, picking: bool) -> Option<Request> {
        let count = self.count();
        let at = self.cursor.as_ref().and_then(|name| self.position(name));
        let last = count.saturating_sub(1);
        let page = self.page.max(1);
        let target = match key {
            Key::Home => Some(0),
            Key::End => Some(last),
            Key::ArrowDown => Some(at.map_or(0, |at| (at + 1).min(last))),
            Key::ArrowUp => Some(at.map_or(last, |at| at.saturating_sub(1))),
            Key::PageDown => Some(at.map_or(0, |at| (at + page).min(last))),
            Key::PageUp => Some(at.map_or(last, |at| at.saturating_sub(page))),
            _ => None,
        };
        if let Some(target) = target {
            let name = self.entry(target)?.name.clone();
            if shift {
                self.extend_to(target);
            } else {
                self.select_only(name);
            }
            self.reveal = Some(target);
            return None;
        }
        match key {
            Key::A => {
                self.selection = (0..count)
                    .filter_map(|position| self.entry(position))
                    .map(|entry| entry.name.clone())
                    .collect();
                None
            }
            // Holding a key must not walk through one folder after another.
            _ if repeat => None,
            Key::Enter => {
                let name = self.cursor.clone()?;
                self.activate(&name, picking)
            }
            Key::Backspace => Some(Request::Up),
            Key::Delete => self.delete_selected(),
            Key::F2 => {
                if let Some(name) = self.cursor.clone() {
                    self.rename(&name);
                }
                None
            }
            _ => None,
        }
    }
}

/// Shows the panel in all of `ui`, which is exactly as high as the user made it.
pub fn show(ui: &mut Ui, theme: &Theme, panel: &mut FilesPanel, context: &Context) -> Vec<Request> {
    let whole = ui.available_rect_before_wrap();
    ui.allocate_rect(whole, Sense::hover());
    // In a child, so that nothing in it can make the panel higher.
    let mut ui = ui.new_child(UiBuilder::new().max_rect(whole));
    ui.shrink_clip_rect(whole);
    let ui = &mut ui;
    let list = list_id(context.tab);
    // Asked before anything moves the focus: a key that was used by a field or a
    // button does not act on the list as well.
    let had_focus = ui.memory(|memory| memory.has_focus(list));

    // Keys typed after a click in the panel must not go to the shell. A text
    // field takes the focus from here.
    let pressed_here =
        ui.input(|input| input.pointer.any_pressed()) && ui.rect_contains_pointer(whole);
    if pressed_here {
        ui.memory_mut(|memory| memory.request_focus(list));
    }

    let mut requests = Vec::new();
    let is_open = matches!(panel.view.state, FilesState::Open) && !context.over;
    if is_open {
        let path_focused = ui.memory(|memory| memory.has_focus(path_id(context.tab)));
        panel.sync(path_focused);
        let top = ui.cursor().top();
        toolbar(ui, theme, panel, context, &mut requests);
        edit_row(ui, theme, panel, context, &mut requests);
        messages(ui, theme, panel, &mut requests);
        panel.toolbar_height = ui.cursor().top() - top;
    } else {
        panel.toolbar_height = 0.0;
        panel.edit = None;
    }

    let mut rest = ui.available_rect_before_wrap();
    let mut below = None;
    if !panel.transfers.is_empty() {
        let limit = theme.size.control_height * TRANSFER_CONTROLS;
        let height = if context.over {
            rest.height()
        } else {
            let wanted = match panel.transfers_height {
                height if height > 0.0 => height,
                _ => limit,
            };
            wanted.min(limit).min(rest.height() / 2.0)
        };
        let split = rest.bottom() - height.max(0.0);
        below = Some(Rect::from_min_max(pos2(rest.left(), split), rest.max));
        rest.max.y = split - ui.spacing().item_spacing.y;
    }

    // Before the transfers, so that Tab walks from the top down.
    let mut body = ui.new_child(UiBuilder::new().max_rect(rest));
    body.shrink_clip_rect(rest);
    if !context.over {
        listing(&mut body, theme, panel, context, had_focus, &mut requests);
    } else if panel.transfers.is_empty() {
        let text = if context.returns {
            "The files come back with the connection."
        } else {
            "The files are closed."
        };
        widgets::secondary(&mut body, theme, text);
    }

    if let Some(area) = below {
        let mut child = ui.new_child(UiBuilder::new().max_rect(area));
        child.shrink_clip_rect(area);
        let stroke = Stroke::new(theme.size.border, style::color(theme.color.border.subtle));
        child.painter().hline(area.x_range(), area.top(), stroke);
        let (asked, height) =
            transfers::show(&mut child, theme, &panel.transfers, &mut panel.unfolded);
        if (height - panel.transfers_height).abs() > 0.5 {
            panel.transfers_height = height;
            child.ctx().request_repaint();
        }
        requests.extend(asked.into_iter().map(Request::Transfer));
    }

    if context.dropping {
        drop_target(ui, theme, whole);
    }
    requests
}

fn drop_target(ui: &mut Ui, theme: &Theme, rect: Rect) {
    let text = "Drop to upload here";
    let response = ui.interact(rect, Id::unique("files-drop"), Sense::hover());
    response.widget_info(|| WidgetInfo::labeled(Role::Label, true, text));
    let painter = ui.painter();
    let radius = CornerRadius::from(theme.radius.m);
    let accent = style::color(theme.color.accent.text);
    painter.rect_filled(rect, radius, style::backdrop(theme));
    painter.rect_stroke(
        rect,
        radius,
        Stroke::new(theme.size.focus_ring, accent),
        StrokeKind::Inside,
    );
    painter.text(
        rect.center(),
        Align2::CENTER_CENTER,
        text,
        style::strong_font(theme),
        style::color(theme.color.text.primary),
    );
}

fn toolbar(
    ui: &mut Ui,
    theme: &Theme,
    panel: &mut FilesPanel,
    context: &Context,
    requests: &mut Vec<Request>,
) {
    let width = ui.available_width();
    // One line if the path field still has room there.
    let buttons = theme.size.control_height * 4.0;
    let room = panel.actions_width + buttons + theme.size.sidebar_width;
    let one_line = panel.actions_width > 0.0 && width >= room;

    ui.horizontal(|ui| {
        if widgets::button(ui, theme, Icon::Up, "Up").clicked() {
            requests.push(Request::Up);
        }
        if widgets::button(ui, theme, Icon::Reload, "Reload").clicked() {
            requests.push(Request::Reload);
        }
        let mut field = ui.available_width();
        if one_line {
            field -= panel.actions_width + ui.spacing().item_spacing.x;
        }
        path_field(ui, theme, panel, context, field, requests);
        if one_line {
            actions(ui, theme, panel, context, requests);
        }
    });
    if !one_line {
        ui.horizontal_wrapped(|ui| actions(ui, theme, panel, context, requests));
    }
}

fn path_field(
    ui: &mut Ui,
    theme: &Theme,
    panel: &mut FilesPanel,
    context: &Context,
    width: f32,
    requests: &mut Vec<Request>,
) {
    let edit = TextEdit::singleline(&mut panel.path)
        .id(path_id(context.tab))
        .desired_width(width - theme.spacing.s)
        .min_size(vec2(0.0, theme.size.control_height))
        .align(Align2::LEFT_CENTER);
    let response = ui.add(edit);
    ui.ctx()
        .accesskit_node_builder(response.id, |node| node.set_label("Path"));
    if response.changed() {
        panel.path_edited = true;
    }
    if !response.lost_focus() {
        return;
    }
    let Some(folder) = panel.folder.clone() else {
        return;
    };
    // Used up here, so that the list does not act on the same key.
    let pressed = |key| ui.input_mut(|input| input.consume_key(Modifiers::NONE, key));
    if pressed(Key::Enter) {
        // The shown text may hold codes in place of what the path holds.
        requests.push(if panel.path_edited {
            Request::GoTyped(panel.path.clone())
        } else {
            Request::Go(folder.path.clone())
        });
        panel.path_edited = false;
        ui.memory_mut(|memory| memory.request_focus(list_id(context.tab)));
    } else if pressed(Key::Escape) {
        panel.path = folder.path.to_string();
        panel.path_edited = false;
        ui.memory_mut(|memory| memory.request_focus(list_id(context.tab)));
    }
}

fn actions(
    ui: &mut Ui,
    theme: &Theme,
    panel: &mut FilesPanel,
    context: &Context,
    requests: &mut Vec<Request>,
) {
    let Some(folder) = panel.folder.clone() else {
        return;
    };
    let ready = !context.picking;
    let upload = widgets::button_if(ui, theme, ready, Icon::Upload, "Upload");
    if upload.clicked() {
        requests.push(Request::Upload(folder.path.clone()));
    }
    let more = ui
        .add_enabled_ui(ready, |ui| upload_menu_button(ui, theme))
        .inner;
    Popup::menu(&more).show(|ui| {
        if widgets::menu_item(ui, theme, Icon::Folder, "Upload a folder").clicked() {
            requests.push(Request::UploadFolder(folder.path.clone()));
        }
    });
    let can_download = ready && !panel.selection.is_empty();
    let download = widgets::button_if(ui, theme, can_download, Icon::Download, "Download");
    if download.clicked() {
        requests.push(Request::Download(panel.selected_paths()));
    }
    let new = widgets::button(ui, theme, Icon::NewFolder, "New folder");
    if new.clicked() {
        panel.edit = Some(Edit {
            what: EditWhat::NewFolder(folder.path.clone()),
            text: String::new(),
            is_new: true,
        });
    }
    let hidden = widgets::checkbox(ui, theme, &mut panel.show_hidden, "Show hidden files");
    if hidden.changed() {
        ui.ctx().request_repaint();
    }
    let width = hidden.rect.right() - upload.rect.left();
    // Only while they are on one line.
    if width > 0.0 && hidden.rect.top() < upload.rect.bottom() {
        panel.actions_width = width;
    }
}

/// A small triangle, drawn because a font may lack such a character.
fn upload_menu_button(ui: &mut Ui, theme: &Theme) -> Response {
    let side = theme.size.control_height;
    let response = widgets::push(
        ui,
        theme,
        true,
        egui::Button::new("").min_size(vec2(side, side)),
    );
    response
        .widget_info(|| WidgetInfo::labeled(Role::Button, ui.is_enabled(), "More ways to upload"));
    triangle(
        ui,
        response.rect.center(),
        theme.spacing.xs,
        true,
        style::color(theme.color.text.secondary),
    );
    response
}

fn triangle(ui: &Ui, center: egui::Pos2, half: f32, down: bool, color: Color32) {
    let sign = if down { 1.0 } else { -1.0 };
    let points = vec![
        center + vec2(-half, -sign * half / 2.0),
        center + vec2(half, -sign * half / 2.0),
        center + vec2(0.0, sign * half),
    ];
    ui.painter()
        .add(Shape::convex_polygon(points, color, Stroke::NONE));
}

fn edit_row(
    ui: &mut Ui,
    theme: &Theme,
    panel: &mut FilesPanel,
    context: &Context,
    requests: &mut Vec<Request>,
) {
    let Some(edit) = &mut panel.edit else {
        return;
    };
    let (label, agree) = match edit.what {
        EditWhat::NewFolder(_) => ("Name of the new folder", "Create"),
        EditWhat::Rename(_) => ("New name", "Save"),
    };
    let mut submit = false;
    let mut cancel = false;
    ui.horizontal(|ui| {
        // The buttons first, so that the field takes what is left.
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            cancel = widgets::button(ui, theme, None, "Cancel").clicked();
            let filled = !edit.text.trim().is_empty();
            submit = widgets::button_if(ui, theme, filled, None, agree).clicked();
            let field = TextEdit::singleline(&mut edit.text)
                .id(edit_id(context.tab))
                .desired_width(ui.available_width() - theme.spacing.s)
                .min_size(vec2(0.0, theme.size.control_height))
                .align(Align2::LEFT_CENTER)
                .hint_text(label);
            let response = ui.add(field);
            ui.ctx()
                .accesskit_node_builder(response.id, |node| node.set_label(label));
            if std::mem::take(&mut edit.is_new) {
                response.request_focus();
                ui.ctx().request_repaint();
            } else if response.lost_focus() {
                if ui.input_mut(|input| input.consume_key(Modifiers::NONE, Key::Enter)) {
                    submit = filled;
                    if !filled {
                        response.request_focus();
                    }
                } else if ui.input_mut(|input| input.consume_key(Modifiers::NONE, Key::Escape)) {
                    cancel = true;
                }
            }
        });
    });
    if !(submit || cancel) {
        return;
    }
    if let Some(edit) = panel.edit.take()
        && submit
    {
        requests.push(match edit.what {
            EditWhat::NewFolder(parent) => Request::MakeFolder(parent, edit.text),
            EditWhat::Rename(path) => Request::Rename(path, edit.text),
        });
    }
    ui.memory_mut(|memory| memory.request_focus(list_id(context.tab)));
    ui.ctx().request_repaint();
}

/// What went wrong and what is missing from the list.
fn messages(ui: &mut Ui, theme: &Theme, panel: &FilesPanel, requests: &mut Vec<Request>) {
    if let Some(problem) = &panel.view.problem {
        let text = format!("{}.", sentence(&**problem));
        ui.horizontal(|ui| {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if widgets::button(ui, theme, Icon::Close, "Dismiss").clicked() {
                    requests.push(Request::DismissProblem);
                }
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    let color = ui.visuals().error_fg_color;
                    let label = egui::Label::new(RichText::new(&text).color(color)).truncate();
                    ui.add(label).on_hover_text(&text);
                });
            });
        });
    }
    let Some(folder) = &panel.folder else {
        return;
    };
    if folder.is_cut_off {
        widgets::secondary(ui, theme, "Only the first 100,000 entries are shown.");
    }
    match folder.unusable {
        0 => {}
        1 => widgets::secondary(
            ui,
            theme,
            "1 entry has a name that cannot be used and is left out.",
        ),
        count => widgets::secondary(
            ui,
            theme,
            &format!("{count} entries have names that cannot be used and are left out."),
        ),
    }
}

/// The widths of the columns after the name.
#[derive(Clone, Copy)]
struct Columns {
    size: f32,
    changed: f32,
    more: f32,
}

impl Columns {
    fn new(ui: &Ui, theme: &Theme) -> Self {
        let font = TextStyle::Body.resolve(ui.style());
        let width = |text: &str| {
            let color = Color32::PLACEHOLDER;
            let galley = ui
                .painter()
                .layout_no_wrap(text.to_owned(), font.clone(), color);
            galley.size().x.ceil() + theme.spacing.m
        };
        Self {
            size: width("999 MB"),
            changed: width("0000-00-00 00:00"),
            more: row_height(theme),
        }
    }

    /// The parts of a row for the name, the size, and the time.
    fn split(self, row: Rect) -> [Rect; 3] {
        let changed_left = row.right() - self.more - self.changed;
        let size_left = changed_left - self.size;
        let part = |left: f32, right: f32| {
            Rect::from_min_max(pos2(left, row.top()), pos2(right, row.bottom()))
        };
        [
            part(row.left(), size_left),
            part(size_left, changed_left),
            part(changed_left, changed_left + self.changed),
        ]
    }
}

fn listing(
    ui: &mut Ui,
    theme: &Theme,
    panel: &mut FilesPanel,
    context: &Context,
    had_focus: bool,
    requests: &mut Vec<Request>,
) {
    let id = list_id(context.tab);
    let whole = ui.available_rect_before_wrap();
    let is_open = matches!(panel.view.state, FilesState::Open) && panel.folder.is_some();

    // Before the list takes part, or Enter would count as a click on it.
    if had_focus && ui.memory(|memory| memory.has_focus(id)) && is_open {
        requests.extend(panel.keys(ui, context.picking));
    }
    // Above the list, so that Tab leads from the list on to the rows.
    let columns = is_open.then(|| Columns::new(ui, theme));
    if let Some(columns) = columns {
        column_headers(ui, theme, panel, columns);
    }
    let area = ui.available_rect_before_wrap();

    // Under the rows, which take their own clicks.
    let list = ui.interact(area, id, Sense::click());
    list.widget_info(|| WidgetInfo::labeled(Role::ListBox, ui.is_enabled(), "Files on the server"));
    if std::mem::take(&mut panel.take_focus) {
        list.request_focus();
        ui.ctx().request_repaint();
    }
    if list.gained_focus() {
        // The focus can only be locked from the next frame on.
        ui.ctx().request_repaint();
    }
    if list.has_focus() {
        ui.memory_mut(|memory| {
            memory.set_focus_lock_filter(
                id,
                EventFilter {
                    tab: false,
                    horizontal_arrows: true,
                    vertical_arrows: true,
                    escape: true,
                },
            );
        });
    }

    match &panel.view.state {
        FilesState::Failed(error) => {
            let text = format!("{}.", sentence(&**error));
            egui::ScrollArea::vertical()
                .id_salt("files-failed")
                .auto_shrink(false)
                .show(ui, |ui| {
                    let color = ui.visuals().error_fg_color;
                    ui.add(egui::Label::new(RichText::new(text).color(color)).wrap());
                    if widgets::button(ui, theme, Icon::Reload, "Try again").clicked() {
                        requests.push(Request::TryAgain);
                    }
                });
        }
        _ => match columns {
            None => widgets::secondary(ui, theme, "Opening the files\u{2026}"),
            Some(_) if panel.count() == 0 => {
                widgets::secondary(ui, theme, "This folder is empty.");
            }
            Some(columns) => rows(ui, theme, panel, context, columns, requests),
        },
    }

    if list.has_focus() && panel.cursor.is_none() {
        ui.painter().rect_stroke(
            area,
            CornerRadius::from(theme.radius.s),
            style::focus_ring(theme),
            StrokeKind::Inside,
        );
    }
    if is_open && panel.view.is_busy {
        busy(ui, theme, whole);
    }
}

/// Lies on top of the list, so that nothing moves when it comes and goes.
fn busy(ui: &mut Ui, theme: &Theme, area: Rect) {
    let text = "Working\u{2026}";
    let color = style::color(theme.color.text.secondary);
    let galley =
        ui.painter()
            .layout_no_wrap(text.to_owned(), TextStyle::Small.resolve(ui.style()), color);
    let size = galley.size() + vec2(theme.spacing.s, theme.spacing.xs) * 2.0;
    let rect = Rect::from_min_size(area.max - size, size);
    let response = ui.interact(rect, Id::unique("files-busy"), Sense::hover());
    response.widget_info(|| WidgetInfo::labeled(Role::Label, ui.is_enabled(), text));
    ui.painter().rect_filled(
        rect,
        CornerRadius::from(theme.radius.s),
        style::color(theme.color.surface.overlay),
    );
    let at = rect.center() - galley.size() / 2.0;
    ui.painter().galley(at, galley, color);
}

fn column_headers(ui: &mut Ui, theme: &Theme, panel: &mut FilesPanel, columns: Columns) {
    let size = vec2(ui.available_width(), row_height(theme));
    let (row, _) = ui.allocate_exact_size(size, Sense::hover());
    // The rows are narrower by the scroll bar.
    let scroll = ui.spacing().scroll.allocated_width();
    let row = row.with_max_x(row.right() - scroll);
    let parts = columns.split(row);
    for ((by, label), rect) in [
        (SortBy::Name, "Name"),
        (SortBy::Size, "Size"),
        (SortBy::Modified, "Changed"),
    ]
    .into_iter()
    .zip(parts)
    {
        let response = ui.interact(rect, Id::unique(("files-sort", label)), Sense::click());
        response.widget_info(|| WidgetInfo::labeled(Role::Button, ui.is_enabled(), label));
        let sorted = panel.by == by;
        if sorted {
            let order = if panel.descending {
                "sorted descending"
            } else {
                "sorted ascending"
            };
            ui.ctx()
                .accesskit_node_builder(response.id, |node| node.set_description(order));
        }
        let color = style::color(if sorted || response.hovered() {
            theme.color.text.primary
        } else {
            theme.color.text.secondary
        });
        let text = ui.painter().text(
            pos2(rect.left() + theme.spacing.xs, rect.center().y),
            Align2::LEFT_CENTER,
            label,
            TextStyle::Small.resolve(ui.style()),
            color,
        );
        if sorted {
            let center = pos2(text.right() + theme.spacing.s, rect.center().y);
            triangle(ui, center, theme.spacing.xs, panel.descending, color);
        }
        if response.has_focus() {
            ui.painter().rect_stroke(
                rect,
                CornerRadius::from(theme.radius.s),
                style::focus_ring(theme),
                StrokeKind::Inside,
            );
        }
        if response.on_hover_cursor(CursorIcon::PointingHand).clicked() {
            panel.descending = sorted && !panel.descending;
            panel.by = by;
            ui.ctx().request_repaint();
        }
    }
    let stroke = Stroke::new(theme.size.border, style::color(theme.color.border.subtle));
    ui.painter().hline(row.x_range(), row.bottom(), stroke);
}

fn rows(
    ui: &mut Ui,
    theme: &Theme,
    panel: &mut FilesPanel,
    context: &Context,
    columns: Columns,
    requests: &mut Vec<Request>,
) {
    let height = row_height(theme);
    let count = panel.count();
    ui.spacing_mut().item_spacing.y = 0.0;
    egui::ScrollArea::vertical()
        .id_salt(("files-rows", context.tab))
        .auto_shrink(false)
        .scroll_bar_visibility(ScrollBarVisibility::AlwaysVisible)
        .show_viewport(ui, |ui, viewport| {
            let width = ui.available_width();
            let (area, _) =
                ui.allocate_exact_size(vec2(width, height * count as f32), Sense::hover());
            let row_rect = |position: usize| {
                let top = area.top() + height * position as f32;
                Rect::from_min_size(pos2(area.left(), top), vec2(width, height))
            };
            panel.page = ((viewport.height() / height) as usize).saturating_sub(1);
            if let Some(position) = panel.reveal.take() {
                ui.scroll_to_rect_animation(row_rect(position), None, ScrollAnimation::none());
                ui.ctx().request_repaint();
            }
            // Negative values become zero.
            let first = (viewport.min.y / height) as usize;
            let end = ((viewport.max.y / height).ceil() as usize + 1).min(count);
            for position in first.min(end)..end {
                row(
                    ui,
                    theme,
                    panel,
                    context,
                    position,
                    row_rect(position),
                    columns,
                    requests,
                );
            }
        });
}

#[allow(clippy::too_many_arguments, reason = "what a row needs")]
fn row(
    ui: &mut Ui,
    theme: &Theme,
    panel: &mut FilesPanel,
    context: &Context,
    position: usize,
    rect: Rect,
    columns: Columns,
    requests: &mut Vec<Request>,
) {
    let Some(entry) = panel.entry(position).cloned() else {
        return;
    };
    let list = list_id(context.tab);
    let name = entry.name.to_string();
    let selected = panel.selection.contains(&entry.name);
    let is_cursor = panel.cursor.as_ref() == Some(&entry.name);
    let size = entry.size.filter(|_| entry.kind != EntryKind::Folder);
    let changed = entry.modified.and_then(time_text);

    let id = Id::unique(("file-row", context.tab, &entry.name));
    let response = ui.interact(rect, id, Sense::CLICK);
    response.widget_info(|| {
        WidgetInfo::selected(Role::ListBoxOption, ui.is_enabled(), selected, name.clone())
    });
    ui.ctx().accesskit_node_builder(id, |node| {
        node.set_selected(selected);
        let mut description = kind_text(entry.kind).to_owned();
        if let Some(size) = size {
            description = format!("{description}, {}", size_text(size));
        }
        if let Some(changed) = &changed {
            description = format!("{description}, changed {changed}");
        }
        node.set_description(description);
    });
    if is_cursor {
        ui.ctx().accesskit_node_builder(list, |node| {
            node.set_active_descendant(id.accesskit_id());
        });
    }

    let colors = &theme.color;
    let radius = CornerRadius::from(theme.radius.s);
    if selected {
        ui.painter()
            .rect_filled(rect, radius, style::color(colors.accent.subtle));
    } else if response.contains_pointer() {
        ui.painter()
            .rect_filled(rect, radius, style::color(colors.surface.raised));
    }

    let [name_part, size_part, changed_part] = columns.split(rect);
    let icon = theme.spacing.m;
    let icon_center = pos2(
        name_part.left() + theme.spacing.xs + icon / 2.0,
        rect.center().y,
    );
    paint_icon(ui, theme, icon_center, icon, entry.kind);
    let left = name_part.left() + theme.spacing.xs + icon + theme.spacing.s;
    let text_color = style::color(colors.text.primary);
    let secondary = style::color(colors.text.secondary);
    let font = TextStyle::Body.resolve(ui.style());
    let galley = widgets::one_line(
        ui,
        &name,
        font.clone(),
        text_color,
        name_part.right() - theme.spacing.s - left,
    );
    let elided = galley.elided;
    let at = pos2(left, rect.center().y - galley.size().y / 2.0);
    ui.painter().galley(at, galley, text_color);
    if let Some(size) = size {
        ui.painter().text(
            pos2(size_part.right() - theme.spacing.s, rect.center().y),
            Align2::RIGHT_CENTER,
            size_text(size),
            font.clone(),
            secondary,
        );
    }
    if let Some(changed) = &changed {
        ui.painter().text(
            pos2(changed_part.left() + theme.spacing.xs, rect.center().y),
            Align2::LEFT_CENTER,
            changed,
            font,
            secondary,
        );
    }
    if is_cursor && ui.memory(|memory| memory.has_focus(list)) {
        ui.painter()
            .rect_stroke(rect, radius, style::focus_ring(theme), StrokeKind::Inside);
    }

    if response.clicked() {
        let modifiers = ui.input(|input| input.modifiers);
        if modifiers.shift {
            panel.extend_to(position);
        } else if modifiers.command {
            panel.toggle(entry.name.clone());
        } else {
            panel.select_only(entry.name.clone());
        }
        ui.memory_mut(|memory| memory.request_focus(list));
        if response.double_clicked() && modifiers == Modifiers::NONE {
            requests.extend(panel.activate(&entry.name, context.picking));
        }
        ui.ctx().request_repaint();
    }
    if response.secondary_clicked() {
        if !selected {
            panel.select_only(entry.name.clone());
        }
        panel.cursor = Some(entry.name.clone());
        ui.memory_mut(|memory| memory.request_focus(list));
        ui.ctx().request_repaint();
    }

    let hover = ui
        .input(|input| input.pointer.hover_pos())
        .and_then(|pointer| match size {
            Some(size) if size_part.contains(pointer) => Some(format!("{size} bytes")),
            _ => elided.then(|| name.clone()),
        });
    let response = match hover {
        Some(text) => response.on_hover_text(text),
        None => response,
    };
    Popup::context_menu(&response).show(|ui| menu(ui, theme, panel, context, &entry, requests));

    // Only on the row that the keys act on; Tab leads there from the list.
    if is_cursor {
        let more_rect = Rect::from_min_size(
            pos2(rect.right() - columns.more, rect.top()),
            vec2(columns.more, rect.height()),
        );
        let more = ui
            .scope_builder(UiBuilder::new().max_rect(more_rect), |ui| {
                more_button(ui, theme, context.tab, more_rect, &name)
            })
            .inner;
        Popup::menu(&more).show(|ui| menu(ui, theme, panel, context, &entry, requests));
    }
}

fn menu(
    ui: &mut Ui,
    theme: &Theme,
    panel: &mut FilesPanel,
    context: &Context,
    entry: &Entry,
    requests: &mut Vec<Request>,
) {
    if opens(entry.kind)
        && widgets::menu_item(ui, theme, Icon::Folder, "Open").clicked()
        && let Some(path) = panel.path_of(&entry.name)
    {
        requests.push(Request::Go(path));
    }
    // What the menu acts on: the selection, or this row if it is not in it.
    let in_selection = panel.selection.contains(&entry.name);
    let download = widgets::button_if(ui, theme, !context.picking, Icon::Download, "Download");
    if download.clicked() {
        if !in_selection {
            panel.select_only(entry.name.clone());
        }
        requests.push(Request::Download(panel.selected_paths()));
    }
    if widgets::menu_item(ui, theme, Icon::Rename, "Rename").clicked() {
        panel.rename(&entry.name);
        ui.ctx().request_repaint();
    }
    if widgets::menu_item(ui, theme, Icon::Delete, "Delete").clicked() {
        if !in_selection {
            panel.select_only(entry.name.clone());
        }
        requests.extend(panel.delete_selected());
    }
}

/// Three dots. They are drawn, because a font may lack such a character.
fn more_button(ui: &mut Ui, theme: &Theme, tab: TabId, rect: Rect, name: &str) -> Response {
    let response = ui.interact(rect, Id::unique(("file-menu", tab)), Sense::click());
    let label = format!("More actions for {name}");
    response.widget_info(|| WidgetInfo::labeled(Role::Button, ui.is_enabled(), &label));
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

/// A shape for each kind of entry, about `side` wide.
fn paint_icon(ui: &Ui, theme: &Theme, center: egui::Pos2, side: f32, kind: EntryKind) {
    let color = style::color(theme.color.text.secondary);
    let stroke = Stroke::new(theme.size.focus_ring * 0.75, color);
    let painter = ui.painter();
    let half = side / 2.0;
    match kind {
        // A body with a tab on top, filled.
        EntryKind::Folder => {
            let body = Rect::from_min_max(
                center + vec2(-half, -half * 0.5),
                center + vec2(half, half * 0.8),
            );
            let tab = Rect::from_min_max(
                center + vec2(-half, -half * 0.9),
                center + vec2(0.0, -half * 0.5),
            );
            painter.rect_filled(body, CornerRadius::ZERO, color);
            painter.rect_filled(tab, CornerRadius::ZERO, color);
        }
        // A sheet with a folded corner.
        EntryKind::File => {
            let (left, right) = (center.x - half * 0.7, center.x + half * 0.7);
            let (top, bottom) = (center.y - half, center.y + half);
            let fold = half * 0.6;
            painter.add(Shape::closed_line(
                vec![
                    pos2(left, top),
                    pos2(right - fold, top),
                    pos2(right, top + fold),
                    pos2(right, bottom),
                    pos2(left, bottom),
                ],
                stroke,
            ));
        }
        // An arrow that leads away.
        EntryKind::Link => {
            let tip = center + vec2(half, -half);
            painter.line_segment([center + vec2(-half, half), tip], stroke);
            painter.line_segment([tip, tip + vec2(-half, 0.0)], stroke);
            painter.line_segment([tip, tip + vec2(0.0, half)], stroke);
        }
        // A diamond.
        EntryKind::Other => {
            painter.add(Shape::closed_line(
                vec![
                    center + vec2(0.0, -half),
                    center + vec2(half, 0.0),
                    center + vec2(0.0, half),
                    center + vec2(-half, 0.0),
                ],
                stroke,
            ));
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, UNIX_EPOCH};

    use super::*;

    #[test]
    fn sizes_use_decimal_units() {
        for (bytes, text) in [
            (0, "0 B"),
            (999, "999 B"),
            (1000, "1.0 kB"),
            (1_234_567, "1.2 MB"),
            (9_960_000, "10 MB"),
            (40_000_000, "40 MB"),
            (999_700, "1.0 MB"),
            (u64::MAX, "18447 PB"),
        ] {
            assert_eq!(size_text(bytes), text, "{bytes}");
        }
    }

    #[test]
    fn times_are_a_date_and_minutes() {
        let text = time_text(UNIX_EPOCH + Duration::from_secs(1_766_693_700)).unwrap();
        let shape: String = text
            .chars()
            .map(|c| if c.is_ascii_digit() { '0' } else { c })
            .collect();
        assert_eq!(shape, "0000-00-00 00:00");
    }
}
