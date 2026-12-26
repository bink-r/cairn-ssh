//! Finds the names of the programs in a command.

use std::ops::Range;

/// Words that the shell itself understands: those of POSIX, bash, and zsh.
const SHELL_WORDS: &[&str] = &[
    "!",
    "[",
    "[[",
    "]]",
    "alias",
    "autoload",
    "bg",
    "bind",
    "bindkey",
    "break",
    "builtin",
    "caller",
    "case",
    "cd",
    "command",
    "compdef",
    "compgen",
    "complete",
    "compopt",
    "continue",
    "coproc",
    "declare",
    "dirs",
    "disable",
    "disown",
    "do",
    "done",
    "echo",
    "elif",
    "else",
    "enable",
    "esac",
    "eval",
    "exec",
    "exit",
    "export",
    "false",
    "fc",
    "fg",
    "fi",
    "float",
    "for",
    "function",
    "functions",
    "getopts",
    "hash",
    "help",
    "history",
    "if",
    "in",
    "integer",
    "jobs",
    "kill",
    "let",
    "local",
    "logout",
    "mapfile",
    "popd",
    "print",
    "printf",
    "pushd",
    "pwd",
    "read",
    "readarray",
    "readonly",
    "rehash",
    "repeat",
    "return",
    "select",
    "set",
    "setopt",
    "shift",
    "shopt",
    "source",
    "suspend",
    "test",
    "then",
    "time",
    "times",
    "trap",
    "true",
    "type",
    "typeset",
    "ulimit",
    "umask",
    "unalias",
    "unfunction",
    "unset",
    "unsetopt",
    "until",
    "vared",
    "wait",
    "whence",
    "where",
    "which",
    "while",
    "zmodload",
    "zstyle",
    "{",
    "}",
    ".",
    ":",
];

/// These run the program that comes after them.
const BEFORE_A_PROGRAM: &[&str] = &[
    "!", "command", "do", "doas", "elif", "else", "exec", "if", "nohup", "sudo", "then", "time",
    "until", "while", "{",
];

/// Whether the shell itself understands this word.
pub(super) fn is_shell_word(word: &str) -> bool {
    SHELL_WORDS.contains(&word)
}

/// Where the names of programs are in `command`, as ranges of bytes, if they are
/// written out. A name that the user may still be typing is left out, and so is
/// everything after something that is not understood here.
pub(super) fn program_names(command: &str) -> Vec<Range<usize>> {
    let mut names = Vec::new();
    let mut expects_program = true;
    let mut rest = Words { command, at: 0 };
    while let Some(token) = rest.next() {
        match token {
            Token::Separator => expects_program = true,
            Token::Unclear => break,
            Token::Word { range, .. } if !expects_program => {
                // Its value would look like a program after another separator.
                let _ = range;
            }
            Token::Word {
                range,
                is_plain,
                is_finished,
            } => {
                let word = &command[range.clone()];
                if is_assignment(word) {
                    continue;
                }
                if word.starts_with('-') {
                    // An option of `sudo` or the like, which may take a value.
                    break;
                }
                expects_program = BEFORE_A_PROGRAM.contains(&word);
                if is_finished && is_plain && !word.contains('/') {
                    names.push(range);
                }
            }
        }
    }
    names
}

/// The first program in `command`, also while it is being typed.
pub(super) fn first_program(command: &str) -> Option<&str> {
    let mut words = command.split_whitespace();
    words.find(|word| !BEFORE_A_PROGRAM.contains(word) && !is_assignment(word))
}

fn is_assignment(word: &str) -> bool {
    word.split_once('=').is_some_and(|(name, _)| {
        !name.is_empty()
            && !name.starts_with(|c: char| c.is_ascii_digit())
            && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
    })
}

enum Token {
    /// Another command follows.
    Separator,
    Word {
        range: Range<usize>,
        /// It means what it says: no quotes, variables, or patterns.
        is_plain: bool,
        /// There is something after it.
        is_finished: bool,
    },
    /// A part of the language that is not followed here.
    Unclear,
}

struct Words<'a> {
    command: &'a str,
    at: usize,
}

