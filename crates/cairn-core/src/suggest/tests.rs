use std::fs;
use std::path::Path;
use std::sync::Arc;

use super::*;
use crate::secrets::{MemoryStore, NoStore, SecretError, SecretId, SecretStore, Vault};

fn line(text: &str) -> CommandLine {
    CommandLine {
        text: text.to_owned(),
        is_at_end: true,
        sent: Some(text.to_owned()),
        cells: (0..text.chars().count())
            .map(|column| {
                Some(CellPosition {
                    column: column as u16,
                    row: 0,
                })
            })
            .collect(),
    }
}

fn guide(programs: &[&str]) -> Guide {
    let mut guide = Guide::new(Arc::new(HostCommands::new(None)));
    guide.set_programs(Some(programs.iter().map(|n| (*n).to_owned()).collect()));
    guide
}

fn suggested(guide: &Guide, text: &str) -> Option<String> {
    guide
        .hint(&line(text), CommandOptions::default())
        .suggestion
}

/// The columns that are marked as unknown.
fn unknown(guide: &Guide, text: &str) -> Vec<u16> {
    let hint = guide.hint(&line(text), CommandOptions::default());
    hint.unknown.iter().map(|cell| cell.column).collect()
}

fn answered(command: &str, answer: &str) -> Answered {
    Answered {
        command: command.to_owned(),
        answer: answer.to_owned(),
    }
}

#[test]
fn own_commands_come_before_common_ones() {
    let guide = guide(&["git"]);
    assert_eq!(suggested(&guide, "git s").as_deref(), Some("tatus"));
    assert!(guide.ran("git stash show"));
    assert_eq!(suggested(&guide, "git s").as_deref(), Some("tash show"));
    assert_eq!(suggested(&guide, "git stash show"), None);
    assert_eq!(suggested(&guide, ""), None);
    assert_eq!(suggested(&guide, " git s"), None, "a private command");
}

#[test]
fn takes_all_or_one_word() {
    let guide = guide(&[]);
    guide.ran("systemctl restart  nginx");
    let options = CommandOptions::default();
    let take = |text: &str, take| guide.take(&line(text), options, take);
    assert_eq!(
        take("sys", Take::All).as_deref(),
        Some("temctl restart  nginx")
    );
    assert_eq!(take("sys", Take::Word).as_deref(), Some("temctl"));
    assert_eq!(take("systemctl", Take::Word).as_deref(), Some(" restart"));
    assert_eq!(
        take("systemctl restart", Take::Word).as_deref(),
        Some("  nginx")
    );
    assert_eq!(take("x", Take::All), None);
}

#[test]
fn takes_only_what_the_shell_does_not_have_yet() {
    let guide = guide(&[]);
    guide.ran("systemctl status");
    let line = CommandLine {
        sent: Some("syste".to_owned()),
        ..line("sys")
    };
    let options = CommandOptions::default();
    // On the screen it goes on after what is there.
    assert_eq!(
        guide.hint(&line, options).suggestion.as_deref(),
        Some("temctl status")
    );
    assert_eq!(
        guide.take(&line, options, Take::All).as_deref(),
        Some("mctl status")
    );
}

#[test]
fn is_quiet_when_it_is_not_certain() {
    let guide = guide(&[]);
    guide.ran("ls -l");
    let options = CommandOptions::default();
    for line in [
        CommandLine {
            sent: None,
            ..line("ls")
        },
        CommandLine {
            is_at_end: false,
            ..line("ls")
        },
    ] {
        assert_eq!(guide.hint(&line, options).suggestion, None);
        assert_eq!(guide.take(&line, options, Take::All), None);
    }
    let off = CommandOptions {
        suggest: false,
        ..options
    };
    assert_eq!(guide.hint(&line("ls"), off).suggestion, None);
    assert_eq!(guide.take(&line("ls"), off, Take::All), None);
}

#[test]
fn a_suggestion_never_ends_a_line() {
    let guide = guide(&[]);
    for command in ["l\rs", "ls\nrm x", "ls\x03", "ls \u{202e}x", "ls\u{200b}"] {
        assert!(!guide.ran(command), "{command:?}");
    }
    assert_eq!(suggested(&guide, "l"), None);
}

#[test]
fn marks_what_the_server_does_not_know() {
    let guide = guide(&["ls", "sudo"]);
    assert_eq!(unknown(&guide, "ls -l"), [0; 0]);
    assert_eq!(unknown(&guide, "gti"), [0; 0], "it is still being typed");
    assert_eq!(unknown(&guide, "gti status"), [0, 1, 2]);
    assert_eq!(unknown(&guide, "ls; sudo gti x"), [9, 10, 11]);
    assert_eq!(unknown(&guide, "ls é; gti x"), [6, 7, 8]);
    assert_eq!(unknown(&guide, "./gti x; cd y"), [0; 0]);

    let silent = Guide::new(Arc::new(HostCommands::new(None)));
    assert_eq!(unknown(&silent, "gti status"), [0; 0], "nobody knows");
}

