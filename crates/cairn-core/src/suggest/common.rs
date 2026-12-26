//! Commands that are suggested before the user has typed any.

use std::collections::HashSet;

use super::words::{first_program, is_shell_word};

const LIST: &str = include_str!("../../../../assets/commands/common.txt");

/// A single letter could be the beginning of anything.
const MIN_TYPED: usize = 2;

fn all() -> impl Iterator<Item = &'static str> {
    LIST.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
}

/// The first command that begins with `typed`, is longer, and can be run with
/// `programs`.
pub(super) fn find(typed: &str, programs: &HashSet<String>) -> Option<&'static str> {
    if typed.len() < MIN_TYPED {
        return None;
    }
    let has = |word: &str| programs.contains(word) || is_shell_word(word);
    all().find(|command| {
        command.len() > typed.len()
            && command.starts_with(typed)
            && first_program(command).is_none_or(has)
            && (!command.starts_with("sudo ") || has("sudo"))
    })
}

#[cfg(test)]
mod tests {
    use super::super::history::may_remember;
    use super::*;

    fn programs(names: &[&str]) -> HashSet<String> {
        names.iter().map(|name| (*name).to_owned()).collect()
    }

    #[test]
    fn only_suggests_what_the_server_has() {
        let some = programs(&["ls", "git", "systemctl"]);
        assert_eq!(find("gi", &some), Some("git status"));
        assert_eq!(find("git l", &some), Some("git log"));
        assert_eq!(
            find("git log --oneline", &some),
            Some("git log --oneline --graph --all")
        );
        assert_eq!(find("docker", &some), None);
        assert_eq!(find("sudo sys", &some), None, "there is no sudo");
        assert_eq!(find("sudo sys", &programs(&["sudo"])), None);
        let sudo = programs(&["sudo", "systemctl"]);
        assert_eq!(find("sudo sys", &sudo), Some("sudo systemctl status"));
        assert_eq!(find("histo", &programs(&[])), Some("history"));
        assert_eq!(find("g", &some), None);
        assert_eq!(find("", &some), None);
    }

    #[test]
    fn has_many_good_commands() {
        let commands: Vec<_> = all().collect();
        assert!(commands.len() >= 300, "{}", commands.len());
        let distinct: HashSet<_> = commands.iter().collect();
        assert_eq!(distinct.len(), commands.len(), "there are doubles");
        for command in commands {
            assert!(may_remember(command), "{command}");
            assert_eq!(command.trim_end(), command);
        }
    }

    #[test]
    fn nothing_in_it_destroys_anything() {
        const FORBIDDEN: &[&str] = &[
            "rm",
            "rmdir",
            "unlink",
            "shred",
            "dd",
            "mkfs",
            "wipefs",
            "fdformat",
            "parted",
            "sgdisk",
            "truncate",
            "mv",
            "kill",
            "pkill",
            "killall",
            "reboot",
            "shutdown",
            "poweroff",
            "halt",
            "init",
            "userdel",
            "groupdel",
            "deluser",
            "passwd",
            "stop",
            "restart",
            "reload",
            "disable",
            "mask",
            "down",
            "rmi",
            "prune",
            "remove",
            "purge",
            "autoremove",
            "delete",
            "destroy",
            "drop",
            "drain",
            "reset",
            "clean",
            "revert",
            "rebase",
            "umount",
            "swapoff",
            "flush",
            "--force",
            "-f=",
            "--hard",
            "--delete",
            "--remove-source-files",
            "-delete",
            "apply",
            "uninstall",
            "erase",
            "clear",
            "vacuum",
            "off",
            "eject",
            "crontab -r",
        ];
        for command in all() {
            for word in command.split_whitespace() {
                // `git fetch --prune` only forgets names of branches that are gone.
                assert!(!FORBIDDEN.contains(&word), "{command}");
            }
            assert!(!command.contains('>'), "{command}");
            assert!(!command.contains("| sh"), "{command}");
            assert!(!command.starts_with("fdisk /"), "{command}");
        }
    }
}
