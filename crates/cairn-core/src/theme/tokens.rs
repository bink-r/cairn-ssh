//! The theme structure, mirroring the theme file format one to one.

use serde::Deserialize;

use super::color::Color;
use super::error::ThemeError;

/// The theme file format version this build reads.
const SCHEMA: u32 = 1;

/// The built-in dark theme.
const DARK: &str = include_str!("../../../../assets/theme/dark.toml");
const LIGHT: &str = include_str!("../../../../assets/theme/light.toml");

/// A complete set of design tokens. Lengths are logical pixels.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Theme {
    /// Version of the theme file format.
    pub schema: u32,
    /// Human-readable theme name, as shown to the user.
    pub name: String,
    /// Whether this is a dark or a light theme.
    pub mode: ThemeMode,
    /// Every color in the theme.
    pub color: Colors,
    /// Type sizes.
    pub typography: Typography,
    /// Steps for padding and gaps.
    pub spacing: Spacing,
    /// Corner radii.
    pub radius: Radius,
    /// Fixed widget and layout dimensions.
    pub size: Size,
    /// Animation durations.
    pub motion: Motion,
    /// What makes controls and dialogs stand out a little.
    pub depth: Depth,
    /// The light that follows the pointer.
    pub spotlight: Spotlight,
}

impl Theme {
    /// Parses and validates a theme file.
    pub fn from_toml(source: &str) -> Result<Theme, ThemeError> {
        let theme: Theme = toml::from_str(source)?;
        theme.validate()?;
        Ok(theme)
    }

    /// Loads the built-in dark theme.
    pub fn dark() -> Result<Theme, ThemeError> {
        Theme::from_toml(DARK)
    }

    /// Loads the built-in light theme.
    pub fn light() -> Result<Theme, ThemeError> {
        Theme::from_toml(LIGHT)
    }

    fn validate(&self) -> Result<(), ThemeError> {
        if self.schema != SCHEMA {
            return Err(ThemeError::UnsupportedSchema {
                found: self.schema,
                expected: SCHEMA,
            });
        }

        let Typography {
            caption,
            body,
            heading,
            title,
            terminal,
            terminal_line_height,
        } = self.typography;
        let Spacing { xs, s, m, l, xl } = self.spacing;
        let Size {
            control_height,
            sidebar_width,
            content_max_width,
            border,
            focus_ring,
        } = self.size;

        for (token, value) in [
            ("typography.caption", caption),
            ("typography.body", body),
            ("typography.heading", heading),
            ("typography.title", title),
            ("typography.terminal", terminal),
            ("spacing.xs", xs),
            ("spacing.s", s),
            ("spacing.m", m),
            ("spacing.l", l),
            ("spacing.xl", xl),
            ("size.control_height", control_height),
            ("size.sidebar_width", sidebar_width),
            ("size.content_max_width", content_max_width),
            ("size.border", border),
            ("size.focus_ring", focus_ring),
        ] {
            require(value.is_finite() && value > 0.0, token, "greater than zero")?;
        }

        for (token, value) in [
            ("radius.s", self.radius.s),
            ("radius.m", self.radius.m),
            ("radius.l", self.radius.l),
            ("depth.offset", self.depth.offset),
            ("depth.blur", self.depth.blur),
            ("depth.high_offset", self.depth.high_offset),
            ("depth.high_blur", self.depth.high_blur),
            ("spotlight.radius", self.spotlight.radius),
        ] {
            require(value.is_finite() && value >= 0.0, token, "zero or greater")?;
        }

        require(
            (1.0..=3.0).contains(&terminal_line_height),
            "typography.terminal_line_height",
            "between 1.0 and 3.0",
        )
    }
}

fn require(valid: bool, token: &'static str, requirement: &'static str) -> Result<(), ThemeError> {
    if valid {
        Ok(())
    } else {
        Err(ThemeError::InvalidLength { token, requirement })
    }
}

/// Whether a theme is dark or light.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ThemeMode {
    /// Light text on dark surfaces.
    Dark,
    /// Dark text on light surfaces.
    Light,
}

/// All color groups.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Colors {
    /// Background layers.
    pub surface: SurfaceColors,
    /// Text on surfaces and on the accent.
    pub text: TextColors,
    /// The accent, reserved for focus and the active state.
    pub accent: AccentColors,
    /// Feedback about outcomes and conditions.
    pub status: StatusColors,
    /// Outlines and dividers.
    pub border: BorderColors,
    /// Terminal grid colors.
    pub terminal: TerminalColors,
}

/// Background layers, each lighter or darker than the one below it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SurfaceColors {
    /// The window background.
    pub base: Color,
    /// Sidebars and other panels on the base.
    pub panel: Color,
    /// Cards, inputs, and controls on a panel.
    pub raised: Color,
    /// Popups and menus above everything else.
    pub overlay: Color,
}

