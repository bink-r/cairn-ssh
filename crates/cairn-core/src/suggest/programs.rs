//! Asks a server which programs it has.

use std::collections::HashSet;

/// Lists the programs, without going through the shell of the user: it is not on the
/// screen or in the history there. The folders after `PATH` are where a login shell
/// often looks as well. There may be no single quote in the script.
///
/// `exec` and the quotes mean the same in every shell that is common as a login
/// shell, fish and csh included.
pub(crate) const PROBE: &str = concat!(
    "exec sh -c '",
    r#"printf "%s\n" cairn-programs "$SHELL"; "#,
    r#"command -v fish >/dev/null 2>&1 && printf "%s\n" cairn-fish; "#,
    r#"all="$PATH:/usr/local/sbin:/usr/sbin:/sbin:$HOME/.local/bin:$HOME/bin"; "#,
    r#"all="$all:$HOME/.cargo/bin:$HOME/go/bin:/snap/bin:/opt/homebrew/bin"; "#,
    r#"IFS=:; for d in $all; do for f in "$d"/*; do "#,
    r#"[ -f "$f" ] && [ -x "$f" ] && printf "%s\n" "${f##*/}"; "#,
    r#"done; done; printf "%s\n" cairn-end"#,
    "'"
);

/// The most names that are taken over. Large systems have a few thousand.
const MAX_NAMES: usize = 20_000;

/// The longest name that is taken over, in bytes.
const MAX_NAME: usize = 64;

/// What a server has.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Programs {
    pub(crate) names: HashSet<String>,
    /// The shell fish is there.
    pub(crate) has_fish: bool,
    /// It is the shell that starts after the login.
    pub(crate) is_fish: bool,
}

impl Programs {
    /// Reads the answer to [`PROBE`]. It comes from the server, so it can be
    /// anything. `None` if it is not complete.
    pub(crate) fn parse(answer: &[u8]) -> Option<Self> {
        let answer = String::from_utf8_lossy(answer);
        let mut lines = answer
            .lines()
            .skip_while(|line| *line != "cairn-programs")
            .skip(1);
        let shell = lines.next()?;
        let mut programs = Self {
            is_fish: shell.rsplit('/').next() == Some("fish"),
            ..Self::default()
        };
        for line in lines {
            match line {
                "cairn-end" => return Some(programs),
                "cairn-fish" => programs.has_fish = true,
                name if is_plain(name) && programs.names.len() < MAX_NAMES => {
                    programs.names.insert(name.to_owned());
                }
                _ => {}
            }
        }
        None
    }
}

fn is_plain(name: &str) -> bool {
    let is_usual = |c: char| c.is_ascii_alphanumeric() || "._+-[@:%,".contains(c);
    !name.is_empty() && name.len() <= MAX_NAME && name.chars().all(is_usual)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_an_answer() {
        let answer =
            b"Welcome!\ncairn-programs\n/bin/bash\ncairn-fish\nls\ng++\n[\nls\ncairn-end\nx";
        let programs = Programs::parse(answer).unwrap();
        assert_eq!(programs.names.len(), 3);
        assert!(programs.names.contains("g++"));
        assert!(programs.has_fish && !programs.is_fish);

        let programs = Programs::parse(b"cairn-programs\n/usr/bin/fish\ncairn-end\n").unwrap();
        assert!(programs.is_fish);
    }

    #[test]
    fn refuses_other_answers() {
        for answer in [
            &b""[..],
            b"This account is not available.\n",
            b"cairn-programs\n",
            b"cairn-programs\n/bin/sh\nls\n",
            b"'exec' is not recognized as an internal or external command\r\n",
        ] {
            assert_eq!(Programs::parse(answer), None);
        }
    }

    #[test]
    fn a_server_cannot_send_just_anything() {
        let mut answer = b"cairn-programs\n/bin/sh\n\x1b[31mred\na b\n\xff\xfe\n\n".to_vec();
        answer.extend_from_slice("x".repeat(MAX_NAME + 1).as_bytes());
        for number in 0..MAX_NAMES + 5 {
            answer.extend_from_slice(format!("\np{number}").as_bytes());
        }
        answer.extend_from_slice(b"\ncairn-end\n");
        let programs = Programs::parse(&answer).unwrap();
        assert_eq!(programs.names.len(), MAX_NAMES);
        assert!(programs.names.iter().all(|name| is_plain(name)));
    }

    #[test]
    fn the_script_keeps_its_quotes() {
        assert_eq!(PROBE.matches('\'').count(), 2);
        assert!(!PROBE.contains('\n') && !PROBE.contains('!'));
    }
}
