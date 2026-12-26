use std::time::Duration;

use tokio::time::timeout;

use super::*;
use crate::ssh::ShellOutput;
use crate::terminal::TerminalSize;

const LIMIT: Duration = Duration::from_secs(20);

fn size() -> TerminalSize {
    TerminalSize::new(80, 24)
}

/// A shell that every computer of this kind has, without the files of the user.
fn plain() -> LocalShell {
    if cfg!(windows) {
        let system = std::env::var("SystemRoot").unwrap();
        LocalShell::running(&format!(r"{system}\System32\cmd.exe"), &["/d"])
    } else {
        LocalShell::running("/bin/sh", &[])
    }
}

/// Reads until `done` is satisfied with all output so far.
async fn read_until(output: &mut Output, done: impl Fn(&str) -> bool) -> String {
    let mut all = Vec::new();
    let reading = async {
        loop {
            match output.read().await {
                ShellOutput::Data(data) => all.extend_from_slice(&data),
                _ => panic!("the shell ended"),
            }
            let text = String::from_utf8_lossy(&all).into_owned();
            if done(&text) {
                return text;
            }
        }
    };
    let result = timeout(LIMIT, reading).await;
    result.unwrap_or_else(|_| panic!("not seen in: {}", String::from_utf8_lossy(&all)))
}

/// The rest of the output, and how the shell ended.
async fn read_to_end(output: &mut Output) -> (String, ShellOutput) {
    let mut all = Vec::new();
    let reading = async {
        loop {
            match output.read().await {
                ShellOutput::Data(data) => all.extend_from_slice(&data),
                end => return end,
            }
        }
    };
    let end = timeout(LIMIT, reading).await.expect("the shell never ends");
    (String::from_utf8_lossy(&all).into_owned(), end)
}

#[tokio::test]
async fn runs_a_shell() {
    let (control, mut output) = start(plain(), size()).await.unwrap();
    control.write("echo caf\u{e9}-one\r".as_bytes().to_vec());
    read_until(&mut output, |text| {
        text.matches("caf\u{e9}-one").count() >= 2
    })
    .await;
    control.write(b"exit 3\r".to_vec());
    let (_, end) = read_to_end(&mut output).await;
    assert!(matches!(end, ShellOutput::Exited(Some(3))));
    assert!(matches!(output.read().await, ShellOutput::Lost));
}

#[tokio::test]
async fn knows_the_size() {
    let command: &[u8] = if cfg!(windows) {
        b"mode con\r"
    } else {
        b"stty size\r"
    };
    let (control, mut output) = start(plain(), TerminalSize::new(91, 24)).await.unwrap();
    control.write(command.to_vec());
    read_until(&mut output, |text| text.contains("91")).await;
    control.resize(TerminalSize::new(73, 17));
    control.write(command.to_vec());
    read_until(&mut output, |text| text.contains("73")).await;
}

#[tokio::test]
async fn shows_the_last_output_before_the_end() {
    let command: &[u8] = if cfg!(windows) {
        b"(for /l %i in (1,1,3000) do @echo line-%i) & exit 0\r"
    } else {
        b"i=0; while [ $i -lt 3000 ]; do i=$((i+1)); echo line-$i; done; exit 0\r"
    };
    let (control, mut output) = start(plain(), size()).await.unwrap();
    control.write(command.to_vec());
    // Whoever reads slowly still gets everything, although the shell has ended by then.
    tokio::time::sleep(Duration::from_millis(1500)).await;
    let (text, end) = read_to_end(&mut output).await;
    assert!(text.contains("line-3000"), "the end is missing");
    assert!(matches!(end, ShellOutput::Exited(Some(0))));
}

#[tokio::test]
async fn a_program_that_ends_at_once_still_shows_its_output() {
    let shell = if cfg!(windows) {
        let system = std::env::var("SystemRoot").unwrap();
        let program = format!(r"{system}\System32\cmd.exe");
        LocalShell::running(&program, &["/d", "/c", "echo", "end-word"])
    } else {
        LocalShell::running("/bin/sh", &["-c", "echo end-word"])
    };
    // The end and the output race each other, so once says little.
    for _ in 0..12 {
        let (_control, mut output) = start(shell.clone(), size()).await.unwrap();
        let (text, _) = read_to_end(&mut output).await;
        assert!(text.contains("end-word"), "{text:?}");
    }
}

#[tokio::test]
async fn a_long_input_arrives_complete_and_in_order() {
    // Not an interactive shell: it changes the mode of the terminal for every command, and
    // macOS then drops what does not fit.
    let shell = if cfg!(windows) {
        plain()
    } else {
        let script =
            "while read -r line; do case $line in exit*) exit 7;; esac; echo \"$line\"; done";
        LocalShell::running("/bin/sh", &["-c", script])
    };
    let (control, mut output) = start(shell, size()).await.unwrap();
    // Many short lines, because a terminal limits the length of one.
    let count = 400;
    let input: String = (0..count)
        .map(|n| format!("echo {}{n}-end\r", "x".repeat(40)))
        .collect();
    // In small parts with a pause, because the shell sometimes refuses one for a moment.
    for part in input.as_bytes().chunks(16) {
        control.write(part.to_vec());
        std::thread::sleep(Duration::from_micros(100));
    }
    control.write(b"exit 7\r".to_vec());
    let (text, end) = read_to_end(&mut output).await;
    assert!(matches!(end, ShellOutput::Exited(Some(7))));
    let mut from = 0;
    for n in 0..count {
        let word = format!("x{n}-end");
        let at = text[from..].find(&word);
        from += at.unwrap_or_else(|| panic!("{word} is missing"));
    }
}

