//! Turning keys, text, and the mouse into bytes for the shell.
//!
//! The encodings follow xterm. A front end asks the
//! [`Keymap`](crate::keymap::Keymap) first and sends here only what that passes
//! through.

use super::{CellPosition, InputModes, MouseEncoding, MouseReporting};
use crate::keymap::{Key, KeyChord, Modifiers};

const ESC: u8 = 0x1b;
const PASTE_START: &[u8] = b"\x1b[200~";
const PASTE_END: &[u8] = b"\x1b[201~";
/// The most arrow keys or wheel reports one wheel event sends.
const MAX_WHEEL_LINES: u32 = 100;
/// The button code for no button, and in the old encodings for a release.
const NO_BUTTON: u8 = 3;
/// Added to the button code for movement.
const MOVEMENT: u8 = 32;
const WHEEL_UP: u8 = 64;
const WHEEL_DOWN: u8 = 65;
/// Added to every value in the classic and UTF-8 encodings.
const OFFSET: u32 = 32;
/// The largest value the UTF-8 encoding writes, which takes two bytes.
const MAX_UTF8_VALUE: u32 = 0x7ff;

/// A mouse button that can be reported.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MouseButton {
    /// The primary button.
    Left,
    /// The wheel, pressed.
    Middle,
    /// The secondary button.
    Right,
}

/// What the mouse did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MouseAction {
    /// A button went down.
    Press(MouseButton),
    /// A button came up.
    Release(MouseButton),
    /// The pointer moved, with the button that is held, if any.
    Move(Option<MouseButton>),
}

/// The bytes for a key that does not type text.
///
/// Returns `None` if there is nothing to send: when Cmd is held, for a character
/// or Space without Ctrl (those arrive as text, see [`encode_text`]), and for a
/// Ctrl combination that has no control character.
pub fn encode_key(chord: KeyChord, modes: InputModes) -> Option<Vec<u8>> {
    let modifiers = chord.modifiers;
    if modifiers.cmd {
        return None;
    }
    let bytes = match chord.key {
        Key::Char(c) => return control_character(c, modifiers),
        Key::Space => return control_character(' ', modifiers),
        Key::Enter if modes.newline => with_alt(modifiers.alt, b"\r\n"),
        Key::Enter => with_alt(modifiers.alt, b"\r"),
        Key::Tab if modifiers.shift => with_alt(modifiers.alt, b"\x1b[Z"),
        Key::Tab => with_alt(modifiers.alt, b"\t"),
        Key::Escape => with_alt(modifiers.alt, &[ESC]),
        Key::Backspace if modifiers.ctrl => with_alt(modifiers.alt, b"\x08"),
        Key::Backspace => with_alt(modifiers.alt, b"\x7f"),
        Key::ArrowUp => cursor_key('A', modifiers, modes),
        Key::ArrowDown => cursor_key('B', modifiers, modes),
        Key::ArrowRight => cursor_key('C', modifiers, modes),
        Key::ArrowLeft => cursor_key('D', modifiers, modes),
        Key::Home => cursor_key('H', modifiers, modes),
        Key::End => cursor_key('F', modifiers, modes),
        Key::Insert => tilde_key(2, modifiers),
        Key::Delete => tilde_key(3, modifiers),
        Key::PageUp => tilde_key(5, modifiers),
        Key::PageDown => tilde_key(6, modifiers),
        Key::Function(number) => return function_key(number, modifiers),
    };
    Some(bytes)
}

/// The bytes for typed text: its UTF-8, with an Escape prefix when Alt is held.
///
/// Control characters are dropped. If no text is left the result is empty, also
/// with Alt.
pub fn encode_text(text: &str, alt: bool) -> Vec<u8> {
    let typed: String = text.chars().filter(|c| !c.is_control()).collect();
    if typed.is_empty() {
        return Vec::new();
    }
    with_alt(alt, typed.as_bytes())
}

/// The bytes for pasted text.
///
/// Line breaks (CRLF, LF, and CR) become CR and tabs are kept. Every other
/// control character is removed, so the text cannot end bracketed paste early.
/// In bracketed paste mode the text is wrapped in the paste markers. If nothing
/// is left the result is empty, without markers.
pub fn encode_paste(text: &str, modes: InputModes) -> Vec<u8> {
    let mut cleaned = String::with_capacity(text.len());
    let mut after_cr = false;
    for c in text.chars() {
        match c {
            // The second half of a CRLF, already written as CR.
            '\n' if after_cr => {}
            '\r' | '\n' => cleaned.push('\r'),
            '\t' => cleaned.push('\t'),
            c if c.is_control() => {}
            c => cleaned.push(c),
        }
        after_cr = c == '\r';
    }

    if cleaned.is_empty() || !modes.bracketed_paste {
        return cleaned.into_bytes();
    }
    [PASTE_START, cleaned.as_bytes(), PASTE_END].concat()
}

