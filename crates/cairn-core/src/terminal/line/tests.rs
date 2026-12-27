use crate::terminal::{Palette, Terminal, TerminalSize};
use crate::theme::Theme;

struct Shell(Terminal);

impl Shell {
    fn new(columns: u16, prompt: &str) -> Self {
        let palette = Palette::from(&Theme::dark().unwrap().color.terminal);
        let mut shell = Self(Terminal::new(TerminalSize::new(columns, 6), 100, palette));
        shell.prints(prompt);
        shell
    }

    fn prints(&mut self, text: &str) {
        self.0.advance(text.as_bytes());
    }

    fn gets(&mut self, input: &str) {
        self.0.before_input(input.as_bytes());
    }

    /// Types with an echo.
    fn types(&mut self, text: &str) {
        for character in text.chars() {
            let character = character.to_string();
            self.gets(&character);
            self.prints(&character);
        }
    }

    fn enters(&mut self, answer: &str) {
        self.gets("\r");
        self.prints("\r\n");
        self.prints(answer);
    }

    fn shown(&self) -> Option<String> {
        self.0.command_line().map(|line| line.text)
    }

    fn sent(&self) -> Option<String> {
        self.0.command_line().and_then(|line| line.sent)
    }

    fn entered(&mut self) -> Vec<String> {
        self.0.take_entered()
    }
}

const PROMPT: &str = "me@web:~$ ";

#[test]
fn reads_what_is_typed() {
    let mut shell = Shell::new(80, PROMPT);
    assert_eq!(shell.shown(), None);
    shell.types("ls -l ");
    let line = shell.0.command_line().unwrap();
    assert_eq!(line.text, "ls -l ");
    assert!(line.is_at_end);
    assert_eq!(line.sent.as_deref(), Some("ls -l "));
    assert_eq!(line.cells.len(), 6);
    let cell = line.cells[3].unwrap();
    assert_eq!((cell.column, cell.row), (13, 0));

    shell.enters("a\r\nb\r\n");
    assert_eq!(shell.entered(), ["ls -l"]);
    assert_eq!(shell.entered(), [""; 0]);
    shell.prints(PROMPT);
    shell.types("pwd");
    assert_eq!(shell.shown().as_deref(), Some("pwd"));
}

#[test]
fn waits_for_an_echo_that_is_on_its_way() {
    let mut shell = Shell::new(80, PROMPT);
    for key in ["s", "y", "s"] {
        shell.gets(key);
    }
    shell.prints("s");
    assert_eq!(shell.shown().as_deref(), Some("s"));
    assert_eq!(shell.sent().as_deref(), Some("sys"));
    // Enter comes before the echo of the last keys.
    shell.gets("\r");
    shell.prints("ys\r\n");
    assert_eq!(shell.entered(), ["sys"]);
}

#[test]
fn believes_the_screen_after_the_shell_changed_the_line() {
    let mut shell = Shell::new(80, PROMPT);
    shell.types("ls /et");
    shell.gets("\t");
    assert_eq!(shell.sent(), None, "the shell has not answered");
    shell.prints("c/");
    assert_eq!(shell.sent().as_deref(), Some("ls /etc/"));
    shell.types("ho");
    assert_eq!(shell.sent().as_deref(), Some("ls /etc/ho"));

    // The arrow goes back, and a letter goes in between.
    shell.gets("\x1b[D");
    shell.prints("\x08");
    let line = shell.0.command_line().unwrap();
    assert!(!line.is_at_end);
    assert_eq!(line.text, "ls /etc/ho");
    shell.gets("X");
    shell.prints("Xo\x08");
    shell.enters("");
    assert_eq!(shell.entered(), ["ls /etc/hXo"]);
}

#[test]
fn takes_a_command_from_the_history_of_the_shell() {
    let mut shell = Shell::new(80, PROMPT);
    shell.gets("\x1b[A");
    shell.prints("make all");
    shell.enters("");
    assert_eq!(shell.entered(), ["make all"]);
}

#[test]
fn a_password_is_never_seen() {
    let mut shell = Shell::new(80, PROMPT);
    shell.types("sudo true");
    shell.enters("[sudo] password for me: ");
    assert_eq!(shell.entered(), ["sudo true"]);
    for key in "hunter2".split_inclusive(|_: char| true) {
        shell.gets(key);
        assert_eq!(shell.0.command_line(), None);
    }
    shell.gets("\r");
    shell.prints("\r\n");
    assert_eq!(shell.entered(), [""; 0]);
    let everything = format!("{:?}", shell.0.take_answered());
    assert!(!everything.contains("hunter2"), "{everything}");

    // A program that asks with something like a prompt, and shows nothing.
    shell.prints("secret $ ");
    shell.gets("hunter2");
    let line = shell.0.command_line().unwrap();
    assert_eq!((line.text.as_str(), line.sent), ("", None));
    shell.gets("\r");
    shell.prints("\r\n");
    assert_eq!(shell.entered(), [""; 0]);
}

