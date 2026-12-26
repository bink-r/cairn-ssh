//! The only place that turns theme tokens into egui types.

use std::sync::Arc;

use cairn_core::settings::ThemeChoice;
use cairn_core::theme::{Color, Theme, ThemeMode};
use eframe::egui::epaint::TextOptions;
use eframe::egui::style::{
    CodeVisuals, GridStyle, HandleShape, ImeComposition, NumericColorSpace, ScrollAnimation,
    ScrollStyle, Selection, Spacing, TableStyle, TextCursorStyle, WidgetVisuals, Widgets,
};
use eframe::egui::{
    self, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Frame, Margin,
    Shadow, Stroke, TextStyle, ThemePreference, Visuals, vec2,
};

const UI_FONT: &str = "IBMPlexSans-Regular";
const HEADING_FONT: &str = "IBMPlexSans-SemiBold";
const TERMINAL_FONT: &str = "JetBrainsMono-Regular";
const TERMINAL_BOLD_FONT: &str = "JetBrainsMono-Bold";
const HEADING_FAMILY: &str = "heading";
const TERMINAL_BOLD_FAMILY: &str = "terminal-bold";
const TITLE_STYLE: &str = "title";

/// The text style of screen titles.
pub fn title_style() -> TextStyle {
    TextStyle::Name(TITLE_STYLE.into())
}

/// Body text that stands out, such as the name of a host.
pub fn strong_font(theme: &Theme) -> FontId {
    FontId::new(
        theme.typography.body,
        FontFamily::Name(HEADING_FAMILY.into()),
    )
}

/// Gives the buttons in `ui` the accent color.
pub fn accent_widgets(ui: &mut egui::Ui, theme: &Theme) {
    let accent = theme.color.accent;
    let text = Stroke::new(theme.size.border, color(theme.color.text.on_accent));
    let widgets = &mut ui.visuals_mut().widgets;
    for (state, fill) in [
        (&mut widgets.inactive, accent.base),
        (&mut widgets.hovered, accent.hover),
        (&mut widgets.active, accent.pressed),
    ] {
        state.weak_bg_fill = color(fill);
        state.bg_fill = color(fill);
        state.fg_stroke = text;
        state.bg_stroke = Stroke::new(theme.size.border, color(fill));
    }
    // egui shows a focused button as a pressed one.
    widgets.active.weak_bg_fill = color(accent.hover);
}

/// Makes the entry of a menu that the pointer or the keyboard is on stand out from
/// the others.
pub fn menu_widgets(ui: &mut egui::Ui, theme: &Theme) {
    let accent = theme.color.accent.base;
    let text = Stroke::new(theme.size.border, color(theme.color.text.on_accent));
    let widgets = &mut ui.visuals_mut().widgets;
    for state in [&mut widgets.hovered, &mut widgets.active] {
        state.weak_bg_fill = color(accent);
        state.bg_fill = color(accent);
        state.fg_stroke = text;
    }
}

/// The font of key caps and of quoted file content.
pub fn key_font(theme: &Theme) -> FontId {
    FontId::new(theme.typography.caption, FontFamily::Monospace)
}

/// The font of the terminal grid.
pub fn terminal_font(size: f32, bold: bool) -> FontId {
    let family = if bold {
        FontFamily::Name(TERMINAL_BOLD_FAMILY.into())
    } else {
        FontFamily::Monospace
    };
    FontId::new(size, family)
}

/// An egui color. Theme colors have straight alpha.
#[allow(
    clippy::disallowed_methods,
    reason = "this is where theme colors become egui colors"
)]
pub fn color(color: Color) -> Color32 {
    Color32::from_rgba_unmultiplied(color.r, color.g, color.b, color.a)
}

/// A shadow of `theme` with this offset and blur.
fn shadow(theme: &Theme, offset: f32, blur: f32) -> Shadow {
    // The tokens are small numbers of pixels.
    Shadow {
        offset: [0, offset.round() as i8],
        blur: blur.round() as u8,
        spread: 0,
        color: color(theme.depth.shadow),
    }
}

