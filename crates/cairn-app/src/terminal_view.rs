//! The terminal widget: draws the screen and forwards the mouse, to the selection
//! or to a program that asked for it. What the bytes mean, and what is selected,
//! is decided by `cairn-core`.

use std::collections::HashMap;
use std::sync::{Arc, MutexGuard};

use cairn_core::keymap;
use cairn_core::session::Session;
use cairn_core::suggest::{LineHint, Take};
use cairn_core::terminal::{
    Cell, CellPosition, CellSide, CellWidth, CursorShape, MouseAction, MouseButton, MouseReporting,
    Scroll, SelectionKind, Snapshot, Terminal, TerminalSize, encode_mouse, encode_wheel,
};
use cairn_core::theme::Theme;
use eframe::egui::text::LayoutJob;
use eframe::egui::{
    self, Color32, CornerRadius, CursorIcon, Event, EventFilter, Galley, IMEPurpose, Id, Mesh,
    Modifiers, MouseWheelUnit, Painter, PointerButton, Pos2, Rect, Role, Sense, Stroke, StrokeKind,
    TextFormat, Ui, Vec2, WidgetInfo, pos2, vec2,
};

use crate::style;

/// Lines of history per notch of a mouse wheel.
const LINES_PER_NOTCH: f32 = 3.0;
/// How often dragging past the edge scrolls, in seconds.
const DRAG_SCROLL_INTERVAL: f64 = 0.05;

/// What the view needs from a session.
pub trait TerminalHost {
    /// The terminal. Do not hold on to it: output waits meanwhile.
    fn terminal(&self) -> MutexGuard<'_, Terminal>;
    /// Sends bytes to the shell.
    fn send(&self, input: Vec<u8>);
    /// Changes the size of the terminal here and on the server.
    fn resize(&self, size: TerminalSize);
    /// What to show at the line that is being typed.
    fn line_hint(&self) -> LineHint;
    /// Types what is suggested. Returns whether there was anything.
    fn take_suggestion(&self, take: Take) -> bool;
}

impl TerminalHost for Session {
    fn terminal(&self) -> MutexGuard<'_, Terminal> {
        Session::terminal(self)
    }

    fn send(&self, input: Vec<u8>) {
        Session::send(self, input);
    }

    fn resize(&self, size: TerminalSize) {
        Session::resize(self, size);
    }

    fn line_hint(&self) -> LineHint {
        Session::line_hint(self)
    }

    fn take_suggestion(&self, take: Take) -> bool {
        Session::take_suggestion(self, take)
    }
}

/// The id of the terminal, which decides where key presses go.
pub fn id() -> Id {
    Id::unique("terminal")
}

/// The size of one cell of the grid, in whole physical pixels.
pub fn cell_size(ctx: &egui::Context, theme: &Theme, zoom: f32) -> Vec2 {
    let size = theme.typography.terminal * zoom;
    let advance = ctx.fonts_mut(|fonts| fonts.glyph_width(&style::terminal_font(size, false), 'M'));
    let ppp = ctx.pixels_per_point();
    let whole = |points: f32| (points * ppp).round().max(1.0) / ppp;
    vec2(
        whole(advance),
        whole(size * theme.typography.terminal_line_height),
    )
}

/// How many cells fit in `area`, or `None` if not even one does.
pub fn grid_size(area: Vec2, cell: Vec2) -> Option<TerminalSize> {
    // A little slack for rounding errors in an area that fits exactly.
    let count = |length: f32, cell: f32| (length / cell + 0.001).floor();
    let columns = count(area.x, cell.x);
    let rows = count(area.y, cell.y);
    let fits = columns >= 1.0 && rows >= 1.0;
    // `as` saturates, and no screen is that large.
    fits.then(|| TerminalSize::new(columns as u16, rows as u16))
}

/// The state of the widget between frames.
#[derive(Default)]
pub struct TerminalView {
    /// Reused, so that a frame does not allocate the whole screen.
    snapshot: Snapshot,
    /// What is shown at the line that is being typed.
    hint: LineHint,
    glyphs: Glyphs,
    /// A selection is being dragged.
    selecting: bool,
    /// Wheel movement that does not add up to a line yet.
    wheel: f32,
    drag_scrolled_at: f64,
    /// The buttons whose press the remote program knows of, the last one last.
    reported: Vec<MouseButton>,
    /// The cell the pointer was last over.
    pointer_cell: CellPosition,
}