/// Whether the user should confirm before `text` is pasted: it has a line break
/// and the remote program does not use bracketed paste, so each line would run
/// at once.
pub fn paste_needs_confirmation(text: &str, modes: InputModes) -> bool {
    !modes.bracketed_paste && text.contains(['\r', '\n'])
}

/// The bytes that report `action` at `position`, as xterm writes them.
///
/// Cmd is ignored. Returns `None` if there is nothing to send: when the program
/// did not ask for this kind of action, or when the position does not fit in the
/// encoding it chose.
pub fn encode_mouse(
    action: MouseAction,
    position: CellPosition,
    modifiers: Modifiers,
    modes: InputModes,
) -> Option<Vec<u8>> {
    let wanted = match action {
        MouseAction::Press(_) | MouseAction::Release(_) => modes.mouse != MouseReporting::Off,
        MouseAction::Move(Some(_)) => {
            matches!(modes.mouse, MouseReporting::Drags | MouseReporting::Motion)
        }
        MouseAction::Move(None) => modes.mouse == MouseReporting::Motion,
    };
    if !wanted {
        return None;
    }
    let (button, release) = match action {
        MouseAction::Press(button) => (button_code(button), false),
        MouseAction::Release(button) => (button_code(button), true),
        MouseAction::Move(held) => (MOVEMENT + held.map_or(NO_BUTTON, button_code), false),
    };
    mouse_report(button, release, position, modifiers, modes.mouse_encoding)
}

/// The bytes for turning the mouse wheel by `lines`, positive being up.
///
/// A program that asked for the mouse gets that many wheel reports for
/// `position`, at most 100; `None` then means that nothing is sent, because
/// `lines` is zero or the position does not fit in the encoding. Otherwise
/// full-screen programs with alternate scroll get that many arrow keys, at most
/// 100, and `None` means that the front end should scroll the history instead.
pub fn encode_wheel(
    lines: i32,
    position: CellPosition,
    modifiers: Modifiers,
    modes: InputModes,
) -> Option<Vec<u8>> {
    let count = lines.unsigned_abs().min(MAX_WHEEL_LINES) as usize;
    if modes.mouse != MouseReporting::Off {
        if count == 0 {
            return None;
        }
        let button = if lines > 0 { WHEEL_UP } else { WHEEL_DOWN };
        let report = mouse_report(button, false, position, modifiers, modes.mouse_encoding)?;
        return Some(report.repeat(count));
    }
    if !(modes.alternate_screen && modes.alternate_scroll) {
        return None;
    }
    let last = if lines > 0 { 'A' } else { 'B' };
    let arrow = cursor_key(last, Modifiers::default(), modes);
    Some(arrow.repeat(count))
}

/// The xterm code of a button.
fn button_code(button: MouseButton) -> u8 {
    match button {
        MouseButton::Left => 0,
        MouseButton::Middle => 1,
        MouseButton::Right => 2,
    }
}

/// One mouse report, or `None` if `position` does not fit in the encoding.
fn mouse_report(
    button: u8,
    release: bool,
    position: CellPosition,
    modifiers: Modifiers,
    encoding: MouseEncoding,
) -> Option<Vec<u8>> {
    let held =
        4 * u8::from(modifiers.shift) + 8 * u8::from(modifiers.alt) + 16 * u8::from(modifiers.ctrl);
    // Reports count columns and rows from one.
    let column = u32::from(position.column) + 1;
    let row = u32::from(position.row) + 1;
    if encoding == MouseEncoding::Sgr {
        let last = if release { 'm' } else { 'M' };
        return Some(format!("\x1b[<{};{column};{row}{last}", button + held).into_bytes());
    }
    // These encodings cannot say which button was released.
    let code = if release { NO_BUTTON } else { button } + held;
    let mut report = b"\x1b[M".to_vec();
    for value in [u32::from(code), column, row] {
        let value = OFFSET + value;
        if encoding == MouseEncoding::Utf8 {
            if value > MAX_UTF8_VALUE {
                return None;
            }
            let mut buffer = [0; 4];
            let character = char::from_u32(value)?;
            report.extend_from_slice(character.encode_utf8(&mut buffer).as_bytes());
        } else {
            report.push(u8::try_from(value).ok()?);
        }
    }
    Some(report)
}

/// `bytes`, preceded by Escape when Alt is held.
fn with_alt(alt: bool, bytes: &[u8]) -> Vec<u8> {
    let prefix: &[u8] = if alt { &[ESC] } else { &[] };
    [prefix, bytes].concat()
}