/// The shadows below buttons and cards: a wide one, and a small one close to them.
pub fn low_shadows(theme: &Theme) -> [Shadow; 2] {
    let line = theme.size.border;
    let mut close = shadow(theme, line, line * 2.0);
    close.color = close.color.gamma_multiply(0.5);
    [low_shadow(theme), close]
}

fn low_shadow(theme: &Theme) -> Shadow {
    shadow(theme, theme.depth.offset, theme.depth.blur)
}

/// The shadow below dialogs and menus.
fn high_shadow(theme: &Theme) -> Shadow {
    shadow(theme, theme.depth.high_offset, theme.depth.high_blur)
}

/// The ring around the focused control.
pub fn focus_ring(theme: &Theme) -> Stroke {
    Stroke::new(theme.size.focus_ring, color(theme.color.border.focus))
}

/// Round only on the side of the rest of the window.
pub fn round_right(radius: f32) -> CornerRadius {
    CornerRadius {
        nw: 0,
        sw: 0,
        ..CornerRadius::from(radius)
    }
}

/// The shadow that the sidebar in `rect` casts on what is next to it.
pub fn sidebar_shadow(theme: &Theme, rect: egui::Rect) -> egui::Shape {
    let mut shadow = shadow(theme, 0.0, theme.depth.high_blur / 2.0);
    // The tokens are small numbers of pixels.
    shadow.offset[0] = theme.depth.offset.round() as i8;
    shadow.as_shape(rect, round_right(theme.radius.l)).into()
}

/// The frame of the sidebar, which lies over the rest of the window.
pub fn sidebar_frame(theme: &Theme) -> Frame {
    Frame::new()
        .corner_radius(round_right(theme.radius.l))
        .fill(color(theme.color.surface.panel))
        .inner_margin(Margin::from(theme.spacing.m))
}

/// The frame of the area next to the sidebar.
pub fn content_frame(theme: &Theme) -> Frame {
    Frame::new()
        .fill(color(theme.color.surface.base))
        .inner_margin(Margin::from(theme.spacing.l))
}

/// The frame of an input that is not one of egui's own.
pub fn field_frame(theme: &Theme) -> Frame {
    Frame::new()
        .fill(color(theme.color.surface.raised))
        .stroke(Stroke::new(
            theme.size.border,
            color(theme.color.border.soft),
        ))
        .corner_radius(CornerRadius::from(theme.radius.s))
        .inner_margin(Margin::from(theme.spacing.m))
}

/// The frame of a notice that something needs attention.
pub fn notice_frame(theme: &Theme) -> Frame {
    Frame::new()
        .fill(color(theme.color.surface.raised))
        .stroke(Stroke::new(
            theme.size.border,
            color(theme.color.status.warning),
        ))
        .corner_radius(CornerRadius::from(theme.radius.m))
        .inner_margin(Margin::from(theme.spacing.m))
}

/// The space around a card that fills what is left of the window. There is none on
/// the left, where the card goes on below the sidebar.
fn around_card(theme: &Theme) -> Margin {
    // The tokens are small numbers of pixels.
    let space = theme.spacing.s.round() as i8;
    Margin {
        left: 0,
        right: space,
        top: 0,
        bottom: space,
    }
}

/// The space between the sidebar and what is next to it.
fn beside_sidebar(theme: &Theme) -> i8 {
    // The tokens are small numbers of pixels.
    theme.spacing.m.round() as i8
}

/// The corners of a card that comes from below the sidebar.
pub fn card_radius(theme: &Theme) -> CornerRadius {
    round_right(theme.radius.m)
}

/// How much smaller the space around it makes a card.
pub fn around_card_size(theme: &Theme) -> egui::Vec2 {
    around_card(theme).sum()
}

/// The card with the terminal grid.
pub fn terminal_frame(theme: &Theme) -> Frame {
    Frame::new()
        .fill(color(theme.color.terminal.background))
        .corner_radius(card_radius(theme))
        .shadow(low_shadow(theme))
        .outer_margin(around_card(theme))
        // The grid has some space of its own.
        .inner_margin(Margin {
            left: beside_sidebar(theme) - Margin::from(theme.spacing.s).left,
            ..Margin::ZERO
        })
}

