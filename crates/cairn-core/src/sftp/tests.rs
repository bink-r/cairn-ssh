use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use russh_sftp::protocol::StatusCode;
use tokio::task::JoinHandle;
use tokio::time::{Instant, sleep};

use self::disk::{Disk, HOME, Line, Mischief, Node};
use super::files::channel;
use super::*;

mod disk;
mod transfers;

/// Files of a server in memory, served by a task.
struct Setup {
    files: Files,
    disk: Disk,
    line: Arc<std::sync::Mutex<Option<Line>>>,
    calls: Arc<AtomicUsize>,
    task: JoinHandle<()>,
}

impl Drop for Setup {
    fn drop(&mut self) {
        self.task.abort();
    }
}

fn serve(disk: Disk) -> Setup {
    let calls = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&calls);
    let (files, mut service) = channel(Arc::new(move || {
        counter.fetch_add(1, Ordering::Relaxed);
    }));
    let line = Arc::new(std::sync::Mutex::new(None));
    let (served, kept) = (disk.clone(), Arc::clone(&line));
    let task = tokio::spawn(async move {
        let connect = || -> super::files::Opening<'_, _> {
            Box::pin(async {
                let (stream, line) = served.connect();
                *kept.lock().unwrap() = Some(line);
                Ok(stream)
            })
        };
        match service.run(connect).await {}
    });
    Setup {
        files,
        disk,
        line,
        calls,
        task,
    }
}

async fn open(disk: Disk) -> Setup {
    let setup = serve(disk);
    setup.files.open();
    setup.settle().await;
    setup
}

impl Setup {
    async fn wait(&self, what: &str, done: impl Fn(&FilesView) -> bool) -> FilesView {
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            let view = self.files.view();
            if done(&view) {
                return view;
            }
            assert!(Instant::now() < deadline, "no {what}: {view:?}");
            sleep(Duration::from_millis(2)).await;
        }
    }

    /// Waits until everything that was asked for is done.
    async fn settle(&self) -> FilesView {
        // The task takes the command in first.
        sleep(Duration::from_millis(20)).await;
        self.wait("rest", |view| {
            !view.is_busy && !matches!(view.state, FilesState::Opening)
        })
        .await
    }

    fn names(&self) -> Vec<String> {
        let folder = self.files.view().folder.unwrap();
        let order = folder.arranged(SortBy::Name, false, true);
        order
            .into_iter()
            .map(|index| folder.entries[index].name.to_string())
            .collect()
    }

    fn here(&self) -> String {
        self.files.view().folder.unwrap().path.to_string()
    }

    fn problem(&self) -> String {
        let problem = self.files.view().problem;
        problem.map_or_else(String::new, |problem| problem.to_string())
    }
}

fn path(text: &str) -> RemotePath {
    RemotePath::new(text).unwrap()
}

fn at_home(name: &str) -> RemotePath {
    path(&format!("{HOME}/{name}"))
}

/// A disk with a little of everything.
fn some_files() -> Disk {
    let disk = Disk::new();
    disk.put(at_home("docs").as_bytes(), Node::Folder);
    disk.file(at_home("docs/a.txt").as_bytes(), b"a");
    disk.file(at_home("notes.txt").as_bytes(), b"hello");
    disk.file(at_home(".profile").as_bytes(), b"");
    disk.put(at_home("link").as_bytes(), Node::Link(b"docs".to_vec()));
    disk.put(at_home("pipe").as_bytes(), Node::Pipe);
    disk
}

#[tokio::test]
async fn opens_in_the_home_folder() {
    let setup = serve(some_files());
    assert!(matches!(setup.files.view().state, FilesState::Closed));
    setup.files.open();
    assert!(matches!(setup.files.view().state, FilesState::Opening));
    // Twice is once.
    setup.files.open();
    let view = setup.settle().await;

    assert!(matches!(view.state, FilesState::Open));
    assert_eq!(setup.here(), HOME);
    assert_eq!(
        setup.names(),
        ["docs", ".profile", "link", "notes.txt", "pipe"]
    );
    let folder = view.folder.unwrap();
    let kind = |name: &str| {
        let entry = folder
            .entries
            .iter()
            .find(|entry| entry.name.to_string() == name);
        entry.map(|entry| (entry.kind, entry.size))
    };
    assert_eq!(kind("docs").unwrap().0, EntryKind::Folder);
    assert_eq!(kind("notes.txt"), Some((EntryKind::File, Some(5))));
    assert_eq!(kind("link").unwrap().0, EntryKind::Link);
    assert_eq!(kind("pipe").unwrap().0, EntryKind::Other);
    let inits = setup
        .disk
        .take_log()
        .iter()
        .filter(|l| *l == "init")
        .count();
    assert_eq!(inits, 1);
    assert!(setup.calls.load(Ordering::Relaxed) >= 2);
}

