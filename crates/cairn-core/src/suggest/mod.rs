//! Suggests commands while the user types, remembers them, and finds names that the
//! server does not know.
//!
//! What is remembered of one server is never suggested on another. On disk it is
//! encrypted, with a key in the keychain. Nothing here runs a command: a suggestion
//! only becomes text at the prompt, and only when the user takes it.

mod common;
mod error;
mod file;
mod history;
mod programs;
mod sensitive;
mod store;
mod words;

use std::collections::{BTreeSet, HashSet};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

pub use error::CommandsError;
use history::History;
pub(crate) use programs::{PROBE, Programs};
pub(crate) use store::Commands;

use crate::hosts::HostId;
use crate::terminal::{Answered, CellPosition, CommandLine};

/// The most aliases and functions of the user that are learned.
const MAX_LEARNED: usize = 500;

/// What the user wants to have of all this.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CommandOptions {
    /// Show the rest of a command that begins with what is typed.
    pub suggest: bool,
    /// Mark names of commands that the server does not know.
    pub mark_unknown: bool,
    /// Remember what is run. What is known already stays.
    pub remember: bool,
    /// Start the shell fish in place of another one if the server has it. Not without
    /// being asked: the aliases of the user are in their own shell.
    pub start_fish: bool,
}

impl CommandOptions {
    /// Whether it matters what the server has.
    pub(crate) fn need_programs(self) -> bool {
        self.suggest || self.mark_unknown || self.start_fish
    }
}

impl Default for CommandOptions {
    fn default() -> Self {
        Self {
            suggest: true,
            mark_unknown: true,
            remember: true,
            start_fish: false,
        }
    }
}

/// What to show at the line that the user types.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LineHint {
    /// What to show after the cursor. It is not at the prompt until the user takes
    /// it.
    pub suggestion: Option<String>,
    /// The cells with names of commands that the server does not know.
    pub unknown: Vec<CellPosition>,
}

/// How much of a suggestion to take.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Take {
    /// All of it.
    All,
    /// Up to the end of the next word.
    Word,
}

/// The commands of one server. All sessions with it share them.
#[derive(Default)]
pub(crate) struct HostCommands {
    /// `None` for a server that is not saved. Its commands never go to disk.
    id: Option<HostId>,
    known: Mutex<Known>,
    /// Somebody is about to write the changes.
    pub(crate) is_saving: AtomicBool,
}

#[derive(Default)]
struct Known {
    history: History,
    /// Aliases and functions that worked although they are no programs.
    learned: BTreeSet<String>,
    /// What is not on disk yet, the oldest first.
    changes: Vec<Change>,
    /// Goes up when everything is forgotten, so that a slow write cannot bring it
    /// back.
    forgotten: u64,
}

#[derive(Clone)]
enum Change {
    Add(String),
    Remove(String),
    Learn(String),
}

impl Known {
    fn apply(&mut self, change: &Change) -> bool {
        match change {
            Change::Add(command) => self.history.add(command),
            Change::Remove(command) => {
                self.history.remove(command);
                true
            }
            Change::Learn(name) => {
                self.learned.len() < MAX_LEARNED && self.learned.insert(name.clone())
            }
        }
    }

    fn change(&mut self, change: Change) -> bool {
        let is_new = self.apply(&change);
        if is_new {
            self.changes.push(change);
        }
        is_new
    }
}

impl HostCommands {
    fn new(id: Option<HostId>) -> Self {
        Self {
            id,
            ..Self::default()
        }
    }

    fn known(&self) -> MutexGuard<'_, Known> {
        self.known.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn forget(&self) {
        let mut known = self.known();
        *known = Known {
            forgotten: known.forgotten + 1,
            ..Known::default()
        };
    }
}

/// Helps with the line in one session.
pub(crate) struct Guide {
    commands: Arc<HostCommands>,
    /// `None` as long as the server has not told.
    programs: Option<HashSet<String>>,
}

impl Guide {
    pub(crate) fn new(commands: Arc<HostCommands>) -> Self {
        Self {
            commands,
            programs: None,
        }
    }

