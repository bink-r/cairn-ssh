//! Follows the command that the user types at the prompt of the shell.
//!
//! The shell alone knows what the line is: it may have been corrected, completed,
//! or taken from its history. So the line is read from the screen. What stands
//! before it, the prompt, is what was left of the cursor at the first key. Whatever
//! does not look like that any more, such as a search in the history, is left alone.
//!
//! What is typed without an echo, such as a password, is never on the screen, so it
//! is never part of a command here.

use alacritty_terminal::Term;
use alacritty_terminal::event::EventListener;
use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Column, Line, Point};
use alacritty_terminal::term::TermMode;
use alacritty_terminal::term::cell::Flags;

use super::snapshot::CellPosition;

/// The most rows that one command may take.
const MAX_ROWS: usize = 64;

/// The most characters of the answer to a command that are looked at.
const MAX_ANSWER: usize = 400;

/// The longest text that is remembered as sent and not yet echoed.
const MAX_SENT: usize = 4096;

/// Prompts of common shells end with these. Others are learned.
const PROMPT_ENDS: [char; 3] = ['$', '#', '%'];

/// The line at the prompt, as it is on the screen now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandLine {
    /// The whole command.
    pub text: String,
    /// Whether the cursor is at the end of it.
    pub is_at_end: bool,
    /// What the shell has got, also if some of it is not on the screen yet. `None`
    /// while that is not certain.
    pub sent: Option<String>,
    /// Where each character of `text` is, or `None` if it is out of view.
    pub cells: Vec<Option<CellPosition>>,
}

/// A command that was run, and the beginning of what came back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Answered {
    pub(crate) command: String,
    pub(crate) answer: String,
}

/// What stands around the command. It does not change while the user types.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Prompt {
    before: Vec<char>,
    /// Some shells also write something at the right edge.
    right: Vec<char>,
}

/// How much is known about what the shell has got.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Sent {
    /// Exactly this.
    Known(String),
    /// A key was sent that only the shell understands, and it has not answered.
    Unknown,
    /// The shell has answered, so it is what the screen shows.
    AsShown,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
enum State {
    /// Nothing was typed since the last Enter.
    #[default]
    Fresh,
    /// This line is not a command, or it is not certain that it is one.
    Ignored,
    Typing {
        prompt: Prompt,
        sent: Sent,
    },
    /// Enter was sent. The line is read when the shell goes to the next one,
    /// because the last characters may not be on the screen before.
    Entered {
        prompt: Prompt,
        /// The user already types on, which is not followed.
        typed_ahead: bool,
    },
}

/// What the bytes from the user mean for the line.
enum Input<'a> {
    Enter,
    /// The line is given up.
    Abort,
    Text(&'a str),
    /// Something with several lines.
    Lines,
    Other,
}

impl<'a> Input<'a> {
    fn of(bytes: &'a [u8]) -> Self {
        match bytes {
            b"\r" | b"\r\n" => return Self::Enter,
            // Ctrl+C and Ctrl+D.
            b"\x03" | b"\x04" => return Self::Abort,
            _ => {}
        }
        let pasted = bytes
            .strip_prefix(b"\x1b[200~")
            .and_then(|rest| rest.strip_suffix(b"\x1b[201~"));
        let bytes = pasted.unwrap_or(bytes);
        if bytes.iter().any(|byte| matches!(byte, b'\r' | b'\n')) {
            return Self::Lines;
        }
        match std::str::from_utf8(bytes) {
            Ok(text) if !text.contains(char::is_control) => Self::Text(text),
            _ => Self::Other,
        }
    }
}

/// Follows what is typed, see the description of this module.
#[derive(Debug, Default)]
pub(super) struct Follower {
    state: State,
    is_off: bool,
    /// The end of the first prompt after the login, if it is an unusual one.
    learned: Option<char>,
    /// The word that it begins with.
    learned_start: String,
    has_learned: bool,
    entered: Vec<String>,
    /// The last command, while its answer comes in.
    answering: Option<Answered>,
    answered: Vec<Answered>,
}