/// Text colors.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TextColors {
    /// Main content and headings.
    pub primary: Color,
    /// Labels and supporting content.
    pub secondary: Color,
    /// Hints, captions, and placeholders.
    pub muted: Color,
    /// Text and icons on an accent fill.
    pub on_accent: Color,
}

/// Accent colors.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AccentColors {
    /// Accent fills and accent text at rest.
    pub base: Color,
    /// Accent fill under the pointer.
    pub hover: Color,
    /// Accent fill while pressed.
    pub pressed: Color,
    /// Translucent tint behind the active item.
    pub subtle: Color,
    /// Text, lines, and small marks in the accent color. It is readable on every
    /// surface, which the fills above need not be.
    pub text: Color,
}

/// Status colors.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StatusColors {
    /// Errors and destructive actions.
    pub danger: Color,
    /// Conditions that need attention.
    pub warning: Color,
    /// Completed or healthy states.
    pub success: Color,
    /// Neutral notices.
    pub info: Color,
}

/// Border colors.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BorderColors {
    /// Decorative dividers between areas.
    pub subtle: Color,
    /// Around buttons and fields.
    pub soft: Color,
    /// Outlines that identify an interactive control.
    pub control: Color,
    /// The ring around the focused control.
    pub focus: Color,
}

/// Colors of the terminal grid.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TerminalColors {
    /// Default cell background.
    pub background: Color,
    /// Default text color.
    pub foreground: Color,
    /// The text cursor.
    pub cursor: Color,
    /// Translucent highlight over selected cells.
    pub selection: Color,
    /// ANSI colors 0 to 7.
    pub normal: AnsiColors,
    /// ANSI colors 8 to 15.
    pub bright: AnsiColors,
}

/// Eight ANSI colors of one intensity.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AnsiColors {
    /// ANSI black.
    pub black: Color,
    /// ANSI red.
    pub red: Color,
    /// ANSI green.
    pub green: Color,
    /// ANSI yellow.
    pub yellow: Color,
    /// ANSI blue.
    pub blue: Color,
    /// ANSI magenta.
    pub magenta: Color,
    /// ANSI cyan.
    pub cyan: Color,
    /// ANSI white.
    pub white: Color,
}

impl AnsiColors {
    /// The colors in ANSI index order, from black to white.
    pub fn as_array(&self) -> [Color; 8] {
        [
            self.black,
            self.red,
            self.green,
            self.yellow,
            self.blue,
            self.magenta,
            self.cyan,
            self.white,
        ]
    }
}

/// Type sizes in logical pixels.
#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Typography {
    /// Captions and hints.
    pub caption: f32,
    /// Regular interface text.
    pub body: f32,
    /// Section headings.
    pub heading: f32,
    /// Screen titles.
    pub title: f32,
    /// Terminal text at the default zoom.
    pub terminal: f32,
    /// Terminal row height as a multiple of the terminal text size.
    pub terminal_line_height: f32,
}

/// Spacing steps in logical pixels.
#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Spacing {
    /// Extra small: between tightly related elements.
    pub xs: f32,
    /// Small: between items in a group.
    pub s: f32,
    /// Medium: padding inside controls and cards.
    pub m: f32,
    /// Large: between groups.
    pub l: f32,
    /// Extra large: screen margins and section breaks.
    pub xl: f32,
}

/// Corner radii in logical pixels. Zero gives square corners.
#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Radius {
    /// Small: controls such as buttons and inputs.
    pub s: f32,
    /// Medium: cards.
    pub m: f32,
    /// Large: popups and dialogs.
    pub l: f32,
}

/// Fixed dimensions in logical pixels.
#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Size {
    /// Height of buttons, inputs, and similar controls.
    pub control_height: f32,
    /// Width of the navigation sidebar.
    pub sidebar_width: f32,
    /// Widest a column of page content may grow.
    pub content_max_width: f32,
    /// Stroke width of borders and dividers.
    pub border: f32,
    /// Stroke width of the focus ring.
    pub focus_ring: f32,
}

/// Animation durations in milliseconds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Motion {
    /// Hover and press feedback.
    pub fast_ms: u32,
    /// Panels and popups appearing or leaving.
    pub normal_ms: u32,
}

/// The shadow below what lies on something else. Lengths are in logical pixels.
#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Depth {
    /// The shadow.
    pub shadow: Color,
    /// How far the shadow of a button or card is moved down.
    pub offset: f32,
    /// How soft it is.
    pub blur: f32,
    /// The same for dialogs and menus.
    pub high_offset: f32,
    /// The same for dialogs and menus.
    pub high_blur: f32,
}

/// The light that follows the pointer. A transparent color means none.
#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Spotlight {
    /// The color in the middle. It fades out towards the edge.
    pub color: Color,
    /// The distance from the middle to the edge, in logical pixels.
    pub radius: f32,
}