/// Where the grid is on the screen.
#[derive(Clone, Copy)]
struct Grid {
    origin: Pos2,
    cell: Vec2,
    size: TerminalSize,
}

impl Grid {
    fn rect(&self, column: usize, row: usize, columns: usize) -> Rect {
        let min = self.origin + vec2(column as f32 * self.cell.x, row as f32 * self.cell.y);
        Rect::from_min_size(min, vec2(columns as f32 * self.cell.x, self.cell.y))
    }

    /// The cell and the half of it closest to `pointer`.
    fn cell_at(&self, pointer: Pos2) -> (CellPosition, CellSide) {
        let offset = pointer - self.origin;
        let last_column = f32::from(self.size.columns() - 1);
        let column = (offset.x / self.cell.x).floor();
        let row = (offset.y / self.cell.y)
            .floor()
            .clamp(0.0, f32::from(self.size.rows() - 1));
        let side = if column < 0.0 {
            CellSide::Left
        } else if column > last_column || offset.x - column * self.cell.x >= self.cell.x / 2.0 {
            CellSide::Right
        } else {
            CellSide::Left
        };
        let position = CellPosition {
            column: column.clamp(0.0, last_column) as u16,
            row: row as u16,
        };
        (position, side)
    }
}

/// What the view is asked to do besides drawing.
#[derive(Clone, Copy)]
pub struct ViewState {
    /// The factor on the font size.
    pub zoom: f32,
    /// Take the keyboard focus now.
    pub take_focus: bool,
    /// The shell is running.
    pub live: bool,
    /// Nothing is on top of the terminal, so the mouse is for what is in it.
    pub in_front: bool,
}

impl TerminalView {
    /// Fills the rest of `ui` with the terminal of `host`.
    pub fn show(&mut self, ui: &mut Ui, theme: &Theme, host: &dyn TerminalHost, state: ViewState) {
        let rect = ui.available_rect_before_wrap();
        ui.allocate_rect(rect, Sense::hover());
        let response = ui.interact(rect, id(), Sense::click_and_drag());
        let area = rect.shrink(theme.spacing.s);
        let cell = cell_size(ui.ctx(), theme, state.zoom);

        if let Some(size) = grid_size(area.size(), cell) {
            let current = host.terminal().size();
            if size != current {
                host.resize(size);
            }
        }
        if state.take_focus {
            response.request_focus();
            ui.ctx().request_repaint();
        }

        let ppp = ui.ctx().pixels_per_point();
        let grid = Grid {
            origin: ((area.min.to_vec2() * ppp).round() / ppp).to_pos2(),
            cell,
            size: host.terminal().size(),
        };
        let reports = state.live && host.terminal().input_modes().mouse != MouseReporting::Off;
        if !(reports && state.in_front) {
            self.release_buttons(host);
        }
        // Shift keeps the mouse for Cairn. A selection goes on until its end.
        let shift = ui.input(|input| input.modifiers.shift);
        let is_theirs = reports && state.in_front && !shift && !self.selecting;
        if is_theirs || !self.reported.is_empty() {
            self.report_mouse(ui, &response, host, grid);
        } else {
            self.mouse(ui, &response, host, grid, area);
        }
        self.wheel(ui, &response, host, grid, is_theirs);

        // The lock is released before anything is drawn.
        host.terminal().snapshot(&mut self.snapshot);

        let focused = response.has_focus();
        if response.gained_focus() {
            // The focus can only be locked from the next frame on.
            ui.ctx().request_repaint();
        }
        let active = focused && state.live && ui.input(|input| input.focused);
        self.hint = if focused && state.live && state.in_front {
            host.line_hint()
        } else {
            LineHint::default()
        };
        let painter = ui.painter_at(rect);
        let font_size = theme.typography.terminal * state.zoom;
        self.paint(&painter, theme, grid, rect, font_size, active);

        response.widget_info(|| {
            let mut info = WidgetInfo::labeled(Role::Terminal, ui.is_enabled(), "Terminal");
            info.current_text_value = Some(visible_text(&self.snapshot));
            info
        });
        if focused {
            // While the shell runs these keys are its own, and not for moving
            // the focus. The filter stays until it is replaced.
            let lock = state.live;
            ui.memory_mut(|memory| {
                memory.set_focus_lock_filter(
                    response.id,
                    EventFilter {
                        tab: lock,
                        horizontal_arrows: lock,
                        vertical_arrows: lock,
                        escape: lock,
                    },
                );
            });
        }
        if focused && state.live {
            let cursor_rect = self.snapshot.cursor().map_or(rect, |cursor| {
                let position = cursor.position;
                grid.rect(position.column.into(), position.row.into(), 1)
            });
            // Lets input methods compose text for the terminal.
            ui.output_mut(|output| {
                output.ime = Some(egui::output::IMEOutput {
                    purpose: IMEPurpose::Terminal,
                    rect,
                    cursor_rect,
                    should_interrupt_composition: false,
                });
            });
        }
        response.on_hover_cursor(if is_theirs {
            CursorIcon::Default
        } else {
            CursorIcon::Text
        });
    }