impl Words<'_> {
    fn next(&mut self) -> Option<Token> {
        let rest = &self.command[self.at..];
        let start = self.at + rest.find(|c: char| !c.is_whitespace())?;
        let rest = &self.command[start..];
        let first = rest.chars().next()?;
        match first {
            ';' | '|' | '&' => {
                let length = rest
                    .find(|c| !matches!(c, ';' | '|' | '&'))
                    .unwrap_or(rest.len());
                self.at = start + length;
                return Some(Token::Separator);
            }
            // A comment, a group, or where input and output go.
            '#' | '(' | ')' | '<' | '>' => return Some(Token::Unclear),
            _ => {}
        }

        let mut quote = None;
        let mut is_plain = true;
        let mut end = None;
        let mut characters = rest.char_indices();
        while let Some((index, character)) = characters.next() {
            match (quote, character) {
                (Some(open), _) if character == open => quote = None,
                (Some('"') | None, '\\') => {
                    is_plain = false;
                    characters.next();
                }
                (Some(_), _) => {}
                (None, '\'' | '"') => {
                    is_plain = false;
                    quote = Some(character);
                }
                (None, '$' | '`' | '*' | '?' | '~') => is_plain = false,
                (None, '(' | ')' | '<' | '>') => {
                    self.at = self.command.len();
                    return Some(Token::Unclear);
                }
                (None, _) if character.is_whitespace() || matches!(character, ';' | '|' | '&') => {
                    end = Some(index);
                    break;
                }
                (None, _) => {}
            }
        }
        if quote.is_some() {
            return Some(Token::Unclear);
        }
        let range = start..end.map_or(self.command.len(), |end| start + end);
        self.at = range.end;
        Some(Token::Word {
            range,
            is_plain,
            is_finished: end.is_some(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(command: &str) -> Vec<&str> {
        let ranges = program_names(command);
        ranges.into_iter().map(|range| &command[range]).collect()
    }

    #[test]
    fn finds_the_programs() {
        for (command, expected) in [
            ("", &[][..]),
            ("gti", &[]),
            ("gti ", &["gti"]),
            ("gti status", &["gti"]),
            ("  ls -l; pwd ", &["ls", "pwd"]),
            ("cat a | sort | uniq -c", &["cat", "sort", "uniq"]),
            ("make && ./run x || echo no", &["make", "echo"]),
            ("sudo systemctl status x", &["sudo", "systemctl"]),
            ("sudo -u bob ls x", &["sudo"]),
            ("A=1 B= make x", &["make"]),
            (
                "if true; then ls ; fi ",
                &["if", "true", "then", "ls", "fi"],
            ),
            ("echo 'a; b' \"c | d\" ; ls ", &["echo", "ls"]),
            ("echo a\\;b ; ls ", &["echo", "ls"]),
            ("~/bin/x a; $EDITOR b; l* c", &[]),
            ("/usr/bin/env x", &[]),
        ] {
            assert_eq!(names(command), expected, "{command:?}");
        }
    }

    #[test]
    fn stops_where_it_does_not_understand() {
        for command in [
            "ls > a; gti ",
            "(gti x)",
            "x=$(gti x) ",
            "f() { gti x; }",
            "# gti x",
            "echo 'open; gti x",
        ] {
            assert!(!names(command).contains(&"gti"), "{command:?}");
        }
    }

    #[test]
    fn survives_strange_text() {
        for command in ["\\", "é\\", "é ü; ñ ", "&&", ";;; |", "'", "a\\é b"] {
            names(command);
        }
    }

    #[test]
    fn finds_the_first_program() {
        for (command, expected) in [
            ("ls", Some("ls")),
            ("sudo apt update", Some("apt")),
            ("A=1 make", Some("make")),
            ("sudo", None),
            ("", None),
        ] {
            assert_eq!(first_program(command), expected);
        }
    }

    #[test]
    fn the_words_that_run_others_are_known() {
        for word in BEFORE_A_PROGRAM {
            let is_program = matches!(*word, "doas" | "nohup" | "sudo");
            assert!(is_program || is_shell_word(word), "{word}");
        }
    }
}