#[test]
fn learns_an_alias_and_drops_a_typing_error() {
    let guide = guide(&["ls"]);
    guide.ran("ll /etc");
    assert_eq!(unknown(&guide, "ll "), [0, 1]);
    assert!(guide.heard(&answered("ll /etc", "total 8\r\n")));
    assert_eq!(unknown(&guide, "ll "), [0; 0]);
    assert_eq!(suggested(&guide, "ll").as_deref(), Some(" /etc"));

    for (command, answer) in [
        ("gti x", "-bash: gti: command not found\n"),
        ("gti x", "zsh: command not found: gti\n"),
        ("gti x", "bash: gti: opdracht niet gevonden\n"),
        ("gti x", "\nCommand 'gti' not found, did you mean:\n"),
    ] {
        guide.ran(command);
        assert!(guide.heard(&answered(command, answer)));
        assert_eq!(unknown(&guide, "gti "), [0, 1, 2], "{answer}");
        assert_eq!(suggested(&guide, "gt"), None, "{answer}");
    }
    // A program that is there may say what it wants.
    guide.ran("ls x");
    assert!(!guide.heard(&answered("ls x", "ls: x not found\n")));
    assert_eq!(suggested(&guide, "ls").as_deref(), Some(" x"));
}

fn vault(store: &Arc<MemoryStore>) -> Arc<Vault> {
    Arc::new(Vault::new(Arc::clone(store) as Arc<dyn SecretStore>))
}

fn host(digit: char) -> HostId {
    HostId::parse(&digit.to_string().repeat(16)).unwrap()
}

fn all(commands: &HostCommands) -> Vec<String> {
    commands.known().history.iter().map(str::to_owned).collect()
}

async fn load(store: &Arc<MemoryStore>, dir: &Path, id: &HostId) -> (Commands, Arc<HostCommands>) {
    let commands = Commands::new(Some(dir.to_owned()), vault(store));
    let (host, is_new) = commands.of(Some(id));
    assert!(is_new);
    commands.load(&host).await;
    (commands, host)
}

#[tokio::test]
async fn remembers_for_each_server_apart() {
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(MemoryStore::default());
    let (commands, first) = load(&store, dir.path(), &host('a')).await;
    let guide = Guide::new(Arc::clone(&first));
    guide.ran("echo special-word");
    guide.ran("ls");
    commands.save(&first).await;
    assert!(commands.problem().is_none());

    let file = dir.path().join(format!("{}.commands", host('a')));
    let content = fs::read(&file).unwrap();
    let shown = String::from_utf8_lossy(&content);
    assert!(!shown.contains("special-word") && !shown.contains("echo"));

    let (_, again) = load(&store, dir.path(), &host('a')).await;
    assert_eq!(all(&again), ["echo special-word", "ls"]);
    let (_, other) = load(&store, dir.path(), &host('b')).await;
    assert_eq!(all(&other), [""; 0]);

    // Not even if somebody gives the file to another server.
    fs::copy(&file, dir.path().join(format!("{}.commands", host('b')))).unwrap();
    let (commands, other) = load(&store, dir.path(), &host('b')).await;
    assert_eq!(all(&other), [""; 0]);
    assert!(matches!(
        commands.problem().as_deref(),
        Some(CommandsError::Damaged)
    ));
}

#[tokio::test]
async fn two_copies_of_cairn_do_not_lose_each_others_commands() {
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(MemoryStore::default());
    let (one, first) = load(&store, dir.path(), &host('a')).await;
    let (two, second) = load(&store, dir.path(), &host('a')).await;
    Guide::new(Arc::clone(&first)).ran("ls");
    Guide::new(Arc::clone(&second)).ran("pwd");
    one.save(&first).await;
    two.save(&second).await;
    assert_eq!(all(&second), ["ls", "pwd"]);
    let (_, again) = load(&store, dir.path(), &host('a')).await;
    assert_eq!(all(&again), ["ls", "pwd"]);
}

#[tokio::test]
async fn what_is_run_while_loading_is_the_newest() {
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(MemoryStore::default());
    let (commands, first) = load(&store, dir.path(), &host('a')).await;
    Guide::new(Arc::clone(&first)).ran("ls");
    commands.save(&first).await;

    let commands = Commands::new(Some(dir.path().to_owned()), vault(&store));
    let (again, _) = commands.of(Some(&host('a')));
    Guide::new(Arc::clone(&again)).ran("pwd");
    commands.load(&again).await;
    assert_eq!(all(&again), ["ls", "pwd"]);
    commands.save(&again).await;
    let (_, last) = load(&store, dir.path(), &host('a')).await;
    assert_eq!(all(&last), ["ls", "pwd"]);
}