    /// Tells the program that every button is up which it still thinks is down. For
    /// when the terminal goes out of view.
    pub fn release_buttons(&mut self, host: &dyn TerminalHost) {
        if self.reported.is_empty() {
            return;
        }
        let modes = host.terminal().input_modes();
        let position = host.terminal().program_cell(self.pointer_cell);
        for button in std::mem::take(&mut self.reported) {
            let action = MouseAction::Release(button);
            let held = keymap::Modifiers::default();
            if let Some(bytes) = encode_mouse(action, position, held, modes) {
                host.send(bytes);
            }
        }
    }

    /// Sends what the mouse does to the program, in the order it happened.
    fn report_mouse(
        &mut self,
        ui: &Ui,
        response: &egui::Response,
        host: &dyn TerminalHost,
        grid: Grid,
    ) {
        let modes = host.terminal().input_modes();
        let is_over = response.contains_pointer();
        let (events, held) = ui.input(|input| (input.events.clone(), input.modifiers));
        let send = |action, position, held| {
            let position = host.terminal().program_cell(position);
            if let Some(bytes) = encode_mouse(action, position, modifiers(held), modes) {
                host.send(bytes);
            }
        };
        for event in events {
            match event {
                Event::PointerMoved(pointer) => {
                    let position = grid.cell_at(pointer).0;
                    let is_new = position != self.pointer_cell;
                    if is_new && (is_over || !self.reported.is_empty()) {
                        self.pointer_cell = position;
                        let button = self.reported.last().copied();
                        send(MouseAction::Move(button), position, held);
                    }
                }
                Event::PointerButton {
                    pos,
                    button,
                    pressed,
                    modifiers,
                } => {
                    let Some(button) = mouse_button(button) else {
                        continue;
                    };
                    let position = grid.cell_at(pos).0;
                    let known = self.reported.iter().position(|known| *known == button);
                    match (pressed, known) {
                        (true, None) if is_over => {
                            response.request_focus();
                            host.terminal().clear_selection();
                            self.reported.push(button);
                            self.pointer_cell = position;
                            send(MouseAction::Press(button), position, modifiers);
                        }
                        (false, Some(index)) => {
                            self.reported.remove(index);
                            self.pointer_cell = position;
                            send(MouseAction::Release(button), position, modifiers);
                        }
                        _ => {}
                    }
                }
                _ => {}
            }
        }
    }

