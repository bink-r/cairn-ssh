//! The editor for custom keybinding presets on the "Settings" screen: the
//! buttons next to the preset selector, the row to name a preset, and the list
//! of bindings with its key recorder. It changes no files itself; what the user
//! asks for is returned as a [`Request`].

use cairn_core::keymap::{
    Action, Binding, Condition, KeyChord, Keymap, KeymapCatalog, KeymapError, PresetId,
};
use cairn_core::theme::Theme;
use eframe::egui::{
    self, Align, Align2, CornerRadius, CursorIcon, EventFilter, Id, Key, Layout, Response,
    RichText, Role, Sense, StrokeKind, TextEdit, TextStyle, Ui, UiBuilder, WidgetInfo, vec2,
};

use crate::icon::Icon;
use crate::{errors, style, widgets};

/// A change to the presets the user asked for. All but the deleting itself
/// concern the active preset.
#[derive(Debug)]
pub enum Request {
    /// Make a copy with this name and use it.
    Create(String),
    /// Give the preset this name.
    Rename(String),
    /// Ask whether the preset should be deleted.
    AskDelete,
    /// Add a binding, taking the chord from the bindings `taken`.
    Bind {
        binding: Binding,
        taken: Vec<Binding>,
    },
    /// Remove a binding.
    Unbind { chord: KeyChord, when: Condition },
}

/// What is open in the editor.
#[derive(Debug, Default)]
pub struct PresetEditor {
    /// The preset that the open rows belong to.
    preset: Option<PresetId>,
    naming: Option<Naming>,
    recorder: Option<Recorder>,
    /// The preset the user is asked about deleting.
    pub pending_delete: Option<PresetId>,
    /// The button that gets the focus back after a row has closed.
    return_focus: Option<Opener>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Opener {
    Copy,
    Rename,
    Add(Action),
}

/// The row with the name of a new or renamed preset.
#[derive(Debug)]
struct Naming {
    /// Whether it renames the preset instead of copying it.
    rename: bool,
    name: String,
    error: Option<String>,
    /// True until it has been shown once.
    opened: bool,
}

/// The field where a new binding is pressed.
#[derive(Debug)]
struct Recorder {
    action: Action,
    chord: Option<KeyChord>,
    when: Condition,
    /// Why saving failed.
    error: Option<String>,
    /// True until it has been shown once.
    opened: bool,
}

/// Whether the recorded chord can be bound.
enum Verdict {
    Free,
    /// Other actions have it; saving takes it away from them.
    Taken(Vec<Binding>),
    Refused(String),
}

/// The id of the recorder field, which decides where key presses go.
pub fn recorder_id() -> Id {
    Id::unique("key-recorder")
}

impl PresetEditor {
    /// Closes everything that is open.
    pub fn close(&mut self) {
        *self = Self::default();
    }

    /// Closes what belongs to another preset than `active`.
    pub fn follow(&mut self, active: &PresetId) {
        if self.preset.as_ref() != Some(active) {
            self.close();
            self.preset = Some(active.clone());
        }
    }

    /// Records a chord pressed in the recorder.
    pub fn record(&mut self, chord: KeyChord) {
        if let Some(recorder) = &mut self.recorder {
            recorder.chord = Some(chord);
            recorder.error = None;
        }
    }

    /// Closes the rows after what they asked for has been done.
    pub fn done(&mut self) {
        if let Some(naming) = self.naming.take() {
            self.return_focus = Some(if naming.rename {
                Opener::Rename
            } else {
                Opener::Copy
            });
        }
        if let Some(recorder) = self.recorder.take() {
            self.return_focus = Some(Opener::Add(recorder.action));
        }
    }

    /// Shows why the preset could not be named.
    pub fn naming_failed(&mut self, error: String) {
        if let Some(naming) = &mut self.naming {
            naming.error = Some(error);
        }
    }

    /// Shows why the binding could not be saved.
    pub fn recorder_failed(&mut self, error: String) {
        if let Some(recorder) = &mut self.recorder {
            recorder.error = Some(error);
        }
    }

    /// The buttons that go next to the preset selector.
    pub fn buttons(
        &mut self,
        ui: &mut Ui,
        theme: &Theme,
        catalog: &KeymapCatalog,
        keymap: &Keymap,
        custom: bool,
    ) -> Option<Request> {
        let copy = widgets::button(ui, theme, Icon::Copy, "Make a copy");
        self.follow_focus(&copy, Opener::Copy);
        if copy.clicked() {
            self.open_naming(false, catalog.name_for_copy(keymap));
        }
        if !custom {
            return None;
        }
        let rename = widgets::button(ui, theme, Icon::Rename, "Rename");
        self.follow_focus(&rename, Opener::Rename);
        if rename.clicked() {
            self.open_naming(true, keymap.label().to_owned());
        }
        let delete = widgets::button(ui, theme, Icon::Delete, "Delete");
        self.follow_focus(&delete, None);
        delete.clicked().then_some(Request::AskDelete)
    }

