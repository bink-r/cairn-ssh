//! Suggesting and remembering commands, against real shells. They need Docker and run
//! with `scripts/check.ps1 -Integration`.

// Helpers outside of `#[test]` functions may panic as well.
#![allow(clippy::expect_used, clippy::unwrap_used)]

mod support;

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use cairn_core::hosts::{HostDetails, HostLogin, HostProfile, HostStore};
use cairn_core::known_hosts::KnownHosts;
use cairn_core::secrets::{MemoryStore, SecretId, SecretStore};
use cairn_core::session::{Session, SessionId, SessionManager, SessionState, Trust};
use cairn_core::ssh::ConnectRequest;
use cairn_core::suggest::{CommandOptions, Take};
use support::session::*;
use support::{SshServer, SshServerOptions, TestResult, USER};
use tokio::time::{Instant, sleep};

/// A server with one shell, and a saved host for it.
struct Fixture {
    server: SshServer,
    dir: tempfile::TempDir,
    secrets: Arc<MemoryStore>,
    profile: HostProfile,
}

impl Fixture {
    async fn new(shell: &'static str, has_fish: bool) -> TestResult<Self> {
        let server = SshServer::start(SshServerOptions {
            shell,
            has_fish,
            ..SshServerOptions::default()
        })
        .await?;
        let dir = tempfile::tempdir()?;
        let store = HostStore::new(dir.path().join("hosts.toml"));
        let details = HostDetails::new("", &server.host, server.port, USER, HostLogin::Password)?;
        let profile = store.add(details)?;
        let secrets = Arc::new(MemoryStore::default());
        secrets.write(&SecretId::of(&profile), &server.password.as_str().into())?;
        Ok(Self {
            server,
            dir,
            secrets,
            profile,
        })
    }

    fn commands_dir(&self) -> std::path::PathBuf {
        self.dir.path().join("commands")
    }

    /// Opens a session. The first line that stands for a prompt is `prompt`.
    async fn open(&self, options: CommandOptions) -> TestResult<(SessionManager, SessionId)> {
        let known_hosts = KnownHosts::new(self.dir.path().join("known_hosts"), None);
        let secrets = Arc::clone(&self.secrets) as Arc<dyn SecretStore>;
        let mut manager =
            manager_with_secrets(known_hosts, secrets)?.remember_commands_in(self.commands_dir());
        manager.set_command_options(options);
        let id = open_request(&mut manager, ConnectRequest::to_host(&self.profile))?;
        let session = get(&manager, &id);
        wait_for(session, "shell", |session| match session.state() {
            SessionState::ConfirmHostKey(question) => {
                session.accept_host_key(&question, Trust::Save);
                false
            }
            SessionState::Connected => !screen(session).is_empty(),
            _ => false,
        })
        .await;
        settle(session).await;
        Ok((manager, id))
    }
}

/// Waits until the screen has not changed for a while.
async fn settle(session: &Session) {
    let mut before = screen(session);
    let mut quiet = 0;
    for _ in 0..200 {
        sleep(Duration::from_millis(25)).await;
        let now = screen(session);
        quiet = if now == before { quiet + 1 } else { 0 };
        before = now;
        if quiet == 8 {
            return;
        }
    }
    panic!("the screen never comes to rest:\n{before}");
}

/// Types one key after the other, as a person does.
async fn type_keys(session: &Session, text: &str) {
    for key in text.chars() {
        type_text(session, &key.to_string());
        sleep(Duration::from_millis(5)).await;
    }
    settle(session).await;
}

fn suggestion(session: &Session) -> Option<String> {
    session.line_hint().suggestion
}

async fn wait_suggestion(session: &Session, expected: Option<&str>) {
    wait_for(session, &format!("suggestion {expected:?}"), |session| {
        suggestion(session).as_deref() == expected
    })
    .await;
}