impl Follower {
    /// Does nothing from now on. For a shell that suggests commands itself.
    pub(super) fn turn_off(&mut self) {
        *self = Self {
            is_off: true,
            ..Self::default()
        };
    }

    /// Call this with everything the user sends, before it is sent.
    pub(super) fn before_input<T: EventListener>(&mut self, term: &Term<T>, bytes: &[u8]) {
        if self.is_off || bytes.is_empty() {
            return;
        }
        let answering = self.answering.take();
        if term.mode().contains(TermMode::ALT_SCREEN) {
            self.state = State::Fresh;
            return;
        }

        let input = Input::of(bytes);
        if self.state == State::Fresh && !matches!(input, Input::Enter | Input::Abort) {
            self.state = match self.read_prompt(term) {
                Some(prompt) => {
                    // Back at the prompt, so the answer is complete.
                    self.answered.extend(answering);
                    State::Typing {
                        prompt,
                        sent: Sent::Known(String::new()),
                    }
                }
                None => State::Ignored,
            };
        }

        self.state = match (std::mem::take(&mut self.state), input) {
            (State::Entered { prompt, .. }, input) => State::Entered {
                prompt,
                // Another Enter ends what was typed ahead.
                typed_ahead: !matches!(input, Input::Enter),
            },
            (_, Input::Abort) => State::Fresh,
            (State::Typing { prompt, .. }, Input::Enter) => State::Entered {
                prompt,
                typed_ahead: false,
            },
            (_, Input::Enter) => State::Fresh,
            (_, Input::Lines) => State::Ignored,
            (State::Typing { prompt, sent }, Input::Text(text)) => {
                let before = match sent {
                    Sent::Known(before) => Some(before),
                    Sent::Unknown => None,
                    Sent::AsShown => read(term).and_then(|line| line.typed(&prompt)),
                };
                let sent = match before {
                    Some(mut all) if all.len() + text.len() <= MAX_SENT => {
                        all.push_str(text);
                        Sent::Known(all)
                    }
                    _ => Sent::Unknown,
                };
                State::Typing { prompt, sent }
            }
            (State::Typing { prompt, .. }, Input::Other) => State::Typing {
                prompt,
                sent: Sent::Unknown,
            },
            (state, _) => state,
        };
    }

    /// Call this after output was processed.
    pub(super) fn after_output(&mut self) {
        if let State::Typing { sent, .. } = &mut self.state
            && *sent == Sent::Unknown
        {
            *sent = Sent::AsShown;
        }
    }

    /// Call this before the cursor goes to the next line because of the output.
    pub(super) fn before_line_feed<T: EventListener>(&mut self, term: &Term<T>) {
        if let Some(answering) = &mut self.answering
            && answering.answer.len() < MAX_ANSWER
        {
            answering.answer.push('\n');
        }
        if !matches!(self.state, State::Entered { .. }) {
            return;
        }
        let State::Entered {
            prompt,
            typed_ahead,
        } = std::mem::take(&mut self.state)
        else {
            return;
        };
        if typed_ahead {
            self.state = State::Ignored;
        }
        let command = read(term).and_then(|line| line.command(&prompt));
        if let Some(command) = command.filter(|command| !command.trim().is_empty()) {
            self.entered.push(command.clone());
            self.answering = Some(Answered {
                command,
                answer: String::new(),
            });
        }
    }

    /// Call this for every character of the output.
    pub(super) fn output(&mut self, character: char) {
        if let Some(answering) = &mut self.answering
            && answering.answer.len() < MAX_ANSWER
        {
            answering.answer.push(character);
        }
    }

    /// The commands that were run since the last call.
    pub(super) fn take_entered(&mut self) -> Vec<String> {
        std::mem::take(&mut self.entered)
    }

    /// The commands whose answer is known since the last call.
    pub(super) fn take_answered(&mut self) -> Vec<Answered> {
        std::mem::take(&mut self.answered)
    }