#[test]
fn hidden_text_is_not_read() {
    let mut shell = Shell::new(80, PROMPT);
    shell.gets("x");
    shell.prints("\x1b[8mx");
    assert_eq!(shell.shown(), None);
}

#[test]
fn questions_and_other_programs_are_left_alone() {
    for prompt in [
        "Name: ",
        "Continue? ",
        ">>> ",
        "mysql> ",
        "... ",
        "> ",
        "",
        "42",
    ] {
        let mut shell = Shell::new(80, PROMPT);
        shell.types("x");
        shell.enters(prompt);
        shell.entered();
        shell.types("bob");
        assert_eq!(shell.shown(), None, "{prompt:?}");
        shell.enters("");
        assert_eq!(shell.entered(), [""; 0], "{prompt:?}");
    }
}

#[test]
fn a_database_is_not_a_shell() {
    let prompts = [
        "postgres=# ",
        "my_shop=# ",
        "shop-2=# ",
        "shop-# ",
        "shop(# ",
        "shop'# ",
        "shop\"# ",
        "shop=*# ",
        "shop=!# ",
        "shop*# ",
        "shop=> ",
        "shop=*> ",
        "MariaDB [(none)]> ",
        "127.0.0.1:6379> ",
    ];
    // Also after a shell whose own prompt ends with ">".
    for own in [PROMPT, "root@web:~# ", "me@web ~> "] {
        for prompt in prompts {
            let mut shell = Shell::new(80, own);
            shell.types("psql");
            assert_eq!(shell.shown().as_deref(), Some("psql"), "{own:?}");
            shell.enters(prompt);
            shell.entered();
            shell.types("ALTER USER bob");
            assert_eq!(shell.shown(), None, "{prompt:?} after {own:?}");
            shell.enters("");
            assert_eq!(shell.entered(), [""; 0], "{prompt:?} after {own:?}");
        }
    }
}

#[test]
fn a_shell_of_root_is_still_a_shell() {
    for prompt in [
        "root@web:~# ",
        "# ",
        "web# ",
        "[root@web etc]# ",
        "root@web:/srv/a-b# ",
    ] {
        let mut shell = Shell::new(80, PROMPT);
        shell.types("sudo -i");
        shell.enters(prompt);
        shell.types("ls");
        assert_eq!(shell.shown().as_deref(), Some("ls"), "{prompt:?}");
    }
    let mut shell = Shell::new(80, "me@web ~> ");
    shell.types("cd /etc");
    shell.enters("me@web /etc> ");
    shell.types("ls");
    assert_eq!(shell.shown().as_deref(), Some("ls"));
}

#[test]
fn learns_an_unusual_prompt_once() {
    for (prompt, is_learned) in [
        ("\u{276f} ", true),
        ("me@web ~> ", true),
        ("\u{279c}  site ", false),
        ("login: ", false),
    ] {
        let mut shell = Shell::new(80, prompt);
        shell.types("ls");
        assert_eq!(shell.shown().is_some(), is_learned, "{prompt:?}");
    }
    let mut shell = Shell::new(80, "me@web ~> ");
    shell.types("mysql");
    shell.enters("mysql> ");
    shell.types("select 1");
    assert_eq!(shell.shown(), None);
}

#[test]
fn a_search_in_the_history_is_left_alone() {
    let mut shell = Shell::new(80, PROMPT);
    shell.gets("\x12");
    shell.prints("\r(reverse-i-search)`': ");
    shell.types("one");
    assert_eq!(shell.shown(), None);
    // The shell writes the prompt again before it runs the command.
    shell.gets("\r");
    shell.prints("\r\x1b[K");
    shell.prints(PROMPT);
    shell.prints("echo one\r\n");
    assert_eq!(shell.entered(), ["echo one"]);
}

#[test]
fn reads_a_line_that_wraps_and_scrolls() {
    let mut shell = Shell::new(20, "1\r\n2\r\n3\r\n4\r\n5\r\n");
    shell.prints(PROMPT);
    let long = "echo aaaaaaaaaa bbbbbbbbbb cccccccccc";
    shell.types(long);
    let line = shell.0.command_line().unwrap();
    assert_eq!(line.text, long);
    let last = line.cells.last().unwrap().unwrap();
    assert_eq!((last.column, last.row), (6, 5));
    shell.0.resize(TerminalSize::new(30, 6));
    assert_eq!(shell.shown().as_deref(), Some(long));
    shell.enters("");
    assert_eq!(shell.entered(), [long]);
}