#[tokio::test]
async fn walks_through_folders() {
    let setup = open(some_files()).await;
    let files = &setup.files;
    files.go(at_home("docs"));
    setup.settle().await;
    assert_eq!(
        (setup.here(), setup.names()),
        (format!("{HOME}/docs"), vec!["a.txt".to_owned()])
    );

    for (typed, expected) in [
        ("..", HOME),
        ("docs/../../me/docs", "/home/me/docs"),
        ("~", HOME),
        ("/", "/"),
        // A link leads to where it points.
        ("~/link", "/home/me/docs"),
    ] {
        files.go_to_typed(typed);
        setup.settle().await;
        assert_eq!(setup.problem(), "", "{typed}");
        assert_eq!(setup.here(), expected, "{typed}");
    }
    // Up from a link is where the link is.
    files.go(at_home("link"));
    setup.settle().await;
    assert_eq!(setup.names(), ["a.txt"]);
    files.go_up();
    setup.settle().await;
    assert_eq!(setup.here(), HOME);

    files.go(path("/"));
    setup.settle().await;
    files.go_up();
    setup.settle().await;
    assert_eq!(setup.here(), "/");
    assert_eq!(setup.disk.open_handles(), 0);
}

#[tokio::test]
async fn a_folder_that_cannot_be_shown_leaves_the_old_one() {
    let setup = open(some_files()).await;
    let missing = format!("{HOME}/missing does not exist on the server");
    for (typed, problem) in [
        ("missing", missing.as_str()),
        ("notes.txt", "the server refused /home/me/notes.txt"),
        ("  ", "enter a path"),
    ] {
        setup.files.go_to_typed(typed);
        setup.settle().await;
        assert_eq!(setup.problem(), problem);
        assert_eq!(setup.here(), HOME);
    }
    setup.files.dismiss_problem();
    assert_eq!(setup.problem(), "");

    setup.files.go_to_typed("missing");
    setup.settle().await;
    setup.files.reload();
    setup.settle().await;
    assert_eq!(setup.problem(), "", "what works takes the problem away");
}

#[tokio::test]
async fn makes_renames_and_deletes() {
    let setup = open(some_files()).await;
    let files = &setup.files;
    let home = path(HOME);

    files.make_folder(&home, "new one");
    setup.settle().await;
    assert_eq!(
        setup.disk.get(at_home("new one").as_bytes()),
        Some(Node::Folder)
    );
    assert!(setup.names().contains(&"new one".to_owned()));

    files.rename(&at_home("new one"), "other");
    files.rename(&at_home("notes.txt"), "read me.txt");
    setup.settle().await;
    let names = setup.names();
    assert_eq!(
        names,
        ["docs", "other", ".profile", "link", "pipe", "read me.txt"]
    );

    files.delete(vec![
        at_home("other"),
        at_home("read me.txt"),
        at_home("link"),
    ]);
    setup.settle().await;
    assert_eq!(setup.names(), ["docs", ".profile", "pipe"]);
    assert!(
        setup.disk.get(at_home("docs/a.txt").as_bytes()).is_some(),
        "only the link goes"
    );
    assert_eq!(setup.problem(), "");
}