    /// The line that is being typed.
    pub(super) fn line<T: EventListener>(&self, term: &Term<T>) -> Option<CommandLine> {
        let State::Typing { prompt, sent } = &self.state else {
            return None;
        };
        if term.mode().contains(TermMode::ALT_SCREEN) {
            return None;
        }
        let line = read(term)?;
        let typed = line.typed(prompt)?;
        let command = line.command(prompt)?;
        let is_at_end = command.trim_end().len() <= typed.len();
        // Spaces at the end are only known to be typed if they are before the cursor.
        let text = if is_at_end { typed } else { command };
        let sent = match sent {
            // Without any echo it may be a password, which nobody may see.
            Sent::Known(sent) if text.is_empty() && !sent.is_empty() => None,
            // The rest is on its way.
            Sent::Known(sent) if sent.starts_with(&text) => Some(sent.clone()),
            Sent::AsShown => Some(text.clone()),
            Sent::Known(_) | Sent::Unknown => None,
        };
        let offset = term.grid().display_offset() as i32;
        let rows = term.screen_lines() as i32;
        let cells = line
            .characters
            .iter()
            .skip(prompt.before.len())
            .take(text.chars().count())
            .map(|(_, point)| {
                let row = point.line.0 + offset;
                // Both are below the size of the screen, which is made of `u16`.
                (0..rows).contains(&row).then_some(CellPosition {
                    column: point.column.0 as u16,
                    row: row as u16,
                })
            })
            .collect();
        Some(CommandLine {
            text,
            is_at_end,
            sent,
            cells,
        })
    }

    /// What is around the cursor, if it is the prompt of a shell.
    fn read_prompt<T: EventListener>(&mut self, term: &Term<T>) -> Option<Prompt> {
        let line = read(term)?;
        let (before, after) = line.characters.split_at_checked(line.cursor)?;
        let characters = |part: &[(char, Point)]| part.iter().map(|(c, _)| *c).collect();
        let before: Vec<char> = characters(before);
        let right: Vec<char> = characters(after);
        self.is_prompt(&before).then_some(Prompt { before, right })
    }

    /// Whether this is the prompt of a shell, and not a question or another program.
    fn is_prompt(&mut self, before: &[char]) -> bool {
        let text: String = before.iter().collect();
        let text = text.trim();
        let Some(end) = text.chars().next_back() else {
            return false;
        };
        if !self.has_learned {
            // The first prompt after the login is the one of the shell.
            self.has_learned = true;
            let is_question = matches!(end, ':' | '?' | '!' | '.' | ',' | ')' | ']' | '"' | '\'');
            if !end.is_alphanumeric() && !is_question {
                self.learned = Some(end);
                self.learned_start = first_word(text).to_owned();
            }
        }
        if is_psql(text) {
            return false;
        }
        if PROMPT_ENDS.contains(&end) {
            return true;
        }
        // Many programs have a prompt like `mysql>`, `>>>`, or `>`.
        let is_program = end == '>'
            && (first_word(text) != self.learned_start
                || text
                    .trim_end_matches('>')
                    .chars()
                    .all(|c| c.is_alphanumeric()));
        self.learned == Some(end) && !is_program
    }
}

/// The letters and digits at the start of a prompt, such as the name of the user.
fn first_word(prompt: &str) -> &str {
    let end = prompt.find(|c: char| !c.is_alphanumeric());
    &prompt[..end.unwrap_or(prompt.len())]
}

/// Whether this is the prompt of `psql` for an administrator, which ends like the
/// one of a shell: the name of the database, what the program waits for, whether a
/// transaction is open, and `#`. Passwords of a database are typed there.
fn is_psql(prompt: &str) -> bool {
    let Some(prompt) = prompt.strip_suffix('#') else {
        return false;
    };
    let is_name = |prompt: &str| {
        let name = prompt.strip_suffix(['=', '-', '*', '(', '\'', '"', '$', '^', '!']);
        name.is_some_and(|name| {
            let is_part = |c: char| c.is_alphanumeric() || matches!(c, '_' | '-' | '.');
            !name.is_empty() && name.chars().all(is_part)
        })
    };
    is_name(prompt) || prompt.strip_suffix(['*', '!', '?']).is_some_and(is_name)
}