/// The control character that Ctrl and `c` make, if there is one.
fn control_character(c: char, modifiers: Modifiers) -> Option<Vec<u8>> {
    if !modifiers.ctrl {
        return None;
    }
    let byte = match c.to_ascii_uppercase() {
        // A is 0x01, and so on up to Z, which is 0x1a.
        letter @ 'A'..='Z' => u8::try_from(letter).ok()? - b'A' + 1,
        ' ' | '@' | '2' => 0x00,
        '[' | '3' => 0x1b,
        '\\' | '4' => 0x1c,
        ']' | '5' => 0x1d,
        '^' | '6' => 0x1e,
        '_' | '-' | '/' | '7' => 0x1f,
        '?' | '8' => 0x7f,
        _ => return None,
    };
    Some(with_alt(modifiers.alt, &[byte]))
}

/// The xterm number for the held modifiers, or `None` if there are none.
fn modifier_parameter(modifiers: Modifiers) -> Option<u8> {
    let bits =
        u8::from(modifiers.shift) + 2 * u8::from(modifiers.alt) + 4 * u8::from(modifiers.ctrl);
    (bits != 0).then_some(1 + bits)
}

/// Arrows, Home, and End, which end in `last`.
fn cursor_key(last: char, modifiers: Modifiers, modes: InputModes) -> Vec<u8> {
    match modifier_parameter(modifiers) {
        Some(parameter) => format!("\x1b[1;{parameter}{last}"),
        None if modes.application_cursor => format!("\x1bO{last}"),
        None => format!("\x1b[{last}"),
    }
    .into_bytes()
}

/// A key written as `ESC [ number ~`.
fn tilde_key(number: u8, modifiers: Modifiers) -> Vec<u8> {
    match modifier_parameter(modifiers) {
        Some(parameter) => format!("\x1b[{number};{parameter}~"),
        None => format!("\x1b[{number}~"),
    }
    .into_bytes()
}

/// F1 to F24. F13 to F24 are sent as Shift with F1 to F12.
fn function_key(number: u8, mut modifiers: Modifiers) -> Option<Vec<u8>> {
    let number = match number {
        13..=24 => {
            modifiers.shift = true;
            number - 12
        }
        _ => number,
    };
    let code = match number {
        1..=4 => {
            let last = match number {
                1 => 'P',
                2 => 'Q',
                3 => 'R',
                _ => 'S',
            };
            let text = match modifier_parameter(modifiers) {
                Some(parameter) => format!("\x1b[1;{parameter}{last}"),
                None => format!("\x1bO{last}"),
            };
            return Some(text.into_bytes());
        }
        5 => 15,
        6 => 17,
        7 => 18,
        8 => 19,
        9 => 20,
        10 => 21,
        11 => 23,
        12 => 24,
        _ => return None,
    };
    Some(tilde_key(code, modifiers))
}

#[cfg(test)]
mod tests {
    use super::*;

    const NORMAL: InputModes = InputModes {
        application_cursor: false,
        bracketed_paste: false,
        alternate_screen: false,
        alternate_scroll: false,
        newline: false,
        mouse: MouseReporting::Off,
        mouse_encoding: MouseEncoding::Classic,
    };
    const APPLICATION: InputModes = InputModes {
        application_cursor: true,
        ..NORMAL
    };
    const NEWLINE: InputModes = InputModes {
        newline: true,
        ..NORMAL
    };
    const BRACKETED: InputModes = InputModes {
        bracketed_paste: true,
        ..NORMAL
    };
    const WHEEL: InputModes = InputModes {
        alternate_screen: true,
        alternate_scroll: true,
        ..NORMAL
    };

    type Row = (&'static str, &'static [u8]);

    fn key(chord: &str, modes: InputModes) -> Option<Vec<u8>> {
        encode_key(chord.parse().unwrap(), modes)
    }

    fn check(modes: InputModes, rows: &[Row]) {
        for &(chord, expected) in rows {
            assert_eq!(key(chord, modes).as_deref(), Some(expected), "{chord}");
        }
    }

    fn check_none(chords: &[&str]) {
        for chord in chords {
            assert_eq!(key(chord, NORMAL), None, "{chord}");
        }
    }