#[tokio::test]
async fn nothing_is_replaced_or_deleted_by_accident() {
    for disk in [some_files(), some_files().with(Mischief::Plain)] {
        let setup = open(disk).await;
        let files = &setup.files;
        let exists = |name: &str| format!("{HOME}/{name} exists already");

        files.make_folder(&path(HOME), "docs");
        setup.settle().await;
        assert_eq!(setup.problem(), exists("docs"));

        files.rename(&at_home(".profile"), "notes.txt");
        setup.settle().await;
        assert_eq!(setup.problem(), exists("notes.txt"));
        let kept = Some(Node::File(b"hello".to_vec()));
        assert_eq!(setup.disk.get(at_home("notes.txt").as_bytes()), kept);

        files.delete(vec![at_home("notes.txt"), at_home("docs"), at_home("pipe")]);
        setup.settle().await;
        assert_eq!(
            setup.problem(),
            format!("cannot delete {HOME}/docs. Only empty folders can be deleted")
        );
        // It stops there, and shows what is gone.
        assert_eq!(setup.names(), ["docs", ".profile", "link", "pipe"]);
    }
}

#[tokio::test]
async fn typed_names_are_names() {
    let setup = open(some_files()).await;
    for name in ["", "  ", ".", "..", "a/b", "../x"] {
        setup.files.make_folder(&path(HOME), name);
        assert_eq!(
            setup.problem(),
            "a name cannot be empty and cannot hold a slash",
            "{name:?}"
        );
        setup.files.dismiss_problem();
        setup.files.rename(&at_home("notes.txt"), name);
        assert!(!setup.problem().is_empty(), "{name:?}");
        setup.files.dismiss_problem();
    }
    setup.settle().await;
    assert_eq!(setup.names().len(), 5);
}

#[tokio::test]
async fn strange_names_can_be_used() {
    let disk = Disk::new();
    let odd = [
        b"\xff\xfe".as_slice(),
        b"a\nb",
        "\u{202e}gpj.exe".as_bytes(),
        b" ",
    ];
    for name in odd {
        disk.file([HOME.as_bytes(), b"/", name].concat(), b"x");
    }
    let setup = open(disk).await;
    let folder = setup.files.view().folder.unwrap();
    assert_eq!(folder.entries.len(), odd.len());

    let paths = folder
        .entries
        .iter()
        .map(|entry| folder.path.join(&entry.name));
    setup.files.delete(paths.collect());
    setup.settle().await;
    assert_eq!(setup.problem(), "");
    assert!(setup.disk.names().is_empty());
}

#[tokio::test]
async fn names_that_are_paths_are_left_out() {
    let mut collector = listing::Collector::new(path("/x"));
    let names = [
        "ok",
        "../../etc/passwd",
        "/etc",
        "a/b",
        "",
        ".",
        "..",
        "a\0b",
    ];
    collector.add(names.map(russh_sftp::protocol::File::dummy).into());
    let folder = collector.finish();
    assert_eq!(folder.entries.len(), 1);
    assert_eq!(folder.unusable, 5);
}

#[tokio::test]
async fn endless_folders_are_cut_off() {
    let setup = open(some_files().with(Mischief::EndlessFolders)).await;
    let folder = setup.files.view().folder.unwrap();
    assert!(folder.is_cut_off);
    assert_eq!(folder.entries.len(), listing::MAX_ENTRIES);
    // The folder on the server is closed all the same.
    assert_eq!(setup.disk.open_handles(), 0);

    let setup = open(some_files().with(Mischief::HugeNames)).await;
    let folder = setup.files.view().folder.unwrap();
    assert!(folder.is_cut_off);
    assert!(folder.entries.len() < 1000);
}

#[tokio::test]
async fn empty_answers_end_it() {
    let setup = open(some_files().with(Mischief::EmptyAnswers)).await;
    assert_eq!(
        setup.problem(),
        "the server sent an answer that makes no sense"
    );
    setup.disk.behave();
    setup.files.reload();
    setup.settle().await;
    assert_eq!(setup.names().len(), 5);
}

#[tokio::test]
async fn a_later_place_does_not_wait_for_an_earlier_one() {
    let setup = open(some_files()).await;
    setup.disk.put("/srv", Node::Folder);
    setup.disk.take_log();
    let disk = setup.disk.clone().with(Mischief::Silent("opendir"));
    setup.files.go(at_home("docs"));
    let asked = |log: Vec<String>| log.iter().any(|line| line.starts_with("opendir"));
    setup.wait("request", |_| asked(disk.take_log())).await;
    assert!(setup.files.view().is_busy);

    setup.files.go(path("/srv"));
    // Not lost, although it came while the server was busy.
    setup.files.make_folder(&path("/srv"), "new");
    sleep(Duration::from_millis(30)).await;
    disk.behave();
    setup.settle().await;
    assert_eq!(
        (setup.here(), setup.names()),
        ("/srv".to_owned(), vec!["new".to_owned()])
    );
    // Also of the folder that nobody waited for.
    setup
        .wait("closed folders", |_| setup.disk.open_handles() == 0)
        .await;
}

