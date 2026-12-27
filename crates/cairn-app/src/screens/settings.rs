//! The "Settings" screen. It changes nothing itself apart from the state of the
//! key tester and of the preset editor; what the user asks for is returned as a
//! [`Request`].

use cairn_core::keymap::{Action, KeyChord, KeyContext, Keymap, Platform, PresetId, Resolution};
use cairn_core::settings::ThemeChoice;
use cairn_core::suggest::{CommandOptions, CommandsError};
use cairn_core::theme::Theme;
use eframe::egui::{
    self, ComboBox, CornerRadius, CursorIcon, EventFilter, Id, RichText, Role, Sense, StrokeKind,
    Ui, WidgetInfo,
};

use crate::icon::Icon;
use crate::preferences::Preferences;
use crate::screens::preset_editor::{self, PresetEditor};
use crate::screens::trusted::{self, TrustedServers};
use crate::{errors, style, widgets};

/// Something the user asked for on this screen.
#[derive(Debug)]
pub enum Request {
    /// Use this theme from now on.
    ChooseTheme(ThemeChoice),
    /// Whether anything moves that need not move.
    SetAnimations(bool),
    /// What to suggest and remember at the prompt from now on.
    SetCommands(CommandOptions),
    /// Forget the commands of all servers.
    ForgetCommands,
    /// Use this preset from now on.
    ChoosePreset(PresetId),
    /// Read the custom presets again.
    ReloadPresets,
    /// Something in the editor of custom presets.
    Preset(preset_editor::Request),
    /// Something in the list of trusted servers.
    Trusted(trusted::Request),
}

/// The state of the field where a key combination can be tried.
#[derive(Debug, Default)]
pub struct KeyTester {
    chord: Option<KeyChord>,
    has_selection: bool,
    has_suggestion: bool,
    is_full_screen: bool,
}

impl KeyTester {
    /// Records a chord pressed in the field.
    pub fn press(&mut self, chord: KeyChord) {
        self.chord = Some(chord);
    }
}

/// The id of the key tester field, which decides where key presses go.
pub fn tester_id() -> Id {
    Id::unique("key-tester")
}

/// Shows the screen.
pub fn show(
    ui: &mut Ui,
    theme: &Theme,
    preferences: &Preferences,
    tester: &mut KeyTester,
    editor: &mut PresetEditor,
    servers: &mut TrustedServers,
    commands_problem: Option<&CommandsError>,
) -> Option<Request> {
    widgets::title(ui, "Settings");
    ui.add_space(theme.spacing.l);
    let look = ui.scope(|ui| appearance(ui, theme, preferences)).inner;
    ui.add_space(theme.spacing.l);
    let prompt = ui
        .scope(|ui| commands(ui, theme, preferences, commands_problem))
        .inner;
    ui.add_space(theme.spacing.l);
    widgets::heading(ui, "Keybindings");

    let id = preferences.keymap().id();
    editor.follow(id);
    let custom = !preferences.catalog().is_builtin(id);
    // A scope of its own, so that the widgets below keep their ids when a row
    // opens in it.
    let mut request = ui
        .scope(|ui| preset_selector(ui, theme, preferences, editor, custom))
        .inner;
    ui.add_space(theme.spacing.l);
    if custom_presets(ui, theme, preferences) {
        request = Some(Request::ReloadPresets);
    }
    ui.add_space(theme.spacing.l);
    key_tester(ui, theme, preferences.keymap(), tester);
    ui.add_space(theme.spacing.l);
    let edited = ui
        .scope(|ui| editor.bindings(ui, theme, preferences.keymap(), custom))
        .inner;
    if let Some(asked) = edited {
        request = Some(Request::Preset(asked));
    }
    ui.add_space(theme.spacing.l);
    if let Some(asked) = servers.show(ui, theme) {
        request = Some(Request::Trusted(asked));
    }
    look.or(prompt).or(request)
}

/// What Cairn does at the prompt of the shell.
fn commands(
    ui: &mut Ui,
    theme: &Theme,
    preferences: &Preferences,
    problem: Option<&CommandsError>,
) -> Option<Request> {
    widgets::heading(ui, "Commands");
    let mut options = preferences.commands();
    let before = options;
    widgets::checkbox(ui, theme, &mut options.suggest, "Suggest commands");
    let keys: Vec<String> = preferences
        .keymap()
        .chords_for(Action::TakeSuggestion)
        .map(|binding| binding.chord.to_string())
        .collect();
    let how = if keys.is_empty() {
        "No key takes a suggestion in this preset. Set one below, at \"Take suggestion\"."
            .to_owned()
    } else {
        format!(
            "The rest of a command appears in gray while you type. {} takes it.",
            keys.join(" or ")
        )
    };
    widgets::secondary(ui, theme, &how);
    widgets::checkbox(
        ui,
        theme,
        &mut options.mark_unknown,
        "Show unknown commands in red",
    );
    widgets::checkbox(ui, theme, &mut options.remember, "Remember commands");
    widgets::secondary(
        ui,
        theme,
        "For each saved host apart, and encrypted. Not what begins with a space or seems to hold a \
         password.",
    );
    if let Some(problem) = problem {
        let text = format!(
            "{}. Cairn remembers them only until it closes.",
            errors::sentence(problem)
        );
        let color = ui.visuals().warn_fg_color;
        widgets::message_label(ui, theme, RichText::new(text).color(color));
    }
    widgets::checkbox(
        ui,
        theme,
        &mut options.start_fish,
        "Start fish if the server has it",
    );
    widgets::secondary(
        ui,
        theme,
        "The shell fish suggests commands itself, but does not have the aliases of your own \
         shell. This is for the next connection.",
    );
    if widgets::button(ui, theme, Icon::Delete, "Forget all commands").clicked() {
        return Some(Request::ForgetCommands);
    }
    (options != before).then_some(Request::SetCommands(options))
}