    pub(crate) fn commands(&self) -> &Arc<HostCommands> {
        &self.commands
    }

    /// Takes over what the server has. `None` if it is another shell, or if nobody
    /// knows.
    pub(crate) fn set_programs(&mut self, programs: Option<HashSet<String>>) {
        self.programs = programs;
    }

    /// The whole command that is suggested for `line`.
    fn suggestion(&self, line: &CommandLine) -> Option<String> {
        let sent = line.sent.as_deref().filter(|_| line.is_at_end)?;
        // A space in front says that this command is private.
        if sent.is_empty() || sent.starts_with(char::is_whitespace) {
            return None;
        }
        if let Some(own) = self.commands.known().history.find(sent) {
            return Some(own.to_owned());
        }
        common::find(sent, self.programs.as_ref()?).map(str::to_owned)
    }

    /// What to show for `line`.
    pub(crate) fn hint(&self, line: &CommandLine, options: CommandOptions) -> LineHint {
        let suggestion = options
            .suggest
            .then(|| self.suggestion(line))
            .flatten()
            .and_then(|command| command.strip_prefix(&line.text).map(str::to_owned));
        let mut unknown = Vec::new();
        if options.mark_unknown {
            for name in self.unknown_names(&line.text) {
                let first = line.text[..name.start].chars().count();
                let length = line.text[name].chars().count();
                let cells = line.cells.iter().skip(first).take(length);
                unknown.extend(cells.flatten().copied());
            }
        }
        LineHint {
            suggestion,
            unknown,
        }
    }

    /// What has to be typed to take the suggestion for `line`.
    pub(crate) fn take(
        &self,
        line: &CommandLine,
        options: CommandOptions,
        take: Take,
    ) -> Option<String> {
        if !options.suggest {
            return None;
        }
        let command = self.suggestion(line)?;
        let rest = command.strip_prefix(line.sent.as_deref()?)?;
        let end = match take {
            Take::All => rest.len(),
            Take::Word => {
                let word = rest.find(|c: char| !c.is_whitespace())?;
                rest[word..]
                    .find(char::is_whitespace)
                    .map_or(rest.len(), |end| word + end)
            }
        };
        Some(rest[..end].to_owned())
    }

    /// The names of programs in `command` that nobody knows.
    fn unknown_names(&self, command: &str) -> Vec<std::ops::Range<usize>> {
        let Some(programs) = &self.programs else {
            return Vec::new();
        };
        let known = self.commands.known();
        let mut names = words::program_names(command);
        names.retain(|name| {
            let name = &command[name.clone()];
            !(words::is_shell_word(name) || programs.contains(name) || known.learned.contains(name))
        });
        names
    }

    /// Remembers a command that was run. Returns whether that changed anything.
    pub(crate) fn ran(&self, command: &str) -> bool {
        let command = command.trim_end();
        self.commands
            .known()
            .change(Change::Add(command.to_owned()))
    }

    /// Learns from the answer to a command: which names exist after all, and which
    /// command was only a typing error. Returns whether that changed anything.
    pub(crate) fn heard(&self, answered: &Answered) -> bool {
        let command = answered.command.trim_end();
        // With a space after it, the last name counts as finished.
        let finished = format!("{command} ");
        let unknown = self.unknown_names(&finished);
        let mut has_changed = false;
        for name in unknown {
            let name = &finished[name];
            let change = if is_refusal(&answered.answer, name) {
                Change::Remove(command.to_owned())
            } else {
                Change::Learn(name.to_owned())
            };
            has_changed |= self.commands.known().change(change);
        }
        has_changed
    }
}

/// Whether a shell says that there is no `name`. Not every shell says it in English,
/// but they all begin with their own name.
fn is_refusal(answer: &str, name: &str) -> bool {
    answer.lines().any(|line| {
        line.contains(name) && (line.contains("sh: ") || line.to_lowercase().contains("not found"))
    })
}

#[cfg(test)]
mod tests;
