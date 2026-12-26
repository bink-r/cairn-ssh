//! Translating egui key presses.

use cairn_core::keymap::{Key, KeyChord, Modifiers, Platform};
use eframe::egui;

/// The chord for a key press, or `None` for a key the Keymap cannot express.
pub fn chord_from_egui(key: egui::Key, modifiers: egui::Modifiers) -> Option<KeyChord> {
    Some(KeyChord {
        // Never `modifiers.command`: it means Ctrl outside macOS.
        modifiers: Modifiers {
            ctrl: modifiers.ctrl,
            alt: modifiers.alt,
            shift: modifiers.shift,
            cmd: modifiers.mac_cmd,
        },
        key: key_from_egui(key)?,
    })
}

fn key_from_egui(key: egui::Key) -> Option<Key> {
    use egui::Key as E;

    let character = match key {
        E::Enter => return Some(Key::Enter),
        E::Tab => return Some(Key::Tab),
        E::Space => return Some(Key::Space),
        E::Backspace => return Some(Key::Backspace),
        E::Escape => return Some(Key::Escape),
        E::Insert => return Some(Key::Insert),
        E::Delete => return Some(Key::Delete),
        E::Home => return Some(Key::Home),
        E::End => return Some(Key::End),
        E::PageUp => return Some(Key::PageUp),
        E::PageDown => return Some(Key::PageDown),
        E::ArrowUp => return Some(Key::ArrowUp),
        E::ArrowDown => return Some(Key::ArrowDown),
        E::ArrowLeft => return Some(Key::ArrowLeft),
        E::ArrowRight => return Some(Key::ArrowRight),
        E::F1 => return Key::function(1),
        E::F2 => return Key::function(2),
        E::F3 => return Key::function(3),
        E::F4 => return Key::function(4),
        E::F5 => return Key::function(5),
        E::F6 => return Key::function(6),
        E::F7 => return Key::function(7),
        E::F8 => return Key::function(8),
        E::F9 => return Key::function(9),
        E::F10 => return Key::function(10),
        E::F11 => return Key::function(11),
        E::F12 => return Key::function(12),
        E::F13 => return Key::function(13),
        E::F14 => return Key::function(14),
        E::F15 => return Key::function(15),
        E::F16 => return Key::function(16),
        E::F17 => return Key::function(17),
        E::F18 => return Key::function(18),
        E::F19 => return Key::function(19),
        E::F20 => return Key::function(20),
        E::F21 => return Key::function(21),
        E::F22 => return Key::function(22),
        E::F23 => return Key::function(23),
        E::F24 => return Key::function(24),
        E::A => 'A',
        E::B => 'B',
        E::C => 'C',
        E::D => 'D',
        E::E => 'E',
        E::F => 'F',
        E::G => 'G',
        E::H => 'H',
        E::I => 'I',
        E::J => 'J',
        E::K => 'K',
        E::L => 'L',
        E::M => 'M',
        E::N => 'N',
        E::O => 'O',
        E::P => 'P',
        E::Q => 'Q',
        E::R => 'R',
        E::S => 'S',
        E::T => 'T',
        E::U => 'U',
        E::V => 'V',
        E::W => 'W',
        E::X => 'X',
        E::Y => 'Y',
        E::Z => 'Z',
        E::Num0 => '0',
        E::Num1 => '1',
        E::Num2 => '2',
        E::Num3 => '3',
        E::Num4 => '4',
        E::Num5 => '5',
        E::Num6 => '6',
        E::Num7 => '7',
        E::Num8 => '8',
        E::Num9 => '9',
        E::Colon => ':',
        E::Comma => ',',
        E::Backslash => '\\',
        E::Slash => '/',
        E::Pipe => '|',
        E::Questionmark => '?',
        E::Exclamationmark => '!',
        E::OpenBracket => '[',
        E::CloseBracket => ']',
        E::OpenCurlyBracket => '{',
        E::CloseCurlyBracket => '}',
        E::Backtick => '`',
        E::Minus => '-',
        E::Period => '.',
        E::Plus => '+',
        E::Equals => '=',
        E::Semicolon => ';',
        E::Quote => '\'',
        // Modifier, media, browser, and dedicated clipboard keys, among others.
        _ => return None,
    };
    Key::char(character)
}

/// Whether egui uses this key to move the keyboard focus away from a widget:
/// Tab, Shift+Tab, or Escape.
pub fn moves_focus(key: egui::Key, modifiers: egui::Modifiers) -> bool {
    match key {
        egui::Key::Tab => !modifiers.any() || modifiers.shift_only(),
        egui::Key::Escape => !modifiers.any(),
        _ => false,
    }
}