    fn mouse(
        &mut self,
        ui: &Ui,
        response: &egui::Response,
        host: &dyn TerminalHost,
        grid: Grid,
        area: Rect,
    ) {
        let (pressed, down, pointer, shift, time) = ui.input(|input| {
            (
                input.pointer.primary_pressed(),
                input.pointer.primary_down(),
                input.pointer.interact_pos(),
                input.modifiers.shift,
                input.time,
            )
        });
        let Some(pointer) = pointer else {
            self.selecting = false;
            return;
        };
        let (position, side) = grid.cell_at(pointer);

        if pressed && response.contains_pointer() {
            response.request_focus();
            self.selecting = true;
            let mut terminal = host.terminal();
            if shift && terminal.has_selection() {
                terminal.extend_selection(position, side);
            } else {
                // Empty until the pointer moves, so a plain click clears.
                terminal.start_selection(SelectionKind::Characters, position, side);
            }
            return;
        }

        let kind = if response.triple_clicked() {
            Some(SelectionKind::Lines)
        } else if response.double_clicked() {
            Some(SelectionKind::Words)
        } else {
            None
        };
        if let Some(kind) = kind {
            self.selecting = false;
            host.terminal().start_selection(kind, position, side);
            // The selection was made after the frame was asked for.
            ui.ctx().request_repaint();
            return;
        }

        if !down {
            self.selecting = false;
        }
        if !self.selecting || !response.dragged() {
            return;
        }
        let mut terminal = host.terminal();
        let past = if pointer.y < area.top() {
            1
        } else if pointer.y > area.bottom() {
            -1
        } else {
            0
        };
        if past != 0 {
            if time - self.drag_scrolled_at >= DRAG_SCROLL_INTERVAL {
                self.drag_scrolled_at = time;
                terminal.scroll(Scroll::Lines(past));
            }
            // The pointer may rest outside, which brings no new input.
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_secs_f64(DRAG_SCROLL_INTERVAL));
        }
        terminal.extend_selection(position, side);
    }

    /// With `reports`, the wheel is for the program.
    fn wheel(
        &mut self,
        ui: &Ui,
        response: &egui::Response,
        host: &dyn TerminalHost,
        grid: Grid,
        reports: bool,
    ) {
        if !response.contains_pointer() {
            return;
        }
        // Programs scroll several lines for each report themselves.
        let per_notch = if reports { 1.0 } else { LINES_PER_NOTCH };
        let moved: f32 = ui.input(|input| {
            input
                .events
                .iter()
                .filter_map(|event| match event {
                    Event::MouseWheel { unit, delta, .. } => Some(match unit {
                        MouseWheelUnit::Line => delta.y * per_notch,
                        MouseWheelUnit::Point => delta.y / grid.cell.y,
                        MouseWheelUnit::Page => delta.y * f32::from(grid.size.rows()),
                    }),
                    _ => None,
                })
                .sum()
        });
        self.wheel += moved;
        let lines = self.wheel.trunc();
        if lines == 0.0 {
            return;
        }
        self.wheel -= lines;
        // `as` saturates.
        let lines = lines as i32;

        let modes = host.terminal().input_modes();
        if reports {
            let position = response
                .hover_pos()
                .map_or(self.pointer_cell, |pointer| grid.cell_at(pointer).0);
            let held = modifiers(ui.input(|input| input.modifiers));
            if let Some(bytes) = encode_wheel(lines, position, held, modes) {
                host.send(bytes);
            }
            return;
        }
        let nowhere = CellPosition::default();
        let held = keymap::Modifiers::default();
        match encode_wheel(lines, nowhere, held, modes.without_mouse()) {
            Some(bytes) => host.send(bytes),
            None => host.terminal().scroll(Scroll::Lines(lines)),
        }
    }

    fn paint(
        &mut self,
        painter: &Painter,
        theme: &Theme,
        grid: Grid,
        rect: Rect,
        font_size: f32,
        active: bool,
    ) {
        let (snapshot, hint) = (&self.snapshot, &self.hint);
        let background = style::color(snapshot.background());
        // As round as the card that it lies on.
        painter.rect_filled(rect, style::card_radius(theme), background);

        // All backgrounds before any text, so that no background covers the
        // parts of a glyph that reach into the next row.
        let mut backgrounds = Mesh::default();
        for (row, cells) in snapshot.rows().enumerate() {
            fill_runs(&mut backgrounds, grid, row, cells, |cell| {
                cell.background.map(style::color)
            });
        }
        painter.add(backgrounds);

        // Glyphs are cached for one frame only: egui may rebuild its font
        // texture between frames.
        self.glyphs.start(grid.cell, font_size);
        // Underlines grow with the text.
        let ppp = painter.pixels_per_point();
        let zoom = font_size / theme.typography.terminal;
        let line = (theme.size.border * zoom * ppp).round().max(1.0) / ppp;
        for (row, cells) in snapshot.rows().enumerate() {
            for (column, cell) in cells.iter().enumerate() {
                if cell.width == CellWidth::Spacer {
                    continue;
                }
                let area = grid.rect(column, row, span(cell));
                let is_unknown = hint.unknown.iter().any(|unknown| {
                    usize::from(unknown.row) == row && usize::from(unknown.column) == column
                });
                let color = if is_unknown {
                    style::color(theme.color.status.danger)
                } else {
                    style::color(cell.foreground)
                };
                self.glyphs.draw(painter, area, cell, color);
                let decorations = [
                    // The line is for who does not see the difference in color.
                    (
                        cell.style.underline || is_unknown,
                        area.bottom() - line * 2.0,
                    ),
                    (cell.style.strikethrough, area.center().y),
                ];
                for (wanted, top) in decorations {
                    if wanted {
                        let bar =
                            Rect::from_min_size(pos2(area.left(), top), vec2(area.width(), line));
                        painter.rect_filled(bar, CornerRadius::ZERO, color);
                    }
                }
            }
        }

        let selection = style::color(theme.color.terminal.selection);
        let mut selected = Mesh::default();
        for (row, cells) in snapshot.rows().enumerate() {
            fill_runs(&mut selected, grid, row, cells, |cell| {
                cell.selected.then_some(selection)
            });
        }
        painter.add(selected);

        let suggested = hint
            .suggestion
            .as_deref()
            .map_or_else(Vec::new, |text| suggested_cells(snapshot, text));
        let ghost = style::color(theme.color.text.muted);
        for (column, row, cell) in &suggested {
            let area = grid.rect(*column, *row, 1);
            self.glyphs.draw(painter, area, cell, ghost);
        }

        if let Some(cursor) = snapshot.cursor() {
            let row = usize::from(cursor.position.row);
            let column = usize::from(cursor.position.column);
            let cell = snapshot.row(cursor.position.row).get(column);
            if let Some(cell) = cell {
                let area = grid.rect(column, row, span(cell));
                let color = style::color(cursor.color);
                let thickness = theme.size.focus_ring;
                if !active {
                    painter.rect_stroke(
                        area,
                        CornerRadius::ZERO,
                        Stroke::new(theme.size.border, color),
                        StrokeKind::Inside,
                    );
                } else {
                    match cursor.shape {
                        CursorShape::Block => {
                            painter.rect_filled(area, CornerRadius::ZERO, color);
                            let under = cell.background.map_or(background, style::color);
                            // The cursor lies on the first character of a suggestion.
                            let cell = suggested.first().map_or(cell, |(.., first)| first);
                            self.glyphs.draw(painter, area, cell, under);
                        }
                        CursorShape::Underline => {
                            let mut bar = area;
                            bar.min.y = bar.max.y - thickness;
                            painter.rect_filled(bar, CornerRadius::ZERO, color);
                        }
                        CursorShape::Beam => {
                            let mut bar = area;
                            bar.max.x = bar.min.x + thickness;
                            painter.rect_filled(bar, CornerRadius::ZERO, color);
                        }
                    }
                }
            }
        }

        if snapshot.scrolled_lines() > 0 {
            scroll_indicator(painter, theme, snapshot, rect);
        }
    }
}