    fn open_naming(&mut self, rename: bool, name: String) {
        self.naming = Some(Naming {
            rename,
            name,
            error: None,
            opened: true,
        });
    }

    /// Scrolls to a button that gets the focus, and gives the focus back to the
    /// button that opened a row.
    fn follow_focus(&mut self, button: &Response, opener: impl Into<Option<Opener>>) {
        let opener = opener.into();
        if opener.is_some() && self.return_focus == opener {
            self.return_focus = None;
            button.request_focus();
        }
        if button.gained_focus() {
            button.scroll_to_me(None);
        }
    }

    /// The row to name a preset, if it is open.
    pub fn naming_row(&mut self, ui: &mut Ui, theme: &Theme) -> Option<Request> {
        let naming = self.naming.as_mut()?;
        let mut submitted = false;
        let mut cancelled = false;
        // An id of its own, so that the rows below keep theirs.
        let builder = UiBuilder::new().scope_id(Id::unique("preset-name"));
        ui.scope_builder(builder, |ui| {
            ui.horizontal(|ui| {
                let label = ui.label("Name");
                let edit = TextEdit::singleline(&mut naming.name).desired_width(f32::INFINITY);
                let field = ui.add(edit).labelled_by(label.id);
                if naming.opened {
                    naming.opened = false;
                    field.request_focus();
                    field.scroll_to_me(None);
                }
                submitted = field.lost_focus() && ui.input(|input| input.key_pressed(Key::Enter));
            });
            if let Some(error) = &naming.error {
                let color = ui.visuals().error_fg_color;
                widgets::message_label(ui, theme, RichText::new(error).color(color));
            }
            ui.horizontal(|ui| {
                let agree = if naming.rename { "Save" } else { "Create" };
                submitted |= widgets::accent_button(ui, theme, None, agree).clicked();
                cancelled = widgets::button(ui, theme, None, "Cancel").clicked();
            });
        });

        if cancelled {
            self.done();
            ui.ctx().request_repaint();
            return None;
        }
        submitted.then(|| {
            let name = naming.name.clone();
            if naming.rename {
                Request::Rename(name)
            } else {
                Request::Create(name)
            }
        })
    }

    /// Every action with its key combinations. Combinations that share a
    /// condition share a line, which wraps when the window is narrow. Those of
    /// a custom preset can be removed and added.
    pub fn bindings(
        &mut self,
        ui: &mut Ui,
        theme: &Theme,
        keymap: &Keymap,
        custom: bool,
    ) -> Option<Request> {
        if !custom {
            widgets::secondary(
                ui,
                theme,
                "Built-in presets cannot be changed. Make a copy to change the keys.",
            );
        }
        let font = TextStyle::Body.resolve(ui.style());
        let color = ui.visuals().text_color();
        let label_width = Action::ALL
            .iter()
            .map(|action| {
                let label = action.label().to_owned();
                ui.painter()
                    .layout_no_wrap(label, font.clone(), color)
                    .size()
                    .x
            })
            .fold(0.0, f32::max)
            + theme.spacing.l;

        let mut request = None;
        for &action in Action::ALL {
            // An id of its own, which does not depend on the rows before it.
            let builder = UiBuilder::new().scope_id(Id::unique(("preset-action", action)));
            ui.scope_builder(builder, |ui| {
                ui.separator();
                ui.horizontal_top(|ui| {
                    let row_height = theme.size.control_height;
                    ui.allocate_ui_with_layout(
                        vec2(label_width, row_height),
                        Layout::left_to_right(Align::Center),
                        |ui| {
                            ui.set_min_width(label_width);
                            ui.label(action.label());
                        },
                    );
                    ui.vertical(|ui| {
                        if let Some(asked) = chords(ui, theme, keymap, action, custom) {
                            request = Some(asked);
                        }
                        if custom {
                            self.add_button(ui, theme, action);
                        }
                    });
                });
                if custom && let Some(asked) = self.record_row(ui, theme, keymap, action) {
                    request = Some(asked);
                }
            });
        }
        request
    }

    fn add_button(&mut self, ui: &mut Ui, theme: &Theme, action: Action) {
        let button = widgets::button(ui, theme, Icon::Plus, "Add");
        let name = format!("Add a key for {}", action.label());
        ui.ctx()
            .accesskit_node_builder(button.id, |node| node.set_label(name));
        self.follow_focus(&button, Opener::Add(action));
        if button.clicked() {
            self.recorder = Some(Recorder {
                action,
                chord: None,
                when: Condition::Always,
                error: None,
                opened: true,
            });
        }
    }

