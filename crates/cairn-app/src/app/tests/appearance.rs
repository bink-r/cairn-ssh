//! The theme and the switch for animations.

use cairn_core::keymap::Platform;
use cairn_core::terminal::Snapshot;
use cairn_core::theme::{Theme, ThemeMode};
use eframe::egui::{self, Role};
use egui_kittest::kittest::Queryable as _;

use super::session::{App, attach};
use super::{config_dir, start};
use crate::session::Phase;
use crate::style;

fn mode(harness: &App) -> ThemeMode {
    let shown = harness.ctx.global_style().visuals.panel_fill;
    let theme = &harness.state().theme;
    // The style is that of the theme.
    assert_eq!(shown, style::color(theme.color.surface.base));
    theme.mode
}

fn system(harness: &mut App, theme: egui::Theme) {
    harness.input_mut().system_theme = Some(theme);
    harness.run();
}

pub(super) fn choose(harness: &mut App, role: Role, label: &str) {
    harness
        .get_by_role_and_label(Role::Button, "Settings")
        .click();
    harness.run();
    harness.get_by_role_and_label(role, label).scroll_to_me();
    harness.run();
    harness.get_by_role_and_label(role, label).click();
    harness.run();
}

#[test]
fn the_theme_follows_the_system_until_the_user_chooses() {
    let dir = config_dir();
    let mut harness = start(dir.path(), Platform::Windows);
    assert_eq!(mode(&harness), ThemeMode::Dark, "nothing is known");
    system(&mut harness, egui::Theme::Light);
    assert_eq!(mode(&harness), ThemeMode::Light);
    system(&mut harness, egui::Theme::Dark);
    assert_eq!(mode(&harness), ThemeMode::Dark);

    choose(&mut harness, Role::RadioButton, "Light");
    assert_eq!(mode(&harness), ThemeMode::Light);
    system(&mut harness, egui::Theme::Dark);
    assert_eq!(mode(&harness), ThemeMode::Light);
    drop(harness);

    // It is still so the next time.
    let mut harness = start(dir.path(), Platform::Windows);
    assert_eq!(mode(&harness), ThemeMode::Light);
    choose(&mut harness, Role::RadioButton, "System");
    system(&mut harness, egui::Theme::Dark);
    assert_eq!(mode(&harness), ThemeMode::Dark);
}

#[test]
fn an_open_terminal_changes_with_the_theme() {
    let dir = config_dir();
    let mut harness = start(dir.path(), Platform::Windows);
    let shown = attach(&mut harness, Phase::Connected);
    let hidden = attach(&mut harness, Phase::Connected);
    for fake in [&shown, &hidden] {
        fake.output(b"\x1b[31mred");
    }
    harness.run();
    system(&mut harness, egui::Theme::Light);
    let light = Theme::light().unwrap().color.terminal;
    for fake in [&shown, &hidden] {
        let mut snapshot = Snapshot::default();
        crate::terminal_view::TerminalHost::terminal(&**fake).snapshot(&mut snapshot);
        assert_eq!(snapshot.row(0)[0].foreground, light.normal.red);
        assert_eq!(snapshot.row(0)[5].foreground, light.foreground);
    }
}

#[test]
fn animations_can_be_turned_off() {
    let dir = config_dir();
    let mut harness = start(dir.path(), Platform::Windows);
    choose(&mut harness, Role::CheckBox, "Animations");
    let is_still = |harness: &App| {
        let style = harness.ctx.global_style();
        style.animation_time == 0.0
            && !style.visuals.text_cursor.blink
            && style.scroll_animation == egui::style::ScrollAnimation::none()
    };
    assert!(is_still(&harness));
    // On, and off again. The harness itself has turned them off at the start.
    for on in [true, false] {
        choose(&mut harness, Role::CheckBox, "Animations");
        assert_eq!(is_still(&harness), !on);
    }
    // Also with another theme, and the next time.
    system(&mut harness, egui::Theme::Light);
    assert!(is_still(&harness));
    drop(harness);
    assert!(is_still(&start(dir.path(), Platform::Windows)));
}

#[test]
fn notices_stay_in_sight_and_leave_room() {
    let dir = config_dir();
    let mut harness = start(dir.path(), Platform::Windows);
    harness
        .get_by_role_and_label(Role::Button, "Settings")
        .click();
    harness.run();
    for number in 0..9 {
        harness.state_mut().notify(format!("Problem {number}"));
    }
    harness.run();
    let last = harness.get_by_role_and_label(Role::Button, "Reload custom presets");
    last.scroll_to_me();
    harness.run();
    let notice = harness.get_by_label("Problem 0").rect();
    assert!(notice.top() >= 0.0 && notice.bottom() < 512.0, "{notice:?}");
    let button = harness.get_by_role_and_label(Role::Button, "Reload custom presets");
    assert!(button.rect().bottom() <= 512.0, "{:?}", button.rect());
}

#[test]
fn a_crash_is_told_once() {
    let dir = config_dir();
    std::fs::write(dir.path().join("crash.txt"), "0.1.0\nsrc/x.rs:7\n").unwrap();
    let harness = start(dir.path(), Platform::Windows);
    assert!(
        harness
            .query_by_label_contains("crashed the last time (version 0.1.0, src/x.rs:7)")
            .is_some()
    );
    drop(harness);
    let harness = start(dir.path(), Platform::Windows);
    assert!(harness.query_by_label_contains("crashed").is_none());
}