    #[test]
    fn control_letters() {
        check(
            NORMAL,
            &[
                ("Ctrl+A", b"\x01"),
                ("Ctrl+B", b"\x02"),
                ("Ctrl+C", b"\x03"),
                ("Ctrl+D", b"\x04"),
                ("Ctrl+E", b"\x05"),
                ("Ctrl+F", b"\x06"),
                ("Ctrl+G", b"\x07"),
                ("Ctrl+H", b"\x08"),
                ("Ctrl+I", b"\x09"),
                ("Ctrl+J", b"\x0a"),
                ("Ctrl+K", b"\x0b"),
                ("Ctrl+L", b"\x0c"),
                ("Ctrl+M", b"\x0d"),
                ("Ctrl+N", b"\x0e"),
                ("Ctrl+O", b"\x0f"),
                ("Ctrl+P", b"\x10"),
                ("Ctrl+Q", b"\x11"),
                ("Ctrl+R", b"\x12"),
                ("Ctrl+S", b"\x13"),
                ("Ctrl+T", b"\x14"),
                ("Ctrl+U", b"\x15"),
                ("Ctrl+V", b"\x16"),
                ("Ctrl+W", b"\x17"),
                ("Ctrl+X", b"\x18"),
                ("Ctrl+Y", b"\x19"),
                ("Ctrl+Z", b"\x1a"),
            ],
        );
        let lowercase = KeyChord {
            modifiers: Modifiers {
                ctrl: true,
                ..Modifiers::default()
            },
            key: Key::Char('c'),
        };
        assert_eq!(encode_key(lowercase, NORMAL), Some(vec![0x03]));
    }

    #[test]
    fn control_punctuation_and_digits() {
        check(
            NORMAL,
            &[
                ("Ctrl+Space", b"\x00"),
                ("Ctrl+@", b"\x00"),
                ("Ctrl+2", b"\x00"),
                ("Ctrl+[", b"\x1b"),
                ("Ctrl+3", b"\x1b"),
                ("Ctrl+\\", b"\x1c"),
                ("Ctrl+4", b"\x1c"),
                ("Ctrl+]", b"\x1d"),
                ("Ctrl+5", b"\x1d"),
                ("Ctrl+^", b"\x1e"),
                ("Ctrl+6", b"\x1e"),
                ("Ctrl+_", b"\x1f"),
                ("Ctrl+-", b"\x1f"),
                ("Ctrl+/", b"\x1f"),
                ("Ctrl+7", b"\x1f"),
                ("Ctrl+?", b"\x7f"),
                ("Ctrl+8", b"\x7f"),
            ],
        );
        check_none(&[
            "Ctrl+0",
            "Ctrl+1",
            "Ctrl+9",
            "Ctrl+=",
            "Ctrl+Plus",
            "Ctrl+;",
            "Ctrl+é",
        ]);
    }

    #[test]
    fn control_with_shift_and_alt() {
        check(
            NORMAL,
            &[
                ("Ctrl+Shift+C", b"\x03"),
                ("Ctrl+Shift+Space", b"\x00"),
                ("Ctrl+Alt+C", b"\x1b\x03"),
                ("Ctrl+Alt+Shift+C", b"\x1b\x03"),
                ("Ctrl+Alt+Space", b"\x1b\x00"),
            ],
        );
    }

    #[test]
    fn text_keys_and_cmd_send_nothing() {
        check_none(&[
            "A",
            "Shift+A",
            "Alt+A",
            "Space",
            "Shift+Space",
            "Alt+Space",
            "Cmd+C",
            "Ctrl+Cmd+C",
            "Cmd+Enter",
            "Cmd+ArrowUp",
            "Cmd+F1",
            "Cmd+Delete",
        ]);
    }

    #[test]
    fn editing_keys() {
        check(
            NORMAL,
            &[
                ("Enter", b"\r"),
                ("Shift+Enter", b"\r"),
                ("Ctrl+Enter", b"\r"),
                ("Alt+Enter", b"\x1b\r"),
                ("Tab", b"\t"),
                ("Ctrl+Tab", b"\t"),
                ("Alt+Tab", b"\x1b\t"),
                ("Shift+Tab", b"\x1b[Z"),
                ("Alt+Shift+Tab", b"\x1b\x1b[Z"),
                ("Escape", b"\x1b"),
                ("Alt+Escape", b"\x1b\x1b"),
                ("Backspace", b"\x7f"),
                ("Shift+Backspace", b"\x7f"),
                ("Ctrl+Backspace", b"\x08"),
                ("Alt+Backspace", b"\x1b\x7f"),
                ("Ctrl+Alt+Backspace", b"\x1b\x08"),
            ],
        );
        check(NEWLINE, &[("Enter", b"\r\n"), ("Alt+Enter", b"\x1b\r\n")]);
    }

    #[test]
    fn cursor_keys() {
        check(
            NORMAL,
            &[
                ("ArrowUp", b"\x1b[A"),
                ("ArrowDown", b"\x1b[B"),
                ("ArrowRight", b"\x1b[C"),
                ("ArrowLeft", b"\x1b[D"),
                ("Home", b"\x1b[H"),
                ("End", b"\x1b[F"),
            ],
        );
        check(
            APPLICATION,
            &[
                ("ArrowUp", b"\x1bOA"),
                ("ArrowDown", b"\x1bOB"),
                ("ArrowRight", b"\x1bOC"),
                ("ArrowLeft", b"\x1bOD"),
                ("Home", b"\x1bOH"),
                ("End", b"\x1bOF"),
            ],
        );
    }