/// Where the characters of a suggestion go: after the cursor, up to the end of the row
/// or to what is there already.
fn suggested_cells(snapshot: &Snapshot, text: &str) -> Vec<(usize, usize, Cell)> {
    let Some(cursor) = snapshot.cursor() else {
        return Vec::new();
    };
    let row = snapshot.row(cursor.position.row);
    let free = row
        .iter()
        .enumerate()
        .skip(usize::from(cursor.position.column))
        .take_while(|(_, cell)| cell.character == ' ' && cell.width == CellWidth::Single);
    text.chars()
        // A wide character would need two cells. That is rare in a command.
        .take_while(|character| *character == ' ' || !character.is_whitespace())
        .zip(free)
        .map(|(character, (column, cell))| {
            let cell = Cell {
                character,
                combining: None,
                ..cell.clone()
            };
            (column, usize::from(cursor.position.row), cell)
        })
        .collect()
}

/// The buttons that programs can hear of.
fn mouse_button(button: PointerButton) -> Option<MouseButton> {
    match button {
        PointerButton::Primary => Some(MouseButton::Left),
        PointerButton::Middle => Some(MouseButton::Middle),
        PointerButton::Secondary => Some(MouseButton::Right),
        PointerButton::Extra1 | PointerButton::Extra2 => None,
    }
}