#[tokio::test]
async fn dropping_it_ends_the_shell_also_during_a_flood() {
    let flood: &[u8] = if cfg!(windows) {
        b"for /l %i in (0,0,1) do @echo flood\r"
    } else {
        b"while :; do echo flood; done\r"
    };
    for input in [&b""[..], flood] {
        let (control, mut output) = start(plain(), size()).await.unwrap();
        control.write(input.to_vec());
        read_until(&mut output, |text| {
            input.is_empty() || text.matches("flood").count() > 50
        })
        .await;
        drop(control);
        // The thread lets go of its end when it is done with the shell.
        let is_over = async { while !matches!(output.read().await, ShellOutput::Lost) {} };
        timeout(LIMIT, is_over).await.expect("it goes on");
    }
}

/// On macOS every program waits at its end until its output is read. Here one that
/// has much to say when the terminal closes does the same.
#[cfg(unix)]
#[tokio::test]
async fn dropping_it_does_not_wait_for_a_shell_that_waits_for_it() {
    let script = "trap 'i=0; while [ $i -lt 20000 ]; do echo last-words; i=$((i+1)); done; exit' HUP; \
                  echo ready; while :; do sleep 0.05; done";
    let shell = LocalShell::running("/bin/sh", &["-c", script]);
    let (control, mut output) = start(shell, size()).await.unwrap();
    read_until(&mut output, |text| text.contains("ready")).await;
    drop(control);
    let is_over = async { while !matches!(output.read().await, ShellOutput::Lost) {} };
    timeout(LIMIT, is_over).await.expect("it goes on");
}

#[tokio::test]
async fn a_shell_that_nobody_listens_to_ends() {
    let (control, output) = start(plain(), size()).await.unwrap();
    drop(output);
    control.write(b"echo x\r".to_vec());
    let is_gone = async {
        while control
            .commands
            .as_ref()
            .is_some_and(|commands| commands.send(process::Command::Write(Vec::new())).is_ok())
        {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    };
    timeout(LIMIT, is_gone).await.expect("it goes on");
}

#[tokio::test]
async fn a_missing_program_is_an_error() {
    let nowhere = if cfg!(windows) {
        r"C:\no such folder\shell.exe"
    } else {
        "/no such folder/shell"
    };
    let result = start(LocalShell::running(nowhere, &[]), size()).await;
    assert!(matches!(result, Err(LocalError::Start(_))));
}

#[tokio::test]
async fn starts_in_the_folder_of_the_user() {
    let folder = tempfile::tempdir().unwrap();
    let shell = LocalShell {
        folder: Some(folder.path().to_owned()),
        ..plain()
    };
    let (control, mut output) = start(shell, size()).await.unwrap();
    let name = folder.path().file_name().unwrap().to_str().unwrap();
    let ask: &[u8] = if cfg!(windows) { b"cd\r" } else { b"pwd\r" };
    control.write(ask.to_vec());
    read_until(&mut output, |text| text.contains(name)).await;

    // A folder that is gone is no reason to have no shell.
    let shell = LocalShell {
        folder: Some(folder.path().join("gone")),
        ..plain()
    };
    assert!(start(shell, size()).await.is_ok());
}

#[tokio::test]
async fn starts_the_usual_shell() {
    let shell = LocalShell::usual(None);
    assert_eq!(shell.program.is_some(), cfg!(windows));
    let (control, mut output) = start(shell, size()).await.unwrap();
    // Nothing is typed, because it would end up in the history of the developer.
    read_until(&mut output, |text| {
        !text.trim().is_empty() && (cfg!(not(windows)) || text.contains("PS "))
    })
    .await;
    drop(control);
}

/// Nothing can be read from it any more then, but it still ends as usual.
#[cfg(unix)]
#[tokio::test]
async fn a_shell_that_lets_go_of_the_terminal_still_ends() {
    let script = "exec </dev/null >/dev/null 2>&1; sleep 0.5; exit 4";
    let shell = LocalShell::running("/bin/sh", &["-c", script]);
    let (_control, mut output) = start(shell, size()).await.unwrap();
    let (_, end) = read_to_end(&mut output).await;
    assert!(matches!(end, ShellOutput::Exited(Some(4))));
}

#[cfg(windows)]
#[test]
fn finds_powershell_where_it_is_installed() {
    let folder = |name: &str| match name {
        "ProgramFiles" => Some(PathBuf::from(r"C:\Program Files")),
        "LOCALAPPDATA" => Some(PathBuf::from(r"relative")),
        "SystemRoot" => Some(PathBuf::from(r"C:\Windows")),
        _ => None,
    };
    let new = r"C:\Program Files\PowerShell\7\pwsh.exe";
    let old = r"C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe";
    let find = |there: &[&str]| {
        let found = powershell(folder, |path| {
            there.iter().any(|t| *path == *PathBuf::from(t))
        });
        found.map(|(path, _)| path.to_str().unwrap().to_owned())
    };
    assert_eq!(find(&[new, old]).as_deref(), Some(new));
    assert_eq!(find(&[old]).as_deref(), Some(old));
    assert_eq!(find(&[r"relative\Microsoft\WindowsApps\pwsh.exe"]), None);
    assert_eq!(find(&[]), None);
}

#[test]
fn a_folder_with_a_space_cannot_start_another_program() {
    let path = std::path::Path::new(r"C:\Program Files\PowerShell\7\pwsh.exe");
    let name = process::command_name(path);
    assert_eq!(name.starts_with('"') && name.ends_with('"'), cfg!(windows));
}