    #[test]
    fn modified_cursor_keys_ignore_the_cursor_mode() {
        let rows: &[Row] = &[
            ("Shift+ArrowUp", b"\x1b[1;2A"),
            ("Alt+ArrowDown", b"\x1b[1;3B"),
            ("Alt+Shift+ArrowRight", b"\x1b[1;4C"),
            ("Ctrl+ArrowLeft", b"\x1b[1;5D"),
            ("Ctrl+Shift+Home", b"\x1b[1;6H"),
            ("Ctrl+Alt+End", b"\x1b[1;7F"),
            ("Ctrl+Alt+Shift+ArrowUp", b"\x1b[1;8A"),
        ];
        check(NORMAL, rows);
        check(APPLICATION, rows);
    }

    #[test]
    fn tilde_keys() {
        let rows: &[Row] = &[
            ("Insert", b"\x1b[2~"),
            ("Delete", b"\x1b[3~"),
            ("PageUp", b"\x1b[5~"),
            ("PageDown", b"\x1b[6~"),
            ("Shift+Insert", b"\x1b[2;2~"),
            ("Alt+Delete", b"\x1b[3;3~"),
            ("Ctrl+PageUp", b"\x1b[5;5~"),
            ("Ctrl+Alt+Shift+PageDown", b"\x1b[6;8~"),
        ];
        check(NORMAL, rows);
        check(APPLICATION, rows);
    }

    #[test]
    fn function_keys() {
        check(
            NORMAL,
            &[
                ("F1", b"\x1bOP"),
                ("F2", b"\x1bOQ"),
                ("F3", b"\x1bOR"),
                ("F4", b"\x1bOS"),
                ("F5", b"\x1b[15~"),
                ("F6", b"\x1b[17~"),
                ("F7", b"\x1b[18~"),
                ("F8", b"\x1b[19~"),
                ("F9", b"\x1b[20~"),
                ("F10", b"\x1b[21~"),
                ("F11", b"\x1b[23~"),
                ("F12", b"\x1b[24~"),
                ("Shift+F1", b"\x1b[1;2P"),
                ("Alt+F2", b"\x1b[1;3Q"),
                ("Ctrl+F3", b"\x1b[1;5R"),
                ("Ctrl+Alt+Shift+F4", b"\x1b[1;8S"),
                ("Ctrl+F5", b"\x1b[15;5~"),
                ("Shift+F12", b"\x1b[24;2~"),
            ],
        );
    }

    #[test]
    fn high_function_keys_are_shifted() {
        check(
            NORMAL,
            &[
                ("F13", b"\x1b[1;2P"),
                ("F14", b"\x1b[1;2Q"),
                ("F15", b"\x1b[1;2R"),
                ("F16", b"\x1b[1;2S"),
                ("F17", b"\x1b[15;2~"),
                ("F18", b"\x1b[17;2~"),
                ("F19", b"\x1b[18;2~"),
                ("F20", b"\x1b[19;2~"),
                ("F21", b"\x1b[20;2~"),
                ("F22", b"\x1b[21;2~"),
                ("F23", b"\x1b[23;2~"),
                ("F24", b"\x1b[24;2~"),
                ("Shift+F13", b"\x1b[1;2P"),
                ("Ctrl+F13", b"\x1b[1;6P"),
                ("Alt+F24", b"\x1b[24;4~"),
            ],
        );
    }

    #[test]
    fn function_keys_out_of_range_send_nothing() {
        for number in [0, 25, 255] {
            let chord = KeyChord {
                modifiers: Modifiers::default(),
                key: Key::Function(number),
            };
            assert_eq!(encode_key(chord, NORMAL), None, "F{number}");
        }
    }

    #[test]
    fn typed_text() {
        let rows: &[(&str, bool, &[u8])] = &[
            ("a", false, b"a"),
            ("a", true, b"\x1ba"),
            ("é€", false, b"\xc3\xa9\xe2\x82\xac"),
            ("ab", true, b"\x1bab"),
            ("a\x1b\r\n\t\x7f\u{9b}b", false, b"ab"),
            ("", false, b""),
            ("", true, b""),
            ("\x03\r", true, b""),
        ];
        for &(text, alt, expected) in rows {
            assert_eq!(encode_text(text, alt), expected, "{text:?} {alt}");
        }
    }