#[test]
fn reads_a_line_that_ends_at_the_edge() {
    let mut shell = Shell::new(20, PROMPT);
    shell.types("0123456789");
    assert_eq!(shell.shown().as_deref(), Some("0123456789"));
    shell.types("a");
    assert_eq!(shell.shown().as_deref(), Some("0123456789a"));
}

#[test]
fn what_is_at_the_right_edge_is_not_part_of_the_command() {
    let mut shell = Shell::new(40, "web% \x1b[30C12:00\x1b[35D");
    shell.types("ls");
    let line = shell.0.command_line().unwrap();
    assert_eq!((line.text.as_str(), line.is_at_end), ("ls", true));
    shell.enters("");
    assert_eq!(shell.entered(), ["ls"]);
}

#[test]
fn text_after_the_cursor_is_not_the_end() {
    // Such as the suggestion of the shell itself.
    let mut shell = Shell::new(80, PROMPT);
    shell.gets("l");
    shell.prints("ls -l\x1b[4D");
    assert!(!shell.0.command_line().unwrap().is_at_end);
}

#[test]
fn several_lines_and_typing_ahead_are_left_alone() {
    let mut shell = Shell::new(80, PROMPT);
    shell.gets("\x1b[200~one\ntwo\x1b[201~");
    shell.prints("one\r\n> two");
    assert_eq!(shell.shown(), None);
    shell.enters("");
    assert_eq!(shell.entered(), [""; 0]);

    // Typed before the prompt was there.
    let mut shell = Shell::new(80, PROMPT);
    shell.types("sleep 1");
    shell.gets("\r");
    shell.gets("l");
    shell.prints("\r\nl");
    assert_eq!(shell.entered(), ["sleep 1"]);
    shell.prints("\r\x1b[K");
    shell.prints(PROMPT);
    shell.prints("l");
    shell.types("s");
    assert_eq!(shell.shown(), None);
    shell.enters("");
    shell.prints(PROMPT);
    shell.types("pwd");
    assert_eq!(shell.shown().as_deref(), Some("pwd"));
}

#[test]
fn a_pasted_line_is_like_typing() {
    let mut shell = Shell::new(80, PROMPT);
    shell.gets("\x1b[200~git status\x1b[201~");
    shell.prints("git status");
    assert_eq!(shell.sent().as_deref(), Some("git status"));
}

#[test]
fn full_screen_programs_are_left_alone() {
    let mut shell = Shell::new(80, PROMPT);
    shell.types("vim");
    shell.enters("\x1b[?1049h$ ");
    shell.types("ls");
    assert_eq!(shell.shown(), None);
    shell.enters("");
    assert_eq!(shell.entered(), ["vim"]);
}

#[test]
fn an_aborted_line_is_not_a_command() {
    let mut shell = Shell::new(80, PROMPT);
    shell.types("rm x");
    shell.gets("\x03");
    shell.prints("^C\r\n");
    shell.prints(PROMPT);
    assert_eq!(shell.entered(), [""; 0]);
    shell.types("ls");
    assert_eq!(shell.shown().as_deref(), Some("ls"));
}

#[test]
fn tells_what_came_back() {
    let mut shell = Shell::new(80, PROMPT);
    shell.types("gti");
    shell.enters("bash: gti: command not found\r\n");
    shell.prints(PROMPT);
    assert!(shell.0.take_answered().is_empty(), "it may not be complete");
    shell.gets("l");
    let answered = shell.0.take_answered();
    assert_eq!(answered.len(), 1);
    assert_eq!(answered[0].command, "gti");
    assert!(
        answered[0]
            .answer
            .starts_with("bash: gti: command not found")
    );

    let mut shell = Shell::new(80, PROMPT);
    shell.types("cat big");
    shell.enters(&"x".repeat(5000));
    shell.prints("\r\n");
    shell.prints(PROMPT);
    shell.gets("l");
    assert!(shell.0.take_answered()[0].answer.len() <= super::MAX_ANSWER);
}

#[test]
fn can_be_turned_off_for_one_shell() {
    let mut shell = Shell::new(80, PROMPT);
    shell.0.ignore_commands();
    shell.types("ls");
    assert_eq!(shell.shown(), None);
    shell.enters("");
    assert_eq!(shell.entered(), [""; 0]);
    shell.0.start_over("again");
    shell.prints(PROMPT);
    shell.types("ls");
    assert_eq!(shell.shown().as_deref(), Some("ls"));
}