/// The line with the cursor, with all its rows if it was too long for one.
struct ScreenLine {
    characters: Vec<(char, Point)>,
    /// How many characters are before the cursor.
    cursor: usize,
}

impl ScreenLine {
    /// The characters after the prompt, or `None` if the prompt is not there.
    fn after_prompt(&self, prompt: &Prompt) -> Option<&[(char, Point)]> {
        let (before, after) = self.characters.split_at_checked(prompt.before.len())?;
        let is_same = before.iter().map(|(c, _)| c).eq(prompt.before.iter());
        is_same.then_some(after)
    }

    /// What is between the prompt and the cursor.
    fn typed(&self, prompt: &Prompt) -> Option<String> {
        let after = self.after_prompt(prompt)?;
        let length = self.cursor.checked_sub(prompt.before.len())?;
        Some(after.get(..length)?.iter().map(|(c, _)| *c).collect())
    }

    /// Everything after the prompt, without what the shell writes at the right.
    fn command(&self, prompt: &Prompt) -> Option<String> {
        let command: String = self.after_prompt(prompt)?.iter().map(|(c, _)| *c).collect();
        let right: String = prompt.right.iter().collect();
        let right = right.trim();
        let command = command.trim_end();
        let command = if right.is_empty() {
            command
        } else {
            command.strip_suffix(right).unwrap_or(command).trim_end()
        };
        Some(command.to_owned())
    }
}

/// Reads the line with the cursor. `None` if it is too long, or if a part of it is
/// hidden, which programs do with secrets.
fn read<T: EventListener>(term: &Term<T>) -> Option<ScreenLine> {
    let grid = term.grid();
    let cursor = grid.cursor.point;
    let continues = |line: i32| {
        let last = grid[Line(line)][..].last();
        last.is_some_and(|cell| cell.flags.contains(Flags::WRAPLINE))
    };
    let mut first = cursor.line.0;
    while first > grid.topmost_line().0 && continues(first - 1) {
        first -= 1;
        if (cursor.line.0 - first) as usize > MAX_ROWS {
            return None;
        }
    }
    let mut last = cursor.line.0;
    while last < grid.bottommost_line().0 && continues(last) {
        last += 1;
        if (last - first) as usize > MAX_ROWS {
            return None;
        }
    }

    let mut characters = Vec::new();
    let mut before = None;
    for line in first..=last {
        let row = &grid[Line(line)][..];
        let is_cursor_row = line == cursor.line.0;
        let used = if line < last {
            row.len()
        } else {
            let text = row.iter().rposition(|cell| cell.c != ' ');
            let used = text.map_or(0, |last| last + 1);
            if is_cursor_row {
                used.max(cursor.column.0)
            } else {
                used
            }
        };
        for (column, cell) in row.iter().enumerate().take(used) {
            if is_cursor_row && column == cursor.column.0 && !grid.cursor.input_needs_wrap {
                before = Some(characters.len());
            }
            if cell.flags.contains(Flags::HIDDEN) {
                return None;
            }
            let spacers = Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER;
            if cell.flags.intersects(spacers) {
                continue;
            }
            let point = Point::new(Line(line), Column(column));
            let character = if cell.c.is_control() { ' ' } else { cell.c };
            characters.push((character, point));
            let marks = cell.zerowidth().into_iter().flatten();
            characters.extend(marks.map(|mark| (*mark, point)));
        }
        if is_cursor_row && before.is_none() {
            before = Some(characters.len());
        }
    }
    Some(ScreenLine {
        characters,
        cursor: before?,
    })
}

#[cfg(test)]
mod tests;