/// Where the light that follows the pointer is painted.
fn lit(harness: &App) -> Vec<egui::Rect> {
    let shapes = harness.output().shapes.iter();
    shapes
        .filter(|clipped| {
            matches!(&clipped.shape, egui::Shape::Mesh(mesh) if mesh.vertices.len() > 100)
        })
        .map(|clipped| clipped.clip_rect)
        .collect()
}

#[test]
fn the_light_follows_the_pointer_and_leaves_the_terminal_alone() {
    let dir = config_dir();
    let mut harness = start(dir.path(), Platform::Windows);
    harness.set_size(egui::vec2(1100.0, 720.0));
    let _fake = attach(&mut harness, Phase::Connected);
    harness.run();
    let terminal = harness
        .get_by_role_and_label(Role::Terminal, "Terminal")
        .rect();
    harness.hover_at(terminal.left_top() + egui::vec2(20.0, 20.0));
    harness.run();
    assert!(
        lit(&harness).is_empty(),
        "the harness starts without animations"
    );

    // Off and on, for which the settings have to be opened.
    for _ in 0..2 {
        choose(&mut harness, Role::CheckBox, "Animations");
    }
    harness
        .get_by_role_and_label(Role::Tab, "me@example.org")
        .click();
    // This ends only if no more frames are asked for once the light is there.
    harness.run();
    harness.hover_at(terminal.left_top() + egui::vec2(20.0, 20.0));
    harness.run();
    let areas = lit(&harness);
    assert!(!areas.is_empty());
    for area in areas {
        let both = area.intersect(terminal);
        assert!(both.width() <= 0.0 || both.height() <= 0.0, "{area:?}");
    }

    // It is gone with the pointer, and in the light theme.
    harness.input_mut().events.push(egui::Event::PointerGone);
    harness.run();
    assert!(lit(&harness).is_empty());
    harness.hover_at(egui::pos2(20.0, 20.0));
    harness.run();
    assert!(!lit(&harness).is_empty());
    system(&mut harness, egui::Theme::Light);
    assert!(lit(&harness).is_empty());
}

fn commands(harness: &App) -> Vec<egui::ViewportCommand> {
    let output = &harness.output().viewport_output;
    let commands = output.values().flat_map(|viewport| &viewport.commands);
    commands.cloned().collect()
}

#[test]
fn the_window_has_its_own_buttons_also_above_a_dialog() {
    use egui::ViewportCommand as Command;

    let dir = config_dir();
    let mut harness = start(dir.path(), Platform::Windows);
    let fake = attach(&mut harness, Phase::Connected);
    harness.run();
    for has_dialog in [false, true] {
        if has_dialog {
            super::session::paste(&mut harness, "one\ntwo\n");
        }
        assert_eq!(harness.state().dialog.is_some(), has_dialog);
        for (label, expected) in [
            ("Minimize window", Command::Minimized(true)),
            ("Maximize window", Command::Maximized(true)),
            ("Close window", Command::Close),
        ] {
            let button = harness.get_by_role_and_label(Role::Button, label);
            // In the corner, and never over a tab.
            assert!(button.rect().top() <= 0.0, "{label}");
            button.click();
            harness.step();
            let mut seen = commands(&harness);
            harness.step();
            seen.extend(commands(&harness));
            assert!(seen.contains(&expected), "{label} {has_dialog}: {seen:?}");
        }
    }
    assert_eq!(fake.take_sent(), b"");
}

#[test]
fn the_empty_part_of_the_bar_moves_the_window() {
    use egui::ViewportCommand as Command;

    let dir = config_dir();
    let mut harness = start(dir.path(), Platform::Windows);
    let press = |harness: &mut App, pos: egui::Pos2, pressed: bool| {
        let events = &mut harness.input_mut().events;
        events.push(egui::Event::PointerMoved(pos));
        events.push(egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        });
        harness.step();
        commands(harness)
    };
    for with_tab in [false, true] {
        if with_tab {
            let _ = attach(&mut harness, Phase::Connected);
            harness.run();
        }
        let from = egui::pos2(500.0, 15.0);
        press(&mut harness, from, true);
        let mut seen = Vec::new();
        for step in 1..5 {
            let to = from + egui::vec2(10.0 * step as f32, 5.0);
            let events = &mut harness.input_mut().events;
            events.push(egui::Event::PointerMoved(to));
            harness.step();
            seen.extend(commands(&harness));
        }
        assert!(seen.contains(&Command::StartDrag), "{with_tab}: {seen:?}");
        press(&mut harness, from, false);
        harness.run();
    }
    assert!(super::session::terminal_focused(&harness));

    // A tab is a tab, and does not move the window.
    let tab = harness.get_by_role_and_label(Role::Tab, "me@example.org");
    let at = tab.rect().center();
    let mut seen = press(&mut harness, at, true);
    let events = &mut harness.input_mut().events;
    events.push(egui::Event::PointerMoved(at + egui::vec2(30.0, 0.0)));
    harness.step();
    seen.extend(commands(&harness));
    assert!(!seen.contains(&Command::StartDrag), "{seen:?}");
}

#[test]
fn a_mac_keeps_its_own_buttons() {
    let dir = config_dir();
    let mut harness = start(dir.path(), Platform::MacOs);
    harness.run();
    assert!(harness.query_by_label("Close window").is_none());
}