fn modifiers(held: Modifiers) -> keymap::Modifiers {
    keymap::Modifiers {
        ctrl: held.ctrl,
        alt: held.alt,
        shift: held.shift,
        cmd: held.mac_cmd,
    }
}

/// How many columns the cell covers.
fn span(cell: &Cell) -> usize {
    if cell.width == CellWidth::Wide { 2 } else { 1 }
}

/// Fills neighboring cells of one color with a single rectangle. The rectangles
/// lie on whole pixels, so they need no smoothed edges, and one mesh is much
/// cheaper than a shape for each.
fn fill_runs(
    mesh: &mut Mesh,
    grid: Grid,
    row: usize,
    cells: &[Cell],
    color_of: impl Fn(&Cell) -> Option<Color32>,
) {
    let mut start = 0;
    let mut running = None;
    let colors = cells.iter().map(color_of).chain([None]);
    for (column, color) in colors.enumerate() {
        if color == running {
            continue;
        }
        if let Some(fill) = running {
            mesh.add_colored_rect(grid.rect(start, row, column - start), fill);
        }
        start = column;
        running = color;
    }
}

/// Lays out every distinct character once per frame and places it cell by cell,
/// which keeps every glyph on the grid, keeps the font from joining characters
/// into ligatures, and makes the cost independent of how colorful the text is.
#[derive(Default)]
struct Glyphs {
    galleys: HashMap<(char, bool, bool), Arc<Galley>>,
    cell: Vec2,
    font_size: f32,
}

impl Glyphs {
    /// Begins a frame.
    fn start(&mut self, cell: Vec2, font_size: f32) {
        // Nothing of the last frame is kept, only the memory of the map.
        self.galleys.clear();
        self.cell = cell;
        self.font_size = font_size;
    }

    fn layout(&self, painter: &Painter, text: String, bold: bool, italic: bool) -> Arc<Galley> {
        let format = TextFormat {
            font_id: style::terminal_font(self.font_size, bold),
            line_height: Some(self.cell.y),
            // Replaced by the color given when the glyph is painted.
            color: Color32::PLACEHOLDER,
            italics: italic,
            ..Default::default()
        };
        painter.layout_job(LayoutJob::single_section(text, format))
    }

    /// Draws the character of `cell` into `area`.
    fn draw(&mut self, painter: &Painter, area: Rect, cell: &Cell, color: Color32) {
        if block_element(painter, area, cell.character, color) {
            return;
        }
        if cell.character == ' ' && cell.combining.is_none() {
            return;
        }
        let (bold, italic) = (cell.style.bold, cell.style.italic);
        let galley = match &cell.combining {
            Some(marks) => {
                let text = format!("{}{marks}", cell.character);
                self.layout(painter, text, bold, italic)
            }
            None => {
                let key = (cell.character, bold, italic);
                match self.galleys.get(&key) {
                    Some(galley) => Arc::clone(galley),
                    None => {
                        let text = cell.character.to_string();
                        let galley = self.layout(painter, text, bold, italic);
                        self.galleys.insert(key, Arc::clone(&galley));
                        galley
                    }
                }
            }
        };
        // Glyphs of the terminal font are as wide as a cell, give or take
        // rounding. Others, from fallback fonts, are centered.
        let spare = area.width() - galley.size().x;
        let offset = if spare.abs() < 1.0 { 0.0 } else { spare / 2.0 };
        let ppp = painter.pixels_per_point();
        let x = ((area.left() + offset) * ppp).round() / ppp;
        painter.galley(pos2(x, area.top()), galley, color);
    }
}