    /// The recorder below `action`, if it is open there.
    fn record_row(
        &mut self,
        ui: &mut Ui,
        theme: &Theme,
        keymap: &Keymap,
        action: Action,
    ) -> Option<Request> {
        let recorder = self
            .recorder
            .as_mut()
            .filter(|recorder| recorder.action == action)?;
        let opened = std::mem::take(&mut recorder.opened);
        let top = ui.cursor().min;

        field(ui, theme, recorder, opened);
        ui.horizontal_wrapped(|ui| {
            for (when, text) in [
                (Condition::Always, "Always"),
                (Condition::Selection, "When text is selected"),
                (Condition::NoSelection, "When nothing is selected"),
                (Condition::Suggestion, "When a command is suggested"),
                (Condition::NoFullScreen, "Not in full-screen programs"),
            ] {
                if widgets::radio(ui, theme, &mut recorder.when, when, text).changed() {
                    recorder.error = None;
                }
            }
        });

        let binding = recorder.chord.map(|chord| Binding {
            chord,
            action,
            when: recorder.when,
        });
        let verdict = binding.map(|binding| judge(keymap, binding));
        let error_color = ui.visuals().error_fg_color;
        match &verdict {
            Some(Verdict::Taken(taken)) => {
                let color = ui.visuals().warn_fg_color;
                let text = RichText::new(taken_text(taken)).color(color);
                widgets::message_label(ui, theme, text);
            }
            Some(Verdict::Refused(text)) => {
                widgets::message_label(ui, theme, RichText::new(text).color(error_color));
            }
            Some(Verdict::Free) | None => {}
        }
        if let Some(error) = &recorder.error {
            widgets::message_label(ui, theme, RichText::new(error).color(error_color));
        }
        widgets::secondary(ui, theme, "Tab and Escape cannot be recorded on their own.");

        let taken = match verdict {
            Some(Verdict::Free) => Some(Vec::new()),
            Some(Verdict::Taken(taken)) => Some(taken),
            Some(Verdict::Refused(_)) | None => None,
        };
        let moves = taken.as_ref().is_some_and(|taken| !taken.is_empty());
        let mut saved = false;
        let mut cancelled = false;
        ui.horizontal(|ui| {
            let agree = if moves { "Move it here" } else { "Save" };
            ui.add_enabled_ui(taken.is_some(), |ui| {
                saved = widgets::accent_button(ui, theme, None, agree).clicked();
            });
            cancelled = widgets::button(ui, theme, None, "Cancel").clicked();
        });

        if opened {
            let shown = egui::Rect::from_min_max(top, ui.min_rect().max);
            ui.scroll_to_rect(shown, None);
        }
        if cancelled {
            self.done();
            ui.ctx().request_repaint();
            return None;
        }
        if !saved {
            return None;
        }
        let (binding, taken) = binding.zip(taken)?;
        Some(Request::Bind { binding, taken })
    }
}

/// The focusable field of the recorder. The app puts what is pressed in it
/// into [`PresetEditor::record`].
fn field(ui: &mut Ui, theme: &Theme, recorder: &Recorder, opened: bool) {
    let chord = recorder.chord.map(|chord| chord.to_string());
    let focused = opened || ui.memory(|memory| memory.has_focus(recorder_id()));

    let frame = style::field_frame(theme).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal_wrapped(|ui| match &chord {
            Some(chord) => widgets::key_cap(ui, theme, chord),
            None if focused => {
                ui.label("Press a key combination");
            }
            None => {
                ui.label("Click here, then press keys");
            }
        });
    });

    let response = ui.interact(frame.response.rect, recorder_id(), Sense::click());
    response.widget_info(|| {
        let name = format!("New key for {}", recorder.action.label());
        let mut info = WidgetInfo::labeled(Role::Button, ui.is_enabled(), name);
        info.current_text_value.clone_from(&chord);
        info
    });
    if opened || response.clicked() {
        response.request_focus();
    } else if response.clicked_elsewhere() {
        response.surrender_focus();
    }
    if response.gained_focus() {
        response.scroll_to_me(None);
    }
    if response.has_focus() {
        // As in the key tester: Tab and Escape keep moving the focus.
        ui.memory_mut(|memory| {
            memory.set_focus_lock_filter(
                response.id,
                EventFilter {
                    tab: false,
                    horizontal_arrows: true,
                    vertical_arrows: true,
                    escape: false,
                },
            );
        });
        ui.painter().rect_stroke(
            response.rect,
            CornerRadius::from(theme.radius.s),
            style::focus_ring(theme),
            StrokeKind::Inside,
        );
    }
    response.on_hover_cursor(CursorIcon::PointingHand);
}