#[tokio::test]
async fn forgetting_leaves_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(MemoryStore::default());
    let files = || {
        fs::read_dir(dir.path())
            .unwrap()
            .flatten()
            .filter(|entry| entry.path().extension().is_some_and(|e| e == "commands"))
            .count()
    };
    let (commands, first) = load(&store, dir.path(), &host('a')).await;
    let (second, _) = commands.of(Some(&host('b')));
    for known in [&first, &second] {
        Guide::new(Arc::clone(known)).ran("ls");
        commands.save(known).await;
    }
    assert_eq!(files(), 2);
    let key = SecretId::of_commands();
    assert!(store.read(&key).unwrap().is_some());

    commands.forget(&host('a'));
    assert_eq!(all(&first), [""; 0]);
    commands.delete(&host('a')).await;
    assert_eq!((files(), all(&second).len()), (1, 1));

    commands.forget_all();
    commands.delete_all().await;
    assert_eq!((files(), all(&second).len()), (0, 0));
    assert!(store.read(&key).unwrap().is_none());

    // It goes on with a new key.
    Guide::new(Arc::clone(&first)).ran("pwd");
    commands.save(&first).await;
    assert!(commands.problem().is_none());
    let (_, again) = load(&store, dir.path(), &host('a')).await;
    assert_eq!(all(&again), ["pwd"]);
}

/// An older version of Cairn recognized fewer secrets.
#[tokio::test]
async fn secrets_that_are_recognized_later_leave_the_file() {
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(MemoryStore::default());
    let id = host('a');
    let key = file::FileKey::random().unwrap();
    store.write(&SecretId::of_commands(), key.text()).unwrap();
    let path = dir.path().join(format!("{id}.commands"));
    let old = "c ls\nc ALTER USER bob PASSWORD 'geheim';\nc redis-cli -a geheim\nc pwd\nn ll\n";
    fs::write(&path, file::seal(&key, id.as_str(), old).unwrap()).unwrap();

    let (commands, known) = load(&store, dir.path(), &id).await;
    assert!(commands.problem().is_none());
    assert_eq!(all(&known), ["ls", "pwd"]);
    // Nothing had to be typed for that.
    let clean = fs::read(&path).unwrap();
    let text = file::open(&key, id.as_str(), &clean).unwrap();
    assert_eq!(text.as_str(), "c ls\nc pwd\nn ll\n");
    // A file without secrets is left as it is.
    load(&store, dir.path(), &id).await;
    assert_eq!(fs::read(&path).unwrap(), clean);
}

#[tokio::test]
async fn a_slow_write_does_not_bring_back_what_was_forgotten() {
    let known = HostCommands::new(Some(host('a')));
    let mut on_disk = Known::default();
    on_disk.apply(&Change::Add("ls".to_owned()));
    let before = known.known().forgotten;
    known.forget();
    store::replace(&known, before, on_disk, 0);
    assert_eq!(all(&known), [""; 0]);
}

#[tokio::test]
async fn without_a_keychain_nothing_is_written() {
    let dir = tempfile::tempdir().unwrap();
    let reason = SecretError::Unavailable {
        reason: "none".to_owned(),
    };
    let vault = Arc::new(Vault::new(Arc::new(NoStore::new(reason))));
    let commands = Commands::new(Some(dir.path().to_owned()), vault);
    let (known, _) = commands.of(Some(&host('a')));
    Guide::new(Arc::clone(&known)).ran("echo special-word");
    commands.save(&known).await;
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
    // It still works until Cairn closes.
    assert_eq!(all(&known), ["echo special-word"]);
    let problem = commands.problem().unwrap();
    assert!(matches!(*problem, CommandsError::Key(_)));
    assert!(!format!("{problem} {problem:?}").contains("special"));
}

#[tokio::test]
async fn a_lost_key_starts_again() {
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(MemoryStore::default());
    let (commands, known) = load(&store, dir.path(), &host('a')).await;
    Guide::new(Arc::clone(&known)).ran("ls");
    commands.save(&known).await;

    let empty = Arc::new(MemoryStore::default());
    let (commands, known) = load(&empty, dir.path(), &host('a')).await;
    assert_eq!(all(&known), [""; 0]);
    assert!(commands.problem().is_some());
    Guide::new(Arc::clone(&known)).ran("pwd");
    commands.save(&known).await;
    assert!(commands.problem().is_none());
    let (_, again) = load(&empty, dir.path(), &host('a')).await;
    assert_eq!(all(&again), ["pwd"]);
}

#[tokio::test]
async fn a_server_that_is_not_saved_leaves_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(MemoryStore::default());
    let commands = Commands::new(Some(dir.path().to_owned()), vault(&store));
    let (known, is_new) = commands.of(None);
    assert!(!is_new);
    Guide::new(Arc::clone(&known)).ran("ls");
    commands.save(&known).await;
    commands.save_all().await;
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
    assert!(store.read(&SecretId::of_commands()).unwrap().is_none());
}