/// Draws the block elements U+2580 to U+259F as shapes, which fill their cells
/// exactly whatever the font size. Returns whether `character` is one.
fn block_element(painter: &Painter, area: Rect, character: char, color: Color32) -> bool {
    let code = u32::from(character);
    if !(0x2580..=0x259F).contains(&code) {
        return false;
    }
    let ppp = painter.pixels_per_point();
    let snap = |value: f32| (value * ppp).round() / ppp;
    // Fractions of the cell: left, top, right, bottom.
    let fill = |[left, top, right, bottom]: [f32; 4], color: Color32| {
        let part = Rect::from_min_max(
            pos2(
                snap(area.left() + area.width() * left),
                snap(area.top() + area.height() * top),
            ),
            pos2(
                snap(area.left() + area.width() * right),
                snap(area.top() + area.height() * bottom),
            ),
        );
        painter.rect_filled(part, CornerRadius::ZERO, color);
    };
    let eighth = |count: u32| count as f32 / 8.0;

    const FULL: [f32; 4] = [0.0, 0.0, 1.0, 1.0];
    const UPPER_LEFT: [f32; 4] = [0.0, 0.0, 0.5, 0.5];
    const UPPER_RIGHT: [f32; 4] = [0.5, 0.0, 1.0, 0.5];
    const LOWER_LEFT: [f32; 4] = [0.0, 0.5, 0.5, 1.0];
    const LOWER_RIGHT: [f32; 4] = [0.5, 0.5, 1.0, 1.0];

    let quadrants: &[[f32; 4]] = match code {
        0x2580 => &[[0.0, 0.0, 1.0, 0.5]],
        // One to eight eighths from the bottom.
        0x2581..=0x2588 => {
            fill([0.0, 1.0 - eighth(code - 0x2580), 1.0, 1.0], color);
            &[]
        }
        // Seven to one eighths from the left.
        0x2589..=0x258F => {
            fill([0.0, 0.0, eighth(0x2590 - code), 1.0], color);
            &[]
        }
        0x2590 => &[[0.5, 0.0, 1.0, 1.0]],
        // Light, medium, and dark shade.
        0x2591..=0x2593 => {
            fill(FULL, color.gamma_multiply((code - 0x2590) as f32 / 4.0));
            &[]
        }
        0x2594 => &[[0.0, 0.0, 1.0, 0.125]],
        0x2595 => &[[0.875, 0.0, 1.0, 1.0]],
        0x2596 => &[LOWER_LEFT],
        0x2597 => &[LOWER_RIGHT],
        0x2598 => &[UPPER_LEFT],
        0x2599 => &[UPPER_LEFT, LOWER_LEFT, LOWER_RIGHT],
        0x259A => &[UPPER_LEFT, LOWER_RIGHT],
        0x259B => &[UPPER_LEFT, UPPER_RIGHT, LOWER_LEFT],
        0x259C => &[UPPER_LEFT, UPPER_RIGHT, LOWER_RIGHT],
        0x259D => &[UPPER_RIGHT],
        0x259E => &[UPPER_RIGHT, LOWER_LEFT],
        _ => &[UPPER_RIGHT, LOWER_LEFT, LOWER_RIGHT],
    };
    for &part in quadrants {
        fill(part, color);
    }
    true
}

/// A thin bar at the right edge that shows where the view is in the history.
fn scroll_indicator(painter: &Painter, theme: &Theme, snapshot: &Snapshot, rect: Rect) {
    let rows = f32::from(snapshot.size().rows());
    // Far below the precision limit of f32.
    let history = snapshot.history_lines() as f32;
    let above = history - snapshot.scrolled_lines() as f32;
    let total = history + rows;
    let length = (rect.height() * rows / total).max(theme.size.control_height / 2.0);
    let top = rect.top() + (rect.height() - length) * above / history.max(1.0);
    let bar = Rect::from_min_size(
        pos2(rect.right() - theme.spacing.xs, top),
        vec2(theme.spacing.xs, length),
    );
    painter.rect_filled(
        bar,
        CornerRadius::from(theme.radius.s),
        style::color(theme.color.border.control),
    );
}

/// The text on the screen, for screen readers.
fn visible_text(snapshot: &Snapshot) -> String {
    let mut text = String::new();
    for cells in snapshot.rows() {
        for cell in cells {
            if cell.width != CellWidth::Spacer {
                text.push(cell.character);
                text.push_str(cell.combining.as_deref().unwrap_or_default());
            }
        }
        text.truncate(text.trim_end_matches(' ').len());
        text.push('\n');
    }
    text.truncate(text.trim_end().len());
    text
}

#[cfg(test)]
mod tests;