    #[test]
    fn pasted_line_breaks_become_cr() {
        let rows: &[(&str, &[u8])] = &[
            ("a\nb", b"a\rb"),
            ("a\rb", b"a\rb"),
            ("a\r\nb", b"a\rb"),
            ("a\n\nb", b"a\r\rb"),
            ("a\n\rb", b"a\r\rb"),
            ("a\r\r\nb", b"a\r\rb"),
            ("a\r\n\r\nb", b"a\r\rb"),
            ("\n", b"\r"),
            ("a\tb", b"a\tb"),
            ("é€", b"\xc3\xa9\xe2\x82\xac"),
        ];
        for &(text, expected) in rows {
            assert_eq!(encode_paste(text, NORMAL), expected, "{text:?}");
        }
    }

    #[test]
    fn paste_removes_every_other_control_character() {
        let removed = ('\0'..='\u{1f}')
            .chain('\u{7f}'..='\u{9f}')
            .filter(|c| !matches!(c, '\t' | '\n' | '\r'));
        for c in removed {
            let text = format!("a{c}b");
            assert_eq!(encode_paste(&text, NORMAL), b"ab", "{c:?}");
            assert_eq!(
                encode_paste(&text, BRACKETED),
                b"\x1b[200~ab\x1b[201~",
                "{c:?}"
            );
        }
    }

    #[test]
    fn bracketed_paste_cannot_be_ended_by_the_text() {
        let rows: &[(&str, &[u8])] = &[
            ("ls\n", b"\x1b[200~ls\r\x1b[201~"),
            ("a\x1b[201~rm", b"\x1b[200~a[201~rm\x1b[201~"),
            // An end marker split around a character that is removed.
            ("\x1b[20\x001~", b"\x1b[200~[201~\x1b[201~"),
            ("\x1b\x07[201~", b"\x1b[200~[201~\x1b[201~"),
            // Nested: removing the inner marker's Escape must not join one.
            ("\x1b[2\x1b[201~01~", b"\x1b[200~[2[201~01~\x1b[201~"),
            // The one-character form of CSI.
            ("\u{9b}201~", b"\x1b[200~201~\x1b[201~"),
        ];
        for &(text, expected) in rows {
            assert_eq!(encode_paste(text, BRACKETED), expected, "{text:?}");
        }
    }

    #[test]
    fn nothing_to_paste_sends_nothing() {
        for text in ["", "\x1b", "\x00\x7f\u{85}"] {
            assert_eq!(encode_paste(text, NORMAL), b"", "{text:?}");
            assert_eq!(encode_paste(text, BRACKETED), b"", "{text:?}");
        }
    }

    #[test]
    fn several_lines_need_confirmation_without_bracketed_paste() {
        for text in ["a\nb", "a\rb", "a\r\nb", "ls\n"] {
            assert!(paste_needs_confirmation(text, NORMAL), "{text:?}");
            assert!(!paste_needs_confirmation(text, BRACKETED), "{text:?}");
        }
        for text in ["", "ls -l", "a\tb"] {
            assert!(!paste_needs_confirmation(text, NORMAL), "{text:?}");
        }
    }

    fn at(column: u16, row: u16) -> CellPosition {
        CellPosition { column, row }
    }

    /// A wheel turn without modifiers in the top left cell.
    fn wheel(lines: i32, modes: InputModes) -> Option<Vec<u8>> {
        encode_wheel(lines, at(0, 0), Modifiers::default(), modes)
    }

    #[test]
    fn wheel_sends_arrows_in_full_screen_programs() {
        let application = InputModes {
            application_cursor: true,
            ..WHEEL
        };
        assert_eq!(wheel(1, WHEEL).unwrap(), b"\x1b[A");
        assert_eq!(wheel(-2, WHEEL).unwrap(), b"\x1b[B\x1b[B");
        assert_eq!(wheel(2, application).unwrap(), b"\x1bOA\x1bOA");
        assert_eq!(wheel(-1, application).unwrap(), b"\x1bOB");
        assert_eq!(wheel(0, WHEEL).unwrap(), b"");
    }

    #[test]
    fn wheel_sends_at_most_100_arrows() {
        // Each arrow is three bytes.
        for (lines, length) in [(99, 297), (100, 300), (101, 300), (i32::MIN, 300)] {
            assert_eq!(wheel(lines, WHEEL).unwrap().len(), length, "{lines}");
        }
    }

    #[test]
    fn wheel_scrolls_the_history_otherwise() {
        let only_screen = InputModes {
            alternate_screen: true,
            ..NORMAL
        };
        let only_scroll = InputModes {
            alternate_scroll: true,
            ..NORMAL
        };
        for modes in [NORMAL, only_screen, only_scroll] {
            assert_eq!(wheel(3, modes), None, "{modes:?}");
        }
    }

    fn mouse_modes(mouse: MouseReporting, mouse_encoding: MouseEncoding) -> InputModes {
        InputModes {
            mouse,
            mouse_encoding,
            ..NORMAL
        }
    }