/// The card with the files of a server.
pub fn files_frame(theme: &Theme) -> Frame {
    Frame::new()
        .fill(color(theme.color.surface.raised))
        .corner_radius(card_radius(theme))
        .shadow(low_shadow(theme))
        .outer_margin(around_card(theme))
        .inner_margin(Margin::from(theme.spacing.m))
}

/// The strip above a page, in the color of the page.
pub fn strip_frame(theme: &Theme) -> Frame {
    Frame::new().fill(color(theme.color.surface.base))
}

/// The slim bar above or below the terminal.
pub fn bar_frame(theme: &Theme) -> Frame {
    Frame::new()
        .fill(color(theme.color.surface.base))
        .inner_margin(Margin {
            left: beside_sidebar(theme),
            ..Margin::from(theme.spacing.s)
        })
}

/// The frame of a modal dialog.
pub fn dialog_frame(theme: &Theme) -> Frame {
    Frame::new()
        .fill(color(theme.color.surface.overlay))
        .stroke(Stroke::new(
            theme.size.border,
            color(theme.color.border.soft),
        ))
        .shadow(high_shadow(theme))
        .corner_radius(CornerRadius::from(theme.radius.l))
        .inner_margin(Margin::from(theme.spacing.l))
}

/// The frame of a modal dialog about a danger.
pub fn danger_dialog_frame(theme: &Theme) -> Frame {
    dialog_frame(theme).stroke(Stroke::new(
        theme.size.focus_ring,
        color(theme.color.status.danger),
    ))
}

/// Makes scroll handles stand out inside a dialog, whose surface has their usual
/// color.
pub fn scroll_handles_on_dialog(ui: &mut egui::Ui, theme: &Theme) {
    let widgets = &mut ui.visuals_mut().widgets;
    widgets.inactive.bg_fill = color(theme.color.border.control);
    widgets.hovered.bg_fill = color(theme.color.text.secondary);
    widgets.active.bg_fill = color(theme.color.text.secondary);
}

/// What dims the window behind a modal dialog.
pub fn backdrop(theme: &Theme) -> Color32 {
    // Mostly opaque, so that the dialog is clearly the only thing to answer.
    color(theme.color.surface.base).gamma_multiply(0.8)
}

/// Makes the fonts available from the next frame on.
pub fn install_fonts(ctx: &egui::Context) {
    ctx.set_fonts(fonts());
}

/// Applies the style of `theme` to `ctx`. The frame of the window follows
/// `choice`. Without `animations` nothing moves that need not move.
pub fn install(ctx: &egui::Context, theme: &Theme, choice: ThemeChoice, animations: bool) {
    ctx.set_theme(match choice {
        ThemeChoice::System => ThemePreference::System,
        ThemeChoice::Dark => ThemePreference::Dark,
        ThemeChoice::Light => ThemePreference::Light,
    });
    // Both egui themes get the same style, so no default can show through.
    let style = Arc::new(style(theme, animations));
    ctx.set_style_of(egui::Theme::Dark, Arc::clone(&style));
    ctx.set_style_of(egui::Theme::Light, style);
}

fn fonts() -> FontDefinitions {
    let mut fonts = FontDefinitions::default();
    for (name, bytes) in [
        (
            UI_FONT,
            include_bytes!("../../../assets/fonts/IBMPlexSans-Regular.ttf").as_slice(),
        ),
        (
            HEADING_FONT,
            include_bytes!("../../../assets/fonts/IBMPlexSans-SemiBold.ttf").as_slice(),
        ),
        (
            TERMINAL_FONT,
            include_bytes!("../../../assets/fonts/JetBrainsMono-Regular.ttf").as_slice(),
        ),
        (
            TERMINAL_BOLD_FONT,
            include_bytes!("../../../assets/fonts/JetBrainsMono-Bold.ttf").as_slice(),
        ),
    ] {
        fonts
            .font_data
            .insert(name.to_owned(), Arc::new(FontData::from_static(bytes)));
    }

    // Ours first, egui's fonts remain as fallback.
    for (family, name) in [
        (FontFamily::Proportional, UI_FONT),
        (FontFamily::Monospace, TERMINAL_FONT),
    ] {
        fonts
            .families
            .entry(family)
            .or_default()
            .insert(0, name.to_owned());
    }
    let mut headings = vec![HEADING_FONT.to_owned()];
    headings.extend(
        fonts
            .families
            .get(&FontFamily::Proportional)
            .into_iter()
            .flatten()
            .cloned(),
    );
    fonts
        .families
        .insert(FontFamily::Name(HEADING_FAMILY.into()), headings);
    let mut bold = vec![TERMINAL_BOLD_FONT.to_owned()];
    bold.extend(
        fonts
            .families
            .get(&FontFamily::Monospace)
            .into_iter()
            .flatten()
            .cloned(),
    );
    fonts
        .families
        .insert(FontFamily::Name(TERMINAL_BOLD_FAMILY.into()), bold);
    fonts
}