/// The clipboard request a key press means in a focused text field.
///
/// These are the platform's standard keys and are deliberately not part of the
/// Keymap, which describes the terminal and the app.
pub fn text_field_command(
    key: egui::Key,
    modifiers: egui::Modifiers,
    platform: Platform,
) -> Option<egui::ViewportCommand> {
    use egui::{Key, ViewportCommand as Command};

    let command = modifiers.command_only();
    // The Insert and Delete combinations do not exist on macOS.
    let pc = platform != Platform::MacOs && !modifiers.alt;
    let ctrl = pc && modifiers.ctrl && !modifiers.shift;
    let shift = pc && modifiers.shift && !modifiers.ctrl;

    match key {
        Key::Copy => Some(Command::RequestCopy),
        Key::Cut => Some(Command::RequestCut),
        Key::Paste => Some(Command::RequestPaste),
        Key::C if command => Some(Command::RequestCopy),
        Key::X if command => Some(Command::RequestCut),
        Key::V if command => Some(Command::RequestPaste),
        Key::Insert if ctrl => Some(Command::RequestCopy),
        Key::Insert if shift => Some(Command::RequestPaste),
        Key::Delete if shift => Some(Command::RequestCut),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cairn_core::keymap::KeymapCatalog;
    use egui::{Modifiers as Held, ViewportCommand};

    fn chord(key: egui::Key, held: Held) -> Option<String> {
        chord_from_egui(key, held).map(|chord| chord.to_string())
    }

    #[test]
    fn translates_modifiers() {
        let key = egui::Key::C;
        for (held, expected) in [
            (Held::NONE, "C"),
            (Held::CTRL, "Ctrl+C"),
            (Held::ALT, "Alt+C"),
            (Held::SHIFT, "Shift+C"),
            (Held::MAC_CMD, "Cmd+C"),
            (Held::CTRL | Held::SHIFT, "Ctrl+Shift+C"),
        ] {
            assert_eq!(chord(key, held).as_deref(), Some(expected));
        }
    }

    #[test]
    fn command_alone_is_neither_ctrl_nor_cmd() {
        assert_eq!(chord(egui::Key::C, Held::COMMAND).as_deref(), Some("C"));
    }

    #[test]
    fn translates_keys() {
        for (key, expected) in [
            (egui::Key::Num0, "0"),
            (egui::Key::Num9, "9"),
            (egui::Key::Comma, ","),
            (egui::Key::Equals, "="),
            (egui::Key::Minus, "-"),
            (egui::Key::Plus, "Plus"),
            (egui::Key::Backslash, "\\"),
            (egui::Key::Quote, "'"),
            (egui::Key::Tab, "Tab"),
            (egui::Key::PageDown, "PageDown"),
            (egui::Key::F1, "F1"),
            (egui::Key::F24, "F24"),
        ] {
            assert_eq!(chord(key, Held::NONE).as_deref(), Some(expected), "{key:?}");
        }
    }

    #[test]
    fn ignores_keys_the_keymap_cannot_express() {
        for key in [
            egui::Key::ControlLeft,
            egui::Key::ShiftRight,
            egui::Key::MediaPlayPause,
            egui::Key::F25,
            egui::Key::Copy,
        ] {
            assert_eq!(chord(key, Held::CTRL), None, "{key:?}");
        }
    }

    #[test]
    fn every_built_in_binding_can_be_pressed() {
        let catalog = KeymapCatalog::builtin().unwrap();
        for binding in catalog.iter().flat_map(|keymap| keymap.bindings()) {
            let wanted = binding.chord.key;
            assert!(
                egui::Key::ALL
                    .iter()
                    .any(|&key| key_from_egui(key) == Some(wanted)),
                "no egui key produces {}",
                binding.chord
            );
        }
    }

    #[test]
    fn standard_keys_request_the_clipboard() {
        use egui::Key;

        // How egui reports Ctrl outside macOS, and Cmd on macOS.
        let pc_ctrl = Held::CTRL | Held::COMMAND;
        let mac_cmd = Held::MAC_CMD | Held::COMMAND;
        for (key, held, platform, expected) in [
            (
                Key::C,
                pc_ctrl,
                Platform::Windows,
                ViewportCommand::RequestCopy,
            ),
            (
                Key::X,
                pc_ctrl,
                Platform::Linux,
                ViewportCommand::RequestCut,
            ),
            (
                Key::V,
                pc_ctrl,
                Platform::Windows,
                ViewportCommand::RequestPaste,
            ),
            (
                Key::C,
                mac_cmd,
                Platform::MacOs,
                ViewportCommand::RequestCopy,
            ),
            (
                Key::V,
                mac_cmd,
                Platform::MacOs,
                ViewportCommand::RequestPaste,
            ),
            (
                Key::Insert,
                pc_ctrl,
                Platform::Linux,
                ViewportCommand::RequestCopy,
            ),
            (
                Key::Insert,
                Held::SHIFT,
                Platform::Windows,
                ViewportCommand::RequestPaste,
            ),
            (
                Key::Delete,
                Held::SHIFT,
                Platform::Windows,
                ViewportCommand::RequestCut,
            ),
            (
                Key::Paste,
                Held::NONE,
                Platform::Linux,
                ViewportCommand::RequestPaste,
            ),
        ] {
            assert_eq!(
                text_field_command(key, held, platform),
                Some(expected),
                "{key:?} {held:?} {platform:?}"
            );
        }
    }

    #[test]
    fn other_keys_do_not_request_the_clipboard() {
        use egui::Key;

        let pc_ctrl = Held::CTRL | Held::COMMAND;
        for (key, held, platform) in [
            (Key::C, Held::NONE, Platform::Windows),
            (Key::C, pc_ctrl | Held::SHIFT, Platform::Windows),
            (Key::V, pc_ctrl | Held::ALT, Platform::Windows),
            (Key::C, Held::CTRL, Platform::MacOs),
            (Key::Insert, Held::SHIFT, Platform::MacOs),
            (Key::Insert, Held::NONE, Platform::Linux),
            (Key::Delete, Held::NONE, Platform::Linux),
            (Key::Comma, pc_ctrl, Platform::Windows),
        ] {
            assert_eq!(
                text_field_command(key, held, platform),
                None,
                "{key:?} {held:?} {platform:?}"
            );
        }
    }
}