fn marked(session: &Session) -> usize {
    session.line_hint().unknown.len()
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs Docker"]
async fn suggests_what_was_run_before() -> TestResult {
    async fn in_shell(shell: &str, fixture: &Fixture) -> TestResult {
        let (manager, id) = fixture.open(CommandOptions::default()).await?;
        let session = get(&manager, &id);

        type_keys(session, "echo one two").await;
        assert_eq!(suggestion(session), None, "{shell}");
        type_keys(session, "\r").await;
        type_keys(session, "ec").await;
        wait_suggestion(session, Some("ho one two")).await;

        assert!(session.take_suggestion(Take::Word));
        settle(session).await;
        wait_suggestion(session, Some(" one two")).await;
        assert!(session.take_suggestion(Take::All));
        settle(session).await;
        assert_eq!(suggestion(session), None, "{shell}");
        // It is only typed. The user decides.
        assert_eq!(screen(session).matches("one two").count(), 3, "{shell}");
        type_keys(session, "\r").await;
        assert_eq!(screen(session).matches("one two").count(), 4, "{shell}");
        assert!(!session.take_suggestion(Take::All), "{shell}");
        Ok(())
    }
    // The servers stay until all are done: removing one holds up the others.
    let (bash, zsh, dash) = tokio::try_join!(
        Fixture::new("/bin/bash", false),
        Fixture::new("/bin/zsh", false),
        Fixture::new("/bin/dash", false)
    )?;
    tokio::try_join!(
        in_shell("/bin/bash", &bash),
        in_shell("/bin/zsh", &zsh),
        in_shell("/bin/dash", &dash)
    )?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs Docker"]
async fn reads_the_line_as_the_shell_has_it() -> TestResult {
    async fn in_shell(shell: &str, fixture: &Fixture) -> TestResult {
        let (manager, id) = fixture.open(CommandOptions::default()).await?;
        let session = get(&manager, &id);

        // Corrected in the middle.
        type_keys(session, "echo on\x1b[D\x1b[DXY\r").await;
        type_keys(session, "echo ").await;
        wait_suggestion(session, Some("XYon")).await;
        // Completed by the shell.
        type_keys(session, "\x15cat /etc/hostn\t").await;
        type_keys(session, "\r").await;
        type_keys(session, "cat").await;
        wait_suggestion(session, Some(" /etc/hostname")).await;
        // Taken from the history of the shell, and corrected with backspace.
        type_keys(session, "\x15\x1b[A\x1b[A").await;
        type_keys(session, "\x7f\x7fZ\r").await;
        type_keys(session, "echo X").await;
        wait_suggestion(session, Some("YZ")).await;
        // A search in the history is not a command, but what it finds is.
        type_keys(session, "\x15\x12hostname").await;
        assert_eq!(suggestion(session), None, "{shell}");
        type_keys(session, "\r").await;
        type_keys(session, "c").await;
        wait_suggestion(session, Some("at /etc/hostname")).await;

        // Longer than a line, at the bottom of the screen.
        let long = format!("echo {}", "abcdefghi ".repeat(12).trim_end());
        type_keys(session, "\x15").await;
        for _ in 0..12 {
            type_keys(session, "\r").await;
        }
        type_keys(session, &long).await;
        type_keys(session, "\r").await;
        type_keys(session, "echo a").await;
        wait_suggestion(session, long.strip_prefix("echo a")).await;
        assert!(session.take_suggestion(Take::All));
        settle(session).await;
        type_keys(session, "\r").await;
        // The command and its answer, twice. A word may go on in the next row.
        let shown = screen(session).replace('\n', "");
        assert_eq!(shown.matches("abcdefghi").count(), 48, "{shell}");
        Ok(())
    }
    // The servers stay until all are done: removing one holds up the others.
    let (bash, zsh) = tokio::try_join!(
        Fixture::new("/bin/bash", false),
        Fixture::new("/bin/zsh", false)
    )?;
    tokio::try_join!(in_shell("/bin/bash", &bash), in_shell("/bin/zsh", &zsh))?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs Docker"]
async fn a_password_and_other_answers_are_not_remembered() -> TestResult {
    async fn in_shell(shell: &str, fixture: &Fixture) -> TestResult {
        let (manager, id) = fixture.open(CommandOptions::default()).await?;
        let session = get(&manager, &id);

        type_keys(session, "sudo -k id -un\r").await;
        wait_screen(session, "password for cairn").await;
        type_keys(session, "hunter2-wrong").await;
        assert_eq!(session.line_hint().suggestion, None);
        assert!(!session.take_suggestion(Take::All));
        type_keys(session, "\r").await;
        wait_screen(session, "try again").await;
        type_keys(session, &format!("{}\r", fixture.server.password)).await;
        wait_screen(session, "root").await;

        // Asked by a program, once with and once without an echo.
        type_keys(
            session,
            "sh -c 'printf \"Name: \"; read a; printf \"x $ \"; stty -echo; read b; stty echo'\r",
        )
        .await;
        type_keys(session, "my-name\r").await;
        type_keys(session, "hunter2-hidden\r").await;
        for command in ["TOKEN=hunter2-token true\r", " echo hunter2-private\r"] {
            type_keys(session, command).await;
        }
        type_keys(session, "vi\r").await;
        type_keys(session, "ihunter2-file\r\x1b:q!\r").await;
        type_keys(session, "echo last\r").await;
        for start in ["my", "h", "T", fixture.server.password.get(..2).unwrap()] {
            type_keys(session, start).await;
            let found = suggestion(session).unwrap_or_default();
            assert!(
                !found.contains("name") && !found.contains("unter"),
                "{shell}: {found}"
            );
            type_keys(session, "\x15").await;
        }
        drop(manager);

        // Nothing is readable on disk, and nothing of this is in what is remembered.
        let everything = read_all(&fixture.commands_dir());
        for word in [
            "hunter2",
            "echo",
            "sudo",
            "cairn@",
            fixture.server.password.as_str(),
        ] {
            let is_there = everything
                .windows(word.len())
                .any(|part| part == word.as_bytes());
            assert!(!is_there, "{shell}");
        }
        let (manager, id) = fixture.open(CommandOptions::default()).await?;
        let session = get(&manager, &id);
        for (typed, rest) in [
            ("echo", Some(" last")),
            ("hunter", None),
            ("TOKEN", None),
            ("my-", None),
        ] {
            type_keys(session, typed).await;
            wait_suggestion(session, rest).await;
            type_keys(session, "\x15").await;
        }
        Ok(())
    }
    // The servers stay until all are done: removing one holds up the others.
    let (bash, zsh, dash) = tokio::try_join!(
        Fixture::new("/bin/bash", false),
        Fixture::new("/bin/zsh", false),
        Fixture::new("/bin/dash", false)
    )?;
    tokio::try_join!(
        in_shell("/bin/bash", &bash),
        in_shell("/bin/zsh", &zsh),
        in_shell("/bin/dash", &dash)
    )?;
    Ok(())
}

fn read_all(dir: &Path) -> Vec<u8> {
    let files = std::fs::read_dir(dir).unwrap().flatten();
    files
        .flat_map(|file| std::fs::read(file.path()).unwrap())
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs Docker"]
async fn marks_only_what_is_wrong() -> TestResult {
    async fn in_shell(shell: &str, fixture: &Fixture) -> TestResult {
        let (manager, id) = fixture.open(CommandOptions::default()).await?;
        let session = get(&manager, &id);

        type_keys(session, "gti").await;
        assert_eq!(marked(session), 0, "{shell}: still typing");
        type_keys(session, " status").await;
        assert_eq!(marked(session), 3, "{shell}");
        type_keys(session, "\r").await;
        wait_screen(session, "not found").await;
        // Not suggested, and still wrong.
        type_keys(session, "gt").await;
        assert_eq!(suggestion(session), None, "{shell}");
        type_keys(session, "i x").await;
        assert_eq!(marked(session), 3, "{shell}");
        type_keys(session, "\x15").await;
        for good in [
            "ls -l",
            "cd /",
            "sudo ls",
            "/bin/ls x",
            "A=1 env",
            "usermod x",
            "if true; then",
        ] {
            type_keys(session, good).await;
            assert_eq!(marked(session), 0, "{shell}: {good}");
            type_keys(session, "\x15").await;
        }

        type_keys(session, "alias hallo='echo hi'\r").await;
        type_keys(session, "hallo x").await;
        assert_eq!(marked(session), 5, "{shell}: nobody could know");
        type_keys(session, "\r").await;
        wait_screen(session, "hi x").await;
        type_keys(session, "hallo y").await;
        assert_eq!(marked(session), 0, "{shell}: learned");
        type_keys(session, "\x15").await;

        // From the list that comes with Cairn, and only if the program is there.
        type_keys(session, "df").await;
        wait_suggestion(session, Some(" -h")).await;
        type_keys(session, "\x15git").await;
        assert_eq!(suggestion(session), None, "{shell}");
        Ok(())
    }
    // The servers stay until all are done: removing one holds up the others.
    let (bash, zsh, dash) = tokio::try_join!(
        Fixture::new("/bin/bash", false),
        Fixture::new("/bin/zsh", false),
        Fixture::new("/bin/dash", false)
    )?;
    tokio::try_join!(
        in_shell("/bin/bash", &bash),
        in_shell("/bin/zsh", &zsh),
        in_shell("/bin/dash", &dash)
    )?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs Docker"]
async fn starts_fish_and_leaves_it_alone() -> TestResult {
    let fixture = Fixture::new("/bin/bash", true).await?;
    let options = CommandOptions {
        start_fish: true,
        ..CommandOptions::default()
    };
    let (manager, id) = fixture.open(options).await?;
    let session = get(&manager, &id);
    type_keys(session, "echo $FISH_VERSION-\r").await;
    let shown = screen(session);
    assert!(
        shown
            .lines()
            .any(|line| line.ends_with('-') && line.starts_with(|c: char| c.is_ascii_digit())),
        "{shown}"
    );
    type_keys(session, "echo special\r").await;
    type_keys(session, "echo s").await;
    assert_eq!(session.line_hint(), Default::default());
    assert!(!session.take_suggestion(Take::All));
    // fish suggests itself.
    assert!(
        screen(session).ends_with("echo special"),
        "{}",
        screen(session)
    );
    drop(manager);
    assert!(!fixture.commands_dir().exists());

    // Not if the user did not ask for it.
    let options = CommandOptions::default();
    let (manager, id) = fixture.open(options).await?;
    let session = get(&manager, &id);
    type_keys(session, "echo $BASH-\r").await;
    wait_screen(session, "/bin/bash-").await;
    drop(manager);

    // As the login shell it is started as always.
    let fixture = Fixture::new("/usr/libexec/fish", true).await?;
    let (manager, id) = fixture.open(options).await?;
    let session = get(&manager, &id);
    type_keys(session, "echo special\r").await;
    type_keys(session, "echo s").await;
    assert_eq!(session.line_hint(), Default::default());
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs Docker"]
async fn everything_can_be_turned_off() -> TestResult {
    let fixture = Fixture::new("/bin/bash", true).await?;
    let nothing = CommandOptions {
        suggest: false,
        mark_unknown: false,
        remember: false,
        start_fish: false,
    };
    let (manager, id) = fixture.open(nothing).await?;
    let session = get(&manager, &id);
    type_keys(session, "echo one\r").await;
    type_keys(session, "gti x; echo").await;
    assert_eq!(session.line_hint(), Default::default());
    type_keys(session, "\x15ec").await;
    manager.set_command_options(CommandOptions::default());
    assert_eq!(suggestion(session), None, "it was not remembered");
    // The server was not asked for anything but the shell.
    let log = fixture.server.log().await?;
    assert!(!log.contains("cairn-programs"), "{log}");
    drop(manager);
    assert!(!fixture.commands_dir().exists());
    Ok(())
}

/// A server that does not say in time which programs it has, and that allows only one
/// channel, still gives a shell. Without help, because nothing is known.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs Docker"]
async fn a_late_answer_does_not_cost_the_shell() -> TestResult {
    let server = SshServer::start(SshServerOptions {
        max_sessions: 1,
        ..SshServerOptions::default()
    })
    .await?;
    let (first, id) = shell(&server).await?;
    // It is read before every command that is not typed by somebody.
    let slow = "case $- in *i*) ;; *) sleep 60;; esac";
    type_text(
        get(&first, &id),
        &format!("sed -i '1i {slow}' .bashrc; echo go-$((1+1))\r"),
    );
    wait_screen(get(&first, &id), "go-2").await;
    drop(first);

    let started = Instant::now();
    let (manager, id) = shell(&server).await?;
    println!("the shell came after {:?}", started.elapsed());
    let session = get(&manager, &id);
    type_text(session, "echo here-$((1+1)); pgrep -c sleep\r");
    wait_screen(session, "here-2").await;
    // Nothing goes on in the background.
    wait_for(session, "no sleep", |session| {
        screen(session).lines().any(|line| line == "0")
    })
    .await;
    Ok(())
}