fn appearance(ui: &mut Ui, theme: &Theme, preferences: &Preferences) -> Option<Request> {
    widgets::heading(ui, "Appearance");
    let mut request = None;
    ui.horizontal_wrapped(|ui| {
        ui.label("Theme");
        for choice in ThemeChoice::ALL {
            let label = match choice {
                ThemeChoice::System => "System",
                ThemeChoice::Dark => "Dark",
                ThemeChoice::Light => "Light",
            };
            let mut chosen = preferences.theme();
            if widgets::radio(ui, theme, &mut chosen, choice, label).changed() {
                request = Some(Request::ChooseTheme(choice));
            }
        }
    });
    let mut animations = preferences.animations();
    if widgets::checkbox(ui, theme, &mut animations, "Animations").changed() {
        request = Some(Request::SetAnimations(animations));
    }
    widgets::secondary(
        ui,
        theme,
        "Without animations nothing moves that need not move.",
    );
    request
}

fn preset_selector(
    ui: &mut Ui,
    theme: &Theme,
    preferences: &Preferences,
    editor: &mut PresetEditor,
    custom: bool,
) -> Option<Request> {
    let active = preferences.keymap();
    let mut chosen = None;
    let mut edited = None;
    ui.horizontal_wrapped(|ui| {
        let label = ui.label("Preset");
        ComboBox::from_id_salt("preset")
            .selected_text(active.label())
            .show_ui(ui, |ui| {
                style::menu_widgets(ui, theme);
                for keymap in preferences.catalog().iter() {
                    let selected = keymap.id() == active.id();
                    if ui.selectable_label(selected, keymap.label()).clicked() {
                        chosen = Some(Request::ChoosePreset(keymap.id().clone()));
                    }
                }
            })
            .response
            .labelled_by(label.id);
        edited = editor.buttons(ui, theme, preferences.catalog(), active, custom);
    });
    if let Some(asked) = editor.naming_row(ui, theme) {
        edited = Some(asked);
    }

    if active.uses_cmd() && preferences.platform() != Platform::MacOs {
        let warning = "This preset uses the Cmd key, which only works on a Mac.";
        let color = ui.visuals().warn_fg_color;
        ui.add(egui::Label::new(RichText::new(warning).color(color)).wrap());
    }
    chosen.or(edited.map(Request::Preset))
}

/// Returns whether the user asked to reload.
fn custom_presets(ui: &mut Ui, theme: &Theme, preferences: &Preferences) -> bool {
    let reload = widgets::button(ui, theme, Icon::Reload, "Reload custom presets").clicked();
    let folder = preferences.preset_dir().display();
    widgets::secondary(ui, theme, &format!("Custom presets are read from {folder}"));
    for issue in preferences.issues() {
        let color = ui.visuals().warn_fg_color;
        widgets::message_label(ui, theme, RichText::new(issue).color(color));
    }
    reload
}

fn key_tester(ui: &mut Ui, theme: &Theme, keymap: &Keymap, tester: &mut KeyTester) {
    ui.label("Try a key combination");
    widgets::checkbox(ui, theme, &mut tester.has_selection, "Text is selected");
    widgets::checkbox(
        ui,
        theme,
        &mut tester.has_suggestion,
        "A command is suggested",
    );
    widgets::checkbox(
        ui,
        theme,
        &mut tester.is_full_screen,
        "A program has the whole screen",
    );

    let context = KeyContext {
        has_selection: tester.has_selection,
        has_suggestion: tester.has_suggestion,
        is_full_screen: tester.is_full_screen,
    };
    let result = tester.chord.map(|chord| {
        let meaning = match keymap.resolve(chord, context) {
            Resolution::Action(action) => action.label(),
            Resolution::PassThrough => "Sent to the shell",
        };
        (chord.to_string(), meaning)
    });
    let focused = ui.memory(|memory| memory.has_focus(tester_id()));

    let field = style::field_frame(theme).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal_wrapped(|ui| match &result {
            Some((chord, meaning)) => {
                widgets::key_cap(ui, theme, chord);
                ui.label(*meaning);
            }
            None if focused => {
                ui.label("Press a key combination");
            }
            None => {
                ui.label("Click here, then press keys");
            }
        });
        let hint = "Tab and Shift+Tab move to another control. Escape leaves this field.";
        let color = style::color(theme.color.text.secondary);
        ui.add(egui::Label::new(RichText::new(hint).small().color(color)).wrap());
    });

    let response = ui.interact(field.response.rect, tester_id(), Sense::click());
    response.widget_info(|| {
        let mut info = WidgetInfo::labeled(Role::Button, ui.is_enabled(), "Key tester");
        info.current_text_value = result
            .as_ref()
            .map(|(chord, meaning)| format!("{chord}: {meaning}"));
        info
    });
    if response.clicked() {
        response.request_focus();
    } else if response.clicked_elsewhere() {
        response.surrender_focus();
    }
    if response.gained_focus() {
        response.scroll_to_me(None);
    }
    if response.has_focus() {
        // Arrow keys can be tried here. Tab and Escape keep moving the focus,
        // so that the keyboard is never trapped.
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
