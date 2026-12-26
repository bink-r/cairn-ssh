//! Tests for loading, validating, and checking the contrast of themes.

use std::fs;
use std::path::Path;

use super::*;

/// Minimum contrast for text (WCAG 2.1 AA).
const TEXT_CONTRAST: f32 = 4.5;
/// Minimum contrast for control outlines (WCAG 2.1 AA, non-text).
const NON_TEXT_CONTRAST: f32 = 3.0;

const DARK: &str = include_str!("../../../../assets/theme/dark.toml");

/// Every theme shipped in `assets/theme`, with its file name.
fn shipped_themes() -> Vec<(String, Theme)> {
    let directory = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/theme");
    let themes: Vec<_> = fs::read_dir(directory)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "toml"))
        .map(|path| {
            let name = path.display().to_string();
            let theme = Theme::from_toml(&fs::read_to_string(&path).unwrap())
                .unwrap_or_else(|error| panic!("{name}: {error}"));
            (name, theme)
        })
        .collect();
    assert!(!themes.is_empty(), "no theme files found");
    themes
}

fn check(failures: &mut Vec<String>, label: String, a: Color, b: Color, minimum: f32) {
    let ratio = a.contrast_ratio(b);
    if ratio < minimum {
        failures.push(format!("{label}: {a} on {b} is {ratio:.2}, need {minimum}"));
    }
}

/// The dark theme with one piece of text swapped.
fn altered(from: &str, to: &str) -> String {
    assert!(DARK.contains(from), "{from:?} is not in dark.toml");
    DARK.replacen(from, to, 1)
}

fn parse_error(source: &str) -> String {
    match Theme::from_toml(source) {
        Err(ThemeError::Parse(error)) => error.to_string(),
        other => panic!("expected a parse error, got {other:?}"),
    }
}

#[test]
fn built_in_dark_theme_loads() {
    let theme = Theme::dark().unwrap();
    assert_eq!(theme.name, "Cairn Dark");
    assert_eq!(theme.mode, ThemeMode::Dark);
}

#[test]
fn both_built_in_themes_load_and_differ_only_in_color() {
    let (dark, light) = (Theme::dark().unwrap(), Theme::light().unwrap());
    assert_eq!((dark.mode, light.mode), (ThemeMode::Dark, ThemeMode::Light));
    assert_eq!(dark.typography, light.typography);
    assert_eq!(dark.spacing, light.spacing);
    assert_eq!(dark.radius, light.radius);
    assert_eq!(dark.size, light.size);
    assert_eq!(dark.motion, light.motion);
}

#[test]
fn light_mode_is_accepted() {
    let theme = Theme::from_toml(&altered("mode = \"dark\"", "mode = \"light\"")).unwrap();
    assert_eq!(theme.mode, ThemeMode::Light);
}

#[test]
fn ansi_array_is_in_ansi_order() {
    let normal = Theme::dark().unwrap().color.terminal.normal;
    assert_eq!(
        normal.as_array(),
        [
            normal.black,
            normal.red,
            normal.green,
            normal.yellow,
            normal.blue,
            normal.magenta,
            normal.cyan,
            normal.white,
        ]
    );
}