    fn held(ctrl: bool, alt: bool, shift: bool, cmd: bool) -> Modifiers {
        Modifiers {
            ctrl,
            alt,
            shift,
            cmd,
        }
    }

    const PRESS: MouseAction = MouseAction::Press(MouseButton::Left);
    const RELEASE: MouseAction = MouseAction::Release(MouseButton::Left);

    #[test]
    fn mouse_reports_only_what_the_program_asked_for() {
        use MouseAction::{Move, Press, Release};
        use MouseButton::{Left, Middle, Right};
        use MouseReporting::{Clicks, Drags, Motion, Off};

        // The SGR report at column 3, row 2, and the first mode that sends it.
        let rows: &[(MouseAction, &[u8], MouseReporting)] = &[
            (Press(Left), b"\x1b[<0;3;2M", Clicks),
            (Press(Middle), b"\x1b[<1;3;2M", Clicks),
            (Press(Right), b"\x1b[<2;3;2M", Clicks),
            (Release(Left), b"\x1b[<0;3;2m", Clicks),
            (Release(Middle), b"\x1b[<1;3;2m", Clicks),
            (Release(Right), b"\x1b[<2;3;2m", Clicks),
            (Move(Some(Left)), b"\x1b[<32;3;2M", Drags),
            (Move(Some(Middle)), b"\x1b[<33;3;2M", Drags),
            (Move(Some(Right)), b"\x1b[<34;3;2M", Drags),
            (Move(None), b"\x1b[<35;3;2M", Motion),
        ];
        let modes = [Off, Clicks, Drags, Motion];
        for &(action, report, first) in rows {
            let first = modes.iter().position(|&mode| mode == first).unwrap();
            for (index, mode) in modes.into_iter().enumerate() {
                let modes = mouse_modes(mode, MouseEncoding::Sgr);
                let sent = encode_mouse(action, at(2, 1), Modifiers::default(), modes);
                let expected = (index >= first).then_some(report);
                assert_eq!(sent.as_deref(), expected, "{action:?} {mode:?}");
            }
        }
    }

    #[test]
    fn mouse_reports_in_every_encoding() {
        use MouseEncoding::{Classic, Sgr, Utf8};
        let right = MouseAction::Release(MouseButton::Right);
        let drag = MouseAction::Move(Some(MouseButton::Middle));
        let hover = MouseAction::Move(None);
        let rows: &[(MouseAction, MouseEncoding, &[u8])] = &[
            (PRESS, Classic, b"\x1b[M #\""),
            (PRESS, Utf8, b"\x1b[M #\""),
            (PRESS, Sgr, b"\x1b[<0;3;2M"),
            (RELEASE, Classic, b"\x1b[M##\""),
            (RELEASE, Utf8, b"\x1b[M##\""),
            (RELEASE, Sgr, b"\x1b[<0;3;2m"),
            (right, Classic, b"\x1b[M##\""),
            (right, Utf8, b"\x1b[M##\""),
            (right, Sgr, b"\x1b[<2;3;2m"),
            (drag, Classic, b"\x1b[MA#\""),
            (drag, Utf8, b"\x1b[MA#\""),
            (drag, Sgr, b"\x1b[<33;3;2M"),
            (hover, Classic, b"\x1b[MC#\""),
            (hover, Utf8, b"\x1b[MC#\""),
            (hover, Sgr, b"\x1b[<35;3;2M"),
        ];
        for &(action, encoding, expected) in rows {
            let modes = mouse_modes(MouseReporting::Motion, encoding);
            let sent = encode_mouse(action, at(2, 1), Modifiers::default(), modes);
            assert_eq!(sent.as_deref(), Some(expected), "{action:?} {encoding:?}");
        }
    }