/// The combinations of one action. Returns what a remove button asked for.
fn chords(
    ui: &mut Ui,
    theme: &Theme,
    keymap: &Keymap,
    action: Action,
    custom: bool,
) -> Option<Request> {
    let mut request = None;
    if keymap.chords_for(action).next().is_none() {
        ui.horizontal(|ui| widgets::secondary(ui, theme, "Not set"));
    }
    for when in [
        Condition::Always,
        Condition::Selection,
        Condition::NoSelection,
        Condition::Suggestion,
        Condition::NoFullScreen,
    ] {
        let mut bindings = keymap
            .chords_for(action)
            .filter(|binding| binding.when == when)
            .peekable();
        if bindings.peek().is_none() {
            continue;
        }
        ui.horizontal_wrapped(|ui| {
            for binding in bindings {
                let chord = binding.chord.to_string();
                if !custom {
                    widgets::key_cap(ui, theme, &chord);
                    continue;
                }
                if remove_pair(ui, theme, binding, &chord) {
                    request = Some(Request::Unbind {
                        chord: binding.chord,
                        when,
                    });
                }
            }
            if let Some(text) = condition_text(when) {
                ui.label(RichText::new(text).color(style::color(theme.color.text.secondary)));
            }
        });
    }
    request
}

/// A key cap with its remove button, which stay on the same line. Returns
/// whether the button was clicked.
fn remove_pair(ui: &mut Ui, theme: &Theme, binding: &Binding, chord: &str) -> bool {
    let galley = ui.painter().layout_no_wrap(
        chord.to_owned(),
        style::key_font(theme),
        style::color(theme.color.text.secondary),
    );
    let side = galley.size().y + theme.spacing.xs * 2.0;
    let width = galley.size().x + theme.spacing.s * 2.0 + ui.spacing().item_spacing.x + side;
    if ui.available_size_before_wrap().x < width {
        ui.end_row();
    }
    widgets::key_cap(ui, theme, chord);

    let (rect, _) = ui.allocate_exact_size(vec2(side, side), Sense::hover());
    let id = Id::unique(("remove-key", binding.action, binding.chord, binding.when));
    let response = ui.interact(rect, id, Sense::click());
    response.widget_info(|| {
        let mut name = format!("Remove {chord} from {}", binding.action.label());
        if let Some(text) = condition_text(binding.when) {
            name = format!("{name} {text}");
        }
        WidgetInfo::labeled(Role::Button, ui.is_enabled(), name)
    });
    if response.gained_focus() {
        response.scroll_to_me(None);
    }
    let visuals = *ui.style().interact(&response);
    let radius = CornerRadius::from(theme.radius.s);
    let stroke = if response.has_focus() {
        style::focus_ring(theme)
    } else {
        visuals.bg_stroke
    };
    ui.painter().rect(
        rect,
        radius,
        visuals.weak_bg_fill,
        stroke,
        StrokeKind::Inside,
    );
    ui.painter().text(
        rect.center(),
        Align2::CENTER_CENTER,
        "\u{d7}",
        TextStyle::Button.resolve(ui.style()),
        visuals.fg_stroke.color,
    );
    ui.add_space(theme.spacing.s);
    response.on_hover_cursor(CursorIcon::PointingHand).clicked()
}

/// What follows a combination that does not always apply.
fn condition_text(when: Condition) -> Option<&'static str> {
    match when {
        Condition::Always => None,
        Condition::Selection => Some("when text is selected"),
        Condition::NoSelection => Some("when nothing is selected"),
        Condition::Suggestion => Some("when a command is suggested"),
        Condition::NoFullScreen => Some("not in full-screen programs"),
    }
}

/// Asks a copy of the keymap what saving would do.
fn judge(keymap: &Keymap, binding: Binding) -> Verdict {
    let refused = |error: KeymapError| Verdict::Refused(format!("{}.", errors::sentence(&error)));
    match keymap.clone().bind(binding) {
        Ok(()) => Verdict::Free,
        Err(KeymapError::Conflict { .. }) => match keymap.clone().rebind(binding) {
            Ok(removed) => Verdict::Taken(removed),
            Err(error) => refused(error),
        },
        Err(error) => refused(error),
    }
}

/// Names what has a chord. All of `removed` are bindings of the same chord.
fn taken_text(removed: &[Binding]) -> String {
    let chord = removed
        .first()
        .map(|binding| binding.chord.to_string())
        .unwrap_or_default();
    let mut others: Vec<String> = removed
        .iter()
        .map(|binding| match condition_text(binding.when) {
            Some(text) => format!("{} {text}", binding.action.label()),
            None => binding.action.label().to_owned(),
        })
        .collect();
    let last = others.pop().unwrap_or_default();
    let others = if others.is_empty() {
        last
    } else {
        format!("{} and {last}", others.join(", "))
    };
    format!("{chord} is used for {others}.")
}