fn style(theme: &Theme, animations: bool) -> egui::Style {
    let mut style = egui::Style::default();

    let type_sizes = theme.typography;
    let proportional = |size| FontId::new(size, FontFamily::Proportional);
    let heading = |size| FontId::new(size, FontFamily::Name(HEADING_FAMILY.into()));
    style.text_styles = [
        (TextStyle::Small, proportional(type_sizes.caption)),
        (TextStyle::Body, proportional(type_sizes.body)),
        (TextStyle::Button, proportional(type_sizes.body)),
        (TextStyle::Heading, heading(type_sizes.heading)),
        (title_style(), heading(type_sizes.title)),
        (
            TextStyle::Monospace,
            FontId::new(type_sizes.terminal, FontFamily::Monospace),
        ),
    ]
    .into();

    style.spacing = spacing(theme);
    style.visuals = visuals(theme, animations);
    // Labels are not selectable: egui copies their text only through the
    // clipboard shortcuts that the app turns off.
    style.interaction.selectable_labels = false;
    if animations {
        style.animation_time = seconds(theme.motion.fast_ms);
        style.scroll_animation = ScrollAnimation::duration(seconds(theme.motion.normal_ms));
    } else {
        style.animation_time = 0.0;
        style.scroll_animation = ScrollAnimation::none();
    }
    style
}

fn seconds(milliseconds: u32) -> f32 {
    // Durations are far below the precision limit of f32.
    milliseconds as f32 / 1000.0
}

fn spacing(theme: &Theme) -> Spacing {
    let step = theme.spacing;
    let size = theme.size;
    Spacing {
        item_spacing: vec2(step.s, step.s),
        window_margin: Margin::from(step.m),
        menu_margin: Margin::from(step.xs),
        button_padding: vec2(step.m, step.xs),
        indent: step.l,
        interact_size: vec2(size.control_height, size.control_height),
        slider_width: size.sidebar_width,
        slider_rail_height: step.s,
        combo_width: size.sidebar_width,
        text_edit_width: size.sidebar_width,
        extra_text_line_spacing: 0.0,
        icon_width: step.l,
        icon_width_inner: step.m,
        icon_spacing: step.s,
        default_area_size: vec2(size.content_max_width, size.content_max_width),
        tooltip_width: size.content_max_width,
        menu_width: size.sidebar_width,
        menu_spacing: step.xs,
        indent_ends_with_horizontal_line: false,
        combo_height: size.sidebar_width,
        scroll: ScrollStyle {
            bar_width: step.s,
            handle_min_length: size.control_height,
            bar_inner_margin: step.xs,
            bar_outer_margin: 0.0,
            ..ScrollStyle::solid()
        },
    }
}