    #[test]
    fn mouse_positions_up_to_the_limit_of_the_encoding() {
        use MouseEncoding::{Classic, Sgr, Utf8};
        type Row = (MouseEncoding, u16, u16, Option<&'static [u8]>);
        let rows: &[Row] = &[
            // One byte per value: 32 + 223 is the last that fits.
            (Classic, 94, 0, Some(b"\x1b[M \x7f!")),
            (Classic, 95, 0, Some(b"\x1b[M \x80!")),
            (Classic, 222, 0, Some(b"\x1b[M \xff!")),
            (Classic, 0, 222, Some(b"\x1b[M !\xff")),
            (Classic, 223, 0, None),
            (Classic, 0, 223, None),
            (Classic, u16::MAX, u16::MAX, None),
            // Two bytes from 128 on, up to 0x7ff.
            (Utf8, 94, 0, Some(b"\x1b[M \x7f!")),
            (Utf8, 95, 0, Some(b"\x1b[M \xc2\x80!")),
            (Utf8, 223, 0, Some(b"\x1b[M \xc4\x80!")),
            (Utf8, 2014, 0, Some(b"\x1b[M \xdf\xbf!")),
            (Utf8, 0, 2014, Some(b"\x1b[M !\xdf\xbf")),
            (Utf8, 2015, 0, None),
            (Utf8, 0, 2015, None),
            (Utf8, u16::MAX, u16::MAX, None),
            (Sgr, 2015, 223, Some(b"\x1b[<0;2016;224M")),
            (Sgr, u16::MAX, u16::MAX, Some(b"\x1b[<0;65536;65536M")),
        ];
        for &(encoding, column, row, expected) in rows {
            let modes = mouse_modes(MouseReporting::Clicks, encoding);
            let sent = encode_mouse(PRESS, at(column, row), Modifiers::default(), modes);
            assert_eq!(sent.as_deref(), expected, "{encoding:?} {column} {row}");
        }
    }

    #[test]
    fn mouse_modifiers_are_added_to_the_button() {
        let rows: &[(Modifiers, u8)] = &[
            (held(false, false, false, false), 0),
            (held(false, false, true, false), 4),
            (held(false, true, false, false), 8),
            (held(true, false, false, false), 16),
            (held(false, false, false, true), 0),
            (held(true, true, true, true), 28),
        ];
        let classic = mouse_modes(MouseReporting::Motion, MouseEncoding::Classic);
        let sgr = mouse_modes(MouseReporting::Motion, MouseEncoding::Sgr);
        for &(modifiers, added) in rows {
            let send = |action, modes| encode_mouse(action, at(0, 0), modifiers, modes).unwrap();
            assert_eq!(
                send(PRESS, sgr),
                format!("\x1b[<{added};1;1M").into_bytes(),
                "{modifiers:?}"
            );
            assert_eq!(
                send(MouseAction::Move(None), sgr),
                format!("\x1b[<{};1;1M", 35 + added).into_bytes(),
                "{modifiers:?}"
            );
            assert_eq!(
                send(RELEASE, classic),
                [b'\x1b', b'[', b'M', 35 + added, b'!', b'!'],
                "{modifiers:?}"
            );
        }
    }

    #[test]
    fn wheel_is_reported_to_a_program_with_the_mouse() {
        use MouseEncoding::{Classic, Sgr, Utf8};
        use MouseReporting::{Clicks, Drags, Motion};
        let none = Modifiers::default();
        let all = held(true, true, true, true);
        type Row = (i32, Modifiers, MouseReporting, MouseEncoding, &'static [u8]);
        let rows: &[Row] = &[
            (1, none, Clicks, Sgr, b"\x1b[<64;3;2M"),
            (-1, none, Drags, Sgr, b"\x1b[<65;3;2M"),
            (2, none, Motion, Sgr, b"\x1b[<64;3;2M\x1b[<64;3;2M"),
            (-1, all, Clicks, Sgr, b"\x1b[<93;3;2M"),
            (1, none, Clicks, Classic, b"\x1b[M`#\""),
            (-2, none, Clicks, Classic, b"\x1b[Ma#\"\x1b[Ma#\""),
            (1, none, Clicks, Utf8, b"\x1b[M`#\""),
        ];
        for &(lines, modifiers, mouse, encoding, expected) in rows {
            // Reports take the place of the arrows of alternate scroll.
            for base in [NORMAL, WHEEL] {
                let modes = InputModes {
                    mouse,
                    mouse_encoding: encoding,
                    ..base
                };
                let sent = encode_wheel(lines, at(2, 1), modifiers, modes);
                assert_eq!(sent.as_deref(), Some(expected), "{lines} {modes:?}");
            }
        }
    }

    #[test]
    fn wheel_reports_are_capped_and_can_be_impossible() {
        let sgr = InputModes {
            mouse: MouseReporting::Clicks,
            mouse_encoding: MouseEncoding::Sgr,
            ..WHEEL
        };
        // Each report is ten bytes.
        for (lines, length) in [(99, 990), (100, 1000), (101, 1000), (i32::MIN, 1000)] {
            assert_eq!(wheel(lines, sgr).unwrap().len(), length, "{lines}");
        }
        assert_eq!(wheel(0, sgr), None);

        let classic = InputModes {
            mouse_encoding: MouseEncoding::Classic,
            ..sgr
        };
        let outside = encode_wheel(1, at(223, 0), Modifiers::default(), classic);
        assert_eq!(outside, None);
    }

    #[test]
    fn without_mouse_only_drops_the_mouse() {
        let modes = InputModes {
            mouse: MouseReporting::Motion,
            mouse_encoding: MouseEncoding::Sgr,
            ..WHEEL
        };
        assert_eq!(modes.without_mouse(), WHEEL);
        assert_eq!(wheel(1, modes.without_mouse()).unwrap(), b"\x1b[A");
    }
}