#[tokio::test]
async fn a_lost_connection_can_be_opened_again() {
    let setup = open(some_files()).await;
    setup.line.lock().unwrap().take().unwrap().cut();
    setup.files.reload();
    let view = setup
        .wait("failure", |view| {
            matches!(view.state, FilesState::Failed(_))
        })
        .await;
    let FilesState::Failed(error) = view.state else {
        unreachable!()
    };
    assert_eq!(error.to_string(), "the connection for files was lost");
    assert!(!view.is_busy);

    setup.files.open();
    setup.settle().await;
    assert!(matches!(setup.files.view().state, FilesState::Open));
}

#[tokio::test(start_paused = true)]
async fn a_server_that_never_answers_is_given_up() {
    let setup = serve(Disk::new().with(Mischief::Silent("init")));
    setup.files.open();
    let started = Instant::now();
    while !matches!(setup.files.view().state, FilesState::Failed(_)) {
        assert!(started.elapsed() < Duration::from_secs(30));
        sleep(Duration::from_millis(100)).await;
    }
    let FilesState::Failed(error) = setup.files.view().state else {
        unreachable!()
    };
    assert_eq!(error.to_string(), "the server did not answer in time");
}

#[tokio::test]
async fn a_home_that_cannot_be_read_is_still_a_place() {
    let refuse = Mischief::Refuse("opendir", StatusCode::PermissionDenied);
    let setup = open(some_files().with(refuse)).await;
    assert!(matches!(setup.files.view().state, FilesState::Open));
    assert_eq!(setup.here(), HOME);
    assert_eq!(
        setup.problem(),
        format!("the server denies access to {HOME}")
    );
}

#[test]
fn messages_from_the_server_are_shown_safely() {
    use russh_sftp::client::error::Error;
    use russh_sftp::protocol::Status;
    let refused = |message: &str| {
        let status = Status {
            id: 1,
            status_code: StatusCode::Failure,
            error_message: message.to_owned(),
            language_tag: String::new(),
        };
        SftpError::about("/a", Error::Status(status)).to_string()
    };
    assert_eq!(refused("Failure"), "the server refused /a");
    assert_eq!(
        refused("Quota \u{1b}[31m"),
        "the server refused /a: Quota \\u{1b}[31m"
    );
    assert!(refused(&"x".repeat(100_000)).len() < 1000);
}

#[test]
fn entries_are_sorted_with_folders_first() {
    let entry = |name: &str, kind, size, seconds| Entry {
        name: RemoteName::new(name).unwrap(),
        kind,
        size: Some(size),
        modified: Some(std::time::UNIX_EPOCH + Duration::from_secs(seconds)),
    };
    let folder = Folder {
        path: path("/"),
        entries: vec![
            entry("b", EntryKind::File, 1, 30),
            entry("A", EntryKind::File, 3, 10),
            entry("z", EntryKind::Folder, 9, 20),
            entry(".x", EntryKind::File, 1, 20),
            entry("y", EntryKind::Folder, 1, 40),
        ],
        is_cut_off: false,
        unusable: 0,
    };
    let names = |by, descending, hidden| {
        let order = folder.arranged(by, descending, hidden).into_iter();
        let names: Vec<String> = order.map(|i| folder.entries[i].name.to_string()).collect();
        names.join(" ")
    };
    assert_eq!(names(SortBy::Name, false, false), "y z A b");
    assert_eq!(names(SortBy::Name, true, false), "z y b A");
    assert_eq!(names(SortBy::Size, false, true), "y z .x b A");
    assert_eq!(names(SortBy::Size, true, true), "z y A .x b");
    assert_eq!(names(SortBy::Modified, true, true), "y z b .x A");
}
