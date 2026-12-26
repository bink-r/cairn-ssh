//! The commands of one server, the newest last.

use super::sensitive::is_sensitive;

/// The most commands that are kept.
pub(super) const MAX_COMMANDS: usize = 5000;

/// The longest command that is kept, in bytes.
const MAX_LENGTH: usize = 2000;

/// Whether a command may be kept. Not what the user began with a space, which is
/// the usual way to say so, and not what seems to hold a secret.
pub(super) fn may_remember(command: &str) -> bool {
    !command.trim().is_empty()
        && !command.starts_with(char::is_whitespace)
        && command.len() <= MAX_LENGTH
        && !command.contains(is_invisible)
        && !is_sensitive(command)
}

/// Characters that do something else than what the user sees.
fn is_invisible(c: char) -> bool {
    c.is_control()
        || matches!(c,
            '\u{200b}'..='\u{200f}'
            | '\u{2028}'..='\u{202e}'
            | '\u{2060}'..='\u{206f}'
            | '\u{feff}')
}

/// Commands without doubles, the newest last.
#[derive(Default, Clone, PartialEq, Eq)]
pub(super) struct History {
    commands: Vec<String>,
}

impl History {
    /// Adds a command as the newest one, if it may be kept. Returns whether it was.
    pub(super) fn add(&mut self, command: &str) -> bool {
        let command = command.trim_end();
        if !may_remember(command) {
            return false;
        }
        self.remove(command);
        self.commands.push(command.to_owned());
        let surplus = self.commands.len().saturating_sub(MAX_COMMANDS);
        self.commands.drain(..surplus);
        true
    }

    pub(super) fn remove(&mut self, command: &str) {
        self.commands.retain(|known| known != command);
    }

    /// The newest command that begins with `typed` and is longer.
    pub(super) fn find(&self, typed: &str) -> Option<&str> {
        let mut newest_first = self.commands.iter().rev();
        newest_first
            .find(|command| command.len() > typed.len() && command.starts_with(typed))
            .map(String::as_str)
    }

    pub(super) fn iter(&self) -> impl Iterator<Item = &str> {
        self.commands.iter().map(String::as_str)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_newest_first() {
        let mut history = History::default();
        for command in ["git status", "git push", "ls", "git status"] {
            assert!(history.add(command));
        }
        assert_eq!(
            history.iter().collect::<Vec<_>>(),
            ["git push", "ls", "git status"]
        );
        assert_eq!(history.find("git"), Some("git status"));
        assert_eq!(history.find("git p"), Some("git push"));
        assert_eq!(history.find("git status"), None);
        assert_eq!(history.find("Git"), None);
        history.remove("git status");
        assert_eq!(history.find("git"), Some("git push"));
    }

    #[test]
    fn some_commands_are_not_kept() {
        let mut history = History::default();
        let long = "x".repeat(MAX_LENGTH + 1);
        for command in [
            "",
            "  ",
            " ls",
            "\tls",
            "a\nb",
            "a\x1b[A",
            &long,
            "TOKEN=abc x",
        ] {
            assert!(!history.add(command), "{command:?}");
        }
        assert_eq!(history.iter().count(), 0);
        assert!(history.add("ls  "));
        assert_eq!(history.find("l"), Some("ls"));
    }

    #[test]
    fn the_oldest_make_room() {
        let mut history = History::default();
        for number in 0..MAX_COMMANDS + 10 {
            history.add(&format!("echo {number}"));
        }
        assert_eq!(history.iter().count(), MAX_COMMANDS);
        assert_eq!(history.iter().next(), Some("echo 10"));
    }

    #[test]
    fn finding_is_quick() {
        let commands = (0..MAX_COMMANDS)
            .map(|n| format!("echo {n} {}", "x".repeat(100)))
            .collect();
        let history = History { commands };
        let started = std::time::Instant::now();
        for _ in 0..100 {
            assert_eq!(history.find("no such command"), None);
        }
        // Under a millisecond each, also in a debug build on a slow computer.
        assert!(
            started.elapsed().as_millis() < 500,
            "{:?}",
            started.elapsed()
        );
    }
}