// Every field is listed, so that a new egui field cannot keep its default color
// unnoticed. That includes the deprecated ones.
#[allow(deprecated)]
fn visuals(theme: &Theme, animations: bool) -> Visuals {
    let colors = &theme.color;
    let border = |of: Color| Stroke::new(theme.size.border, color(of));
    let text = color(colors.text.primary);
    let radius_large = CornerRadius::from(theme.radius.l);
    let dark = theme.mode == ThemeMode::Dark;
    let base_visuals = if dark {
        Visuals::dark()
    } else {
        Visuals::light()
    };

    let widget = |fill: Color, weak_fill: Color, stroke: Stroke| WidgetVisuals {
        bg_fill: color(fill),
        weak_bg_fill: color(weak_fill),
        bg_stroke: stroke,
        corner_radius: CornerRadius::from(theme.radius.s),
        fg_stroke: Stroke::new(theme.size.border, text),
        expansion: 0.0,
    };
    let surface = colors.surface;

    Visuals {
        dark_mode: dark,
        text_options: TextOptions {
            color_transfer_function: base_visuals.text_options.color_transfer_function,
            ..Default::default()
        },
        override_text_color: None,
        weak_text_alpha: 1.0,
        weak_text_color: Some(color(colors.text.muted)),
        widgets: Widgets {
            noninteractive: widget(surface.panel, surface.panel, border(colors.border.subtle)),
            // `bg_fill` is for scroll handles, which have no outline.
            inactive: widget(
                colors.border.soft,
                surface.raised,
                border(colors.border.soft),
            ),
            hovered: widget(
                colors.border.control,
                surface.overlay,
                border(colors.border.soft),
            ),
            // egui uses this state for focused widgets too.
            active: widget(surface.overlay, surface.overlay, focus_ring(theme)),
            open: widget(surface.overlay, surface.overlay, border(colors.border.soft)),
        },
        // The stroke outlines focused text fields and colors selected items.
        selection: Selection {
            bg_fill: color(colors.accent.subtle),
            stroke: focus_ring(theme),
        },
        ime_composition: ImeComposition {
            active_underline_stroke: Stroke::new(theme.size.focus_ring, text),
            inactive_underline_stroke: border(colors.text.muted),
            legacy_visuals: base_visuals.ime_composition.legacy_visuals,
        },
        hyperlink_color: color(colors.status.info),
        faint_bg_color: color(surface.raised),
        extreme_bg_color: color(surface.base),
        text_edit_bg_color: Some(color(surface.raised)),
        code: CodeVisuals {
            bg_color: color(surface.raised),
            stroke: border(colors.border.subtle),
            text_color: Some(text),
            corner_radius: CornerRadius::from(theme.radius.s),
            margin: Margin::from(theme.spacing.xs),
        },
        warn_fg_color: color(colors.status.warning),
        error_fg_color: color(colors.status.danger),
        window_corner_radius: radius_large,
        window_shadow: high_shadow(theme),
        window_fill: color(surface.overlay),
        window_stroke: border(colors.border.soft),
        window_highlight_topmost: false,
        menu_corner_radius: CornerRadius::from(theme.radius.m),
        panel_fill: color(surface.base),
        popup_shadow: high_shadow(theme),
        resize_corner_size: theme.spacing.m,
        text_cursor: TextCursorStyle {
            stroke: Stroke::new(theme.size.focus_ring, color(colors.accent.text)),
            blink: animations,
            ..Default::default()
        },
        grid: GridStyle {
            striped: false,
            stripe_fill: Some(color(surface.raised)),
        },
        table: TableStyle {
            striped: false,
            stripe_fill: Some(color(surface.raised)),
            header_fill: color(surface.raised),
            hovered_row_fill: Some(color(surface.overlay)),
            selected_row_fill: Some(color(colors.accent.subtle)),
            outer_stroke: border(colors.border.subtle),
            corner_radius: CornerRadius::from(theme.radius.m),
            header_stroke: border(colors.border.subtle),
            row_stroke: border(colors.border.subtle),
            column_stroke: border(colors.border.subtle),
            resize_stroke: Some(border(colors.border.control)),
            cell_margin: Margin::from(theme.spacing.xs),
        },
        clip_rect_margin: 0.0,
        button_frame: true,
        collapsing_header_frame: false,
        indent_has_left_vline: true,
        striped: false,
        slider_trailing_fill: false,
        handle_shape: HandleShape::Circle,
        interact_cursor: None,
        image_loading_spinners: true,
        numeric_color_space: NumericColorSpace::GammaByte,
        disabled_alpha: base_visuals.disabled_alpha,
    }
}