#[test]
fn every_shipped_theme_has_readable_text_and_controls() {
    let mut failures = Vec::new();
    for (name, theme) in shipped_themes() {
        let color = &theme.color;
        let surfaces = [
            ("surface.base", color.surface.base),
            ("surface.panel", color.surface.panel),
            ("surface.raised", color.surface.raised),
            ("surface.overlay", color.surface.overlay),
            // Suggestions are `text.muted`, and unknown commands `status.danger`.
            ("terminal.background", color.terminal.background),
        ];
        let foregrounds = [
            ("text.primary", color.text.primary),
            ("text.secondary", color.text.secondary),
            ("text.muted", color.text.muted),
            ("accent.text", color.accent.text),
            ("status.danger", color.status.danger),
            ("status.warning", color.status.warning),
            ("status.success", color.status.success),
            ("status.info", color.status.info),
        ];
        for (surface_name, surface) in surfaces {
            for (token, foreground) in foregrounds {
                let label = format!("{name}: {token} on {surface_name}");
                check(&mut failures, label, foreground, surface, TEXT_CONTRAST);
            }
        }

        for (token, accent) in [
            ("accent.base", color.accent.base),
            ("accent.hover", color.accent.hover),
            ("accent.pressed", color.accent.pressed),
        ] {
            let label = format!("{name}: text.on_accent on {token}");
            check(
                &mut failures,
                label,
                color.text.on_accent,
                accent,
                TEXT_CONTRAST,
            );
        }

        for (surface_name, surface) in surfaces {
            for (token, line) in [
                ("border.control", color.border.control),
                ("border.focus", color.border.focus),
            ] {
                let label = format!("{name}: {token} on {surface_name}");
                check(&mut failures, label, line, surface, NON_TEXT_CONTRAST);
            }
        }

        // Selected rows and selected text.
        for (token, tint, below) in [
            ("accent.subtle", color.accent.subtle, color.surface.panel),
            (
                "terminal.selection",
                color.terminal.selection,
                color.terminal.background,
            ),
        ] {
            let label = format!("{name}: text.primary on {token}");
            let shown = tint.over(below);
            check(
                &mut failures,
                label,
                color.text.primary,
                shown,
                TEXT_CONTRAST,
            );
        }

        let terminal = &color.terminal;
        let mut cells = vec![("foreground".to_owned(), terminal.foreground)];
        for (intensity, ansi) in [("normal", terminal.normal), ("bright", terminal.bright)] {
            for (index, ansi_color) in ansi.as_array().into_iter().enumerate() {
                // Normal black is meant to blend into the background.
                if intensity == "normal" && index == 0 {
                    continue;
                }
                cells.push((format!("{intensity}[{index}]"), ansi_color));
            }
        }
        for (token, foreground) in cells {
            let label = format!("{name}: terminal {token}");
            check(
                &mut failures,
                label,
                foreground,
                terminal.background,
                TEXT_CONTRAST,
            );
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn rejects_a_missing_field() {
    let error = parse_error(&altered("muted = \"#A09A8A\"\n", ""));
    assert!(error.contains("missing field `muted`"), "{error}");
}

#[test]
fn rejects_unknown_fields_at_every_level() {
    for header in [
        "schema = 1",
        "[color.surface]",
        "[color.text]",
        "[color.accent]",
        "[color.status]",
        "[color.border]",
        "[color.terminal]",
        "[color.terminal.normal]",
        "[color.terminal.bright]",
        "[typography]",
        "[spacing]",
        "[radius]",
        "[size]",
        "[motion]",
        "[depth]",
        "[spotlight]",
    ] {
        let source = altered(
            &format!("\n{header}\n"),
            &format!("\n{header}\nsurprise = 1\n"),
        );
        let error = parse_error(&source);
        assert!(
            error.contains("unknown field `surprise`"),
            "{header}: {error}"
        );
    }

    let error = parse_error(&format!("{DARK}\n[color.extra]\nbase = \"#000000\"\n"));
    assert!(error.contains("unknown field `extra`"), "{error}");
}

#[test]
fn rejects_bad_colors() {
    for bad in ["#14130", "14130F", "#14130G", "#14130é", "#ééé"] {
        let error = parse_error(&altered("base = \"#14130F\"", &format!("base = \"{bad}\"")));
        assert!(error.contains("invalid color"), "{bad}: {error}");
    }
}

#[test]
fn rejects_another_schema() {
    let result = Theme::from_toml(&altered("schema = 1", "schema = 2"));
    assert!(matches!(
        result,
        Err(ThemeError::UnsupportedSchema {
            found: 2,
            expected: 1
        })
    ));
}

#[test]
fn rejects_invalid_lengths_and_names_the_token() {
    let cases = [
        ("m = 12.0", "m = 0.0", "spacing.m"),
        ("m = 12.0", "m = -1.0", "spacing.m"),
        ("m = 12.0", "m = nan", "spacing.m"),
        ("m = 12.0", "m = inf", "spacing.m"),
        ("body = 14.0", "body = 0.0", "typography.body"),
        ("border = 1.0", "border = 0.0", "size.border"),
        ("s = 8.0\nm = 14.0", "s = -1.0\nm = 14.0", "radius.s"),
        ("s = 8.0\nm = 14.0", "s = nan\nm = 14.0", "radius.s"),
        (
            "terminal_line_height = 1.25",
            "terminal_line_height = 0.99",
            "typography.terminal_line_height",
        ),
        (
            "terminal_line_height = 1.25",
            "terminal_line_height = 3.01",
            "typography.terminal_line_height",
        ),
        (
            "terminal_line_height = 1.25",
            "terminal_line_height = nan",
            "typography.terminal_line_height",
        ),
    ];
    for (from, to, expected) in cases {
        match Theme::from_toml(&altered(from, to)) {
            Err(error @ ThemeError::InvalidLength { token, .. }) => {
                assert_eq!(token, expected, "{to}");
                assert!(error.to_string().starts_with(expected), "{error}");
            }
            other => panic!("{to}: expected an invalid length, got {other:?}"),
        }
    }
}

#[test]
fn accepts_boundary_lengths() {
    for (from, to) in [
        ("s = 8.0\nm = 14.0", "s = 0.0\nm = 14.0"),
        ("terminal_line_height = 1.25", "terminal_line_height = 1.0"),
        ("terminal_line_height = 1.25", "terminal_line_height = 3.0"),
    ] {
        assert!(Theme::from_toml(&altered(from, to)).is_ok(), "{to}");
    }
}
