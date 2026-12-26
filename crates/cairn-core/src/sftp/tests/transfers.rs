//! Copying files, with everything that can go wrong on the way.

use std::fs;
use std::path::{Path, PathBuf};

use tempfile::TempDir;

use super::disk::TIME;
use super::*;
use crate::sftp::client::CHUNK_BYTES;

const CHUNK: usize = CHUNK_BYTES as usize;

/// Bytes that show it if any of them are missing or in the wrong place.
fn content(length: usize) -> Vec<u8> {
    (0..length as u32)
        .flat_map(|n| (n / 4 * 7).to_le_bytes())
        .take(length)
        .collect()
}

/// A disk with only `file` at home, and a folder here.
async fn with_file(data: &[u8]) -> (Setup, TempDir) {
    let disk = Disk::new();
    disk.file(at_home("file").as_bytes(), data);
    (open(disk).await, tempfile::tempdir().unwrap())
}

fn names_in(folder: &Path) -> Vec<String> {
    let mut names = Vec::new();
    let mut folders = vec![folder.to_owned()];
    while let Some(next) = folders.pop() {
        for entry in fs::read_dir(next).unwrap() {
            let path = entry.unwrap().path();
            let name = path
                .strip_prefix(folder)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/");
            names.push(name);
            if path.is_dir() {
                folders.push(path);
            }
        }
    }
    names.sort();
    names
}

impl Setup {
    /// Waits until the last transfer satisfies `done`.
    async fn transfer(&self, what: &str, done: impl Fn(&Transfer) -> bool) -> Transfer {
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            let last = self.files.transfers().pop().unwrap();
            if done(&last) {
                return last;
            }
            assert!(Instant::now() < deadline, "no {what}: {last:?}");
            sleep(Duration::from_millis(1)).await;
        }
    }

    async fn over(&self) -> Transfer {
        self.transfer("end", |transfer| transfer.state.is_over())
            .await
    }

    async fn asked(&self) -> Arc<Question> {
        let is_asking = |t: &Transfer| matches!(t.state, TransferState::Asking(_));
        match self.transfer("question", is_asking).await.state {
            TransferState::Asking(question) => question,
            _ => unreachable!(),
        }
    }

    fn answer(&self, question: &Arc<Question>, answer: Answer) {
        let id = self.files.transfers().pop().unwrap().id;
        self.files.answer(id, question, answer);
    }

    fn at_home(&self, name: &str) -> Option<Node> {
        self.disk.get(at_home(name).as_bytes())
    }
}

fn notes(transfer: &Transfer) -> Vec<String> {
    transfer.notes.iter().map(|note| note.to_string()).collect()
}

fn failure(transfer: &Transfer) -> String {
    match &transfer.state {
        TransferState::Failed(error) => error.to_string(),
        state => panic!("{state:?}"),
    }
}

fn is_done(transfer: &Transfer) -> bool {
    matches!(transfer.state, TransferState::Done)
}

fn write(folder: &TempDir, name: &str, data: &[u8]) -> PathBuf {
    let path = folder.path().join(name);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, data).unwrap();
    path
}

const REPLACE: Answer = Answer::Replace { for_all: false };
const SKIP: Answer = Answer::Skip { for_all: false };

#[tokio::test]
async fn files_of_every_size_arrive_whole() {
    for length in [0, 1, CHUNK - 1, CHUNK, CHUNK + 1, 1_000_003] {
        for mischief in [
            None,
            Some(Mischief::ShortReads(1000)),
            Some(Mischief::Plain),
        ] {
            let data = content(length);
            let (setup, here) = with_file(&data).await;
            if let Some(mischief) = mischief {
                let _ = setup.disk.clone().with(mischief);
            }
            setup.files.download(vec![at_home("file")], here.path());
            let transfer = setup.over().await;
            assert!(is_done(&transfer), "{length} {mischief:?} {transfer:?}");
            assert_eq!(names_in(here.path()), ["file"]);
            assert!(fs::read(here.path().join("file")).unwrap() == data);
            assert_eq!((transfer.files_done, transfer.files), (1, 1));
            assert_eq!(
                (transfer.bytes_done, transfer.bytes),
                (length as u64, length as u64)
            );

            fs::rename(here.path().join("file"), here.path().join("copy")).unwrap();
            setup
                .files
                .upload(vec![here.path().join("copy")], &path(HOME));
            let transfer = setup.over().await;
            assert!(is_done(&transfer), "{length} {mischief:?} {transfer:?}");
            assert_eq!(setup.disk.names(), ["copy", "file"]);
            assert!(setup.at_home("copy") == Some(Node::File(data)));
            assert_eq!(transfer.bytes_done, length as u64);

            // The folder on screen shows what is new.
            setup
                .wait("new listing", |view| {
                    view.folder
                        .as_ref()
                        .is_some_and(|folder| folder.entries.len() == 2)
                })
                .await;
            setup
                .wait("closed files", |_| setup.disk.open_handles() == 0)
                .await;
        }
    }
}

#[tokio::test]
async fn announced_sizes_are_only_hints() {
    let data = content(100_000);
    // Longer than announced, also much longer, is fine.
    for by in [-1, -40_000, -100_000] {
        let (setup, here) = with_file(&data).await;
        let _ = setup.disk.clone().with(Mischief::WrongSize(by));
        setup.files.download(vec![at_home("file")], here.path());
        assert!(is_done(&setup.over().await), "{by}");
        assert!(fs::read(here.path().join("file")).unwrap() == data, "{by}");
    }
    // Shorter means that something is missing.
    for by in [1, 40_000, i64::MAX] {
        let (setup, here) = with_file(&data).await;
        let _ = setup.disk.clone().with(Mischief::WrongSize(by));
        setup.files.download(vec![at_home("file")], here.path());
        let transfer = setup.over().await;
        assert_eq!(
            failure(&transfer),
            format!("{HOME}/file was cut off"),
            "{by}"
        );
        assert!(names_in(here.path()).is_empty(), "{by}");
    }
}

#[tokio::test]
async fn an_existing_file_here_is_only_replaced_on_request() {
    for (answer, expected) in [
        (REPLACE, &b"new"[..]),
        (SKIP, b"old!"),
        (Answer::Cancel, b"old!"),
    ] {
        let (setup, here) = with_file(b"new").await;
        write(&here, "file", b"old!");
        setup.files.download(vec![at_home("file")], here.path());
        let question = setup.asked().await;
        let Question::Exists {
            place,
            old,
            new,
            has_more,
        } = &*question
        else {
            panic!("{question:?}");
        };
        assert_eq!(*place, here.path().join("file").display().to_string());
        assert_eq!((old.0, new.0, *has_more), (Some(4), Some(3), false));
        assert!(old.1.is_some() && new.1.is_some());
        assert_eq!(fs::read(here.path().join("file")).unwrap(), b"old!");

        setup.answer(&question, answer.clone());
        let transfer = setup.over().await;
        let is_canceled = matches!(transfer.state, TransferState::Canceled);
        assert_eq!(is_canceled, answer == Answer::Cancel);
        assert_eq!(names_in(here.path()), ["file"]);
        assert_eq!(fs::read(here.path().join("file")).unwrap(), expected);
    }
}

#[tokio::test]
async fn an_existing_file_there_is_only_replaced_on_request() {
    for plain in [false, true] {
        for (answer, expected) in [
            (REPLACE, &b"new"[..]),
            (SKIP, b"old!"),
            (Answer::Cancel, b"old!"),
        ] {
            let mut disk = Disk::new();
            disk.file(at_home("file").as_bytes(), b"old!");
            if plain {
                disk = disk.with(Mischief::Plain);
            }
            let (setup, here) = (open(disk).await, tempfile::tempdir().unwrap());
            setup.disk.set_mode(&format!("{HOME}/file"), 0o600);
            setup
                .files
                .upload(vec![write(&here, "file", b"new")], &path(HOME));
            let question = setup.asked().await;
            let Question::Exists {
                place, old, new, ..
            } = &*question
            else {
                panic!("{question:?}");
            };
            assert_eq!(*place, format!("{HOME}/file"));
            assert_eq!((old.0, new.0), (Some(4), Some(3)));
            assert_eq!(
                old.1,
                Some(std::time::UNIX_EPOCH + Duration::from_secs(TIME.into()))
            );

            setup.answer(&question, answer);
            setup.over().await;
            assert_eq!(setup.disk.names(), ["file"]);
            assert_eq!(setup.at_home("file"), Some(Node::File(expected.to_vec())));
            // A private file stays private.
            assert_eq!(setup.disk.mode(&format!("{HOME}/file")), Some(0o600));
        }
    }
}

#[tokio::test]
async fn a_link_stays_and_its_target_is_replaced() {
    let (setup, here) = with_file(b"old").await;
    setup
        .disk
        .put(at_home("link").as_bytes(), Node::Link(b"file".to_vec()));
    setup
        .files
        .upload(vec![write(&here, "link", b"new")], &path(HOME));
    let question = setup.asked().await;
    setup.answer(&question, REPLACE);
    assert!(is_done(&setup.over().await));
    assert_eq!(setup.at_home("link"), Some(Node::Link(b"file".to_vec())));
    assert_eq!(setup.at_home("file"), Some(Node::File(b"new".to_vec())));
    assert_eq!(setup.disk.names(), ["file", "link"]);
}

#[tokio::test]
async fn a_file_that_appears_meanwhile_is_not_replaced() {
    let (setup, here) = with_file(&content(300_000)).await;
    let _ = setup.disk.clone().with(Mischief::Silent("read"));
    setup.files.download(vec![at_home("file")], here.path());
    setup
        .transfer("start", |t| matches!(t.state, TransferState::Running))
        .await;
    sleep(Duration::from_millis(50)).await;
    write(&here, "file", b"mine");
    setup.disk.behave();
    let question = setup.asked().await;
    assert_eq!(fs::read(here.path().join("file")).unwrap(), b"mine");
    setup.answer(&question, SKIP);
    assert!(is_done(&setup.over().await));
    assert_eq!(names_in(here.path()), ["file"]);
    assert_eq!(fs::read(here.path().join("file")).unwrap(), b"mine");

    let (setup, here) = with_file(b"").await;
    let _ = setup.disk.clone().with(Mischief::Silent("write"));
    setup
        .files
        .upload(vec![write(&here, "new", &content(300_000))], &path(HOME));
    setup
        .wait("temporary file", |_| setup.disk.names().len() == 2)
        .await;
    setup.disk.file(at_home("new").as_bytes(), b"theirs");
    setup.disk.behave();
    let question = setup.asked().await;
    setup.answer(&question, SKIP);
    assert!(is_done(&setup.over().await));
    assert_eq!(setup.disk.names(), ["file", "new"]);
    assert_eq!(setup.at_home("new"), Some(Node::File(b"theirs".to_vec())));
}

/// Stops a transfer after each number of requests, and checks that there is the
/// old file or the whole new one, and nothing else.
#[tokio::test]
async fn stopping_at_any_moment_leaves_no_half_file() {
    let (old, new) = (content(5), content(200_000));
    let mut finished = 0;
    for after in 0..40 {
        for cut in [false, true] {
            let (setup, here) = with_file(&new).await;
            write(&here, "file", &old);
            setup.disk.take_log();
            setup.files.download(vec![at_home("file")], here.path());
            stop(&setup, after, cut).await;
            let left = fs::read(here.path().join("file")).unwrap();
            assert!(left == old || left == new, "download {after} {cut}");
            setup
                .wait("clean folder", |_| names_in(here.path()) == ["file"])
                .await;

            let (setup, here) = with_file(&old).await;
            let source = write(&here, "file", &new);
            setup.disk.take_log();
            setup.files.upload(vec![source], &path(HOME));
            let transfer = stop(&setup, after, cut).await;
            let left = setup.at_home("file").unwrap();
            let is_new = left == Node::File(new.clone());
            assert!(
                is_new || left == Node::File(old.clone()),
                "upload {after} {cut}"
            );
            if is_done(&transfer) {
                assert!(is_new);
                finished += 1;
            }
            if !cut {
                assert_eq!(setup.disk.names(), ["file"], "upload {after}");
                setup
                    .wait("closed files", |_| setup.disk.open_handles() == 0)
                    .await;
            }
        }
    }
    assert!(finished > 0, "none of them got to the end");
}

/// Answers the question with yes, and cancels or cuts the line once there were
/// `after` more requests.
async fn stop(setup: &Setup, after: usize, cut: bool) -> Transfer {
    let deadline = Instant::now() + Duration::from_secs(20);
    let mut stopped = false;
    loop {
        let transfer = setup.files.transfers().pop().unwrap();
        if transfer.state.is_over() {
            return transfer;
        }
        assert!(Instant::now() < deadline, "{transfer:?}");
        if let TransferState::Asking(question) = &transfer.state {
            setup.answer(question, REPLACE);
        }
        if !stopped && setup.disk.requests() >= after {
            stopped = true;
            if cut {
                setup.line.lock().unwrap().take().unwrap().cut();
            } else {
                setup.files.cancel(transfer.id);
            }
        }
        tokio::task::yield_now().await;
        if stopped {
            sleep(Duration::from_millis(1)).await;
        }
    }
}

#[tokio::test]
async fn a_full_disk_there_leaves_nothing() {
    let (setup, here) = with_file(b"old").await;
    let _ = setup.disk.clone().with(Mischief::FullDisk(100_000));
    setup
        .files
        .upload(vec![write(&here, "big", &content(300_000))], &path(HOME));
    let transfer = setup.over().await;
    assert!(
        failure(&transfer).ends_with(": No space left on device"),
        "{transfer:?}"
    );
    assert_eq!(setup.disk.names(), ["file"]);
}

#[tokio::test]
async fn a_temporary_file_that_stays_is_named() {
    let (setup, here) = with_file(b"old").await;
    let _ = setup
        .disk
        .clone()
        .with(Mischief::FullDisk(10))
        .with(Mischief::Refuse("remove", StatusCode::PermissionDenied));
    setup
        .files
        .upload(vec![write(&here, "big", &content(300))], &path(HOME));
    let transfer = setup.over().await;
    let left: Vec<String> = setup
        .disk
        .names()
        .into_iter()
        .filter(|n| n != "file")
        .collect();
    assert_eq!(left.len(), 1);
    assert_eq!(
        notes(&transfer),
        [format!(
            "the temporary file {HOME}/{} is still on the server",
            left[0]
        )]
    );
}

fn tree() -> Disk {
    let disk = Disk::new();
    for folder in ["top", "top/a", "top/a/deep", "top/empty"] {
        disk.put(at_home(folder).as_bytes(), Node::Folder);
    }
    for (file, length) in [("top/1", 10), ("top/a/2", 70_000), ("top/a/deep/3", 0)] {
        disk.file(at_home(file).as_bytes(), &content(length));
    }
    disk.put(at_home("top/link").as_bytes(), Node::Link(b"/".to_vec()));
    disk.put(at_home("top/a/pipe").as_bytes(), Node::Pipe);
    disk
}

const TREE: [&str; 7] = [
    "top",
    "top/1",
    "top/a",
    "top/a/2",
    "top/a/deep",
    "top/a/deep/3",
    "top/empty",
];

#[tokio::test]
async fn folders_go_both_ways() {
    let setup = open(tree()).await;
    let here = tempfile::tempdir().unwrap();
    setup.files.download(vec![at_home("top")], here.path());
    let transfer = setup.over().await;
    assert!(is_done(&transfer), "{transfer:?}");
    assert_eq!(names_in(here.path()), TREE);
    assert!(fs::read(here.path().join("top/a/2")).unwrap() == content(70_000));
    assert_eq!((transfer.files_done, transfer.files), (3, 3));
    assert_eq!(transfer.bytes_done, 70_010);
    let mut found = notes(&transfer);
    found.sort();
    assert_eq!(
        found,
        [
            format!("{HOME}/top/a/pipe was left out: it is neither a file nor a folder"),
            format!("the link {HOME}/top/link was left out"),
        ]
    );

    let there = open(Disk::new()).await;
    there
        .files
        .upload(vec![here.path().join("top")], &path(HOME));
    let transfer = there.over().await;
    assert!(is_done(&transfer), "{transfer:?}");
    assert_eq!(there.disk.names(), TREE);
    assert!(there.at_home("top/a/2") == Some(Node::File(content(70_000))));

    // Again: folders are used as they are, and one answer is enough.
    there
        .files
        .upload(vec![here.path().join("top")], &path(HOME));
    let question = there.asked().await;
    there.answer(&question, Answer::Skip { for_all: true });
    let transfer = there.over().await;
    assert!(is_done(&transfer), "{transfer:?}");
    assert_eq!(
        (transfer.files_done, transfer.files, transfer.bytes),
        (0, 0, 0)
    );

    setup.files.download(vec![at_home("top")], here.path());
    let question = setup.asked().await;
    setup.answer(&question, Answer::Replace { for_all: true });
    let transfer = setup.over().await;
    assert_eq!(transfer.files_done, 3);
    assert_eq!(names_in(here.path()), TREE);
}

#[tokio::test]
async fn a_chosen_link_is_followed() {
    let disk = tree();
    disk.put(at_home("way").as_bytes(), Node::Link(b"top/a".to_vec()));
    let setup = open(disk).await;
    let here = tempfile::tempdir().unwrap();
    setup.files.download(vec![at_home("way")], here.path());
    assert!(is_done(&setup.over().await));
    assert_eq!(
        names_in(here.path()),
        ["way", "way/2", "way/deep", "way/deep/3"]
    );
}

#[tokio::test]
async fn one_bad_file_does_not_stop_the_others() {
    let here = tempfile::tempdir().unwrap();
    for (name, length) in [("top/a", 10), ("top/b", 50_000), ("top/c", 20)] {
        write(&here, name, &content(length));
    }
    let setup = open(Disk::new().with(Mischief::FullDisk(1000))).await;
    setup
        .files
        .upload(vec![here.path().join("top")], &path(HOME));
    let transfer = setup.over().await;
    assert!(is_done(&transfer), "{transfer:?}");
    assert_eq!(setup.disk.names(), ["top", "top/a", "top/c"]);
    assert_eq!((transfer.files_done, transfer.files), (2, 2));
    assert_eq!((transfer.bytes_done, transfer.bytes), (30, 30));
    assert_eq!(transfer.notes.len(), 1, "{:?}", notes(&transfer));
}

#[tokio::test]
async fn something_else_with_the_name_of_a_folder_is_left_alone() {
    let setup = open(tree()).await;
    let here = tempfile::tempdir().unwrap();
    write(&here, "top/a", b"a file");
    setup.files.download(vec![at_home("top")], here.path());
    let transfer = setup.over().await;
    assert!(is_done(&transfer), "{transfer:?}");
    assert_eq!(fs::read(here.path().join("top/a")).unwrap(), b"a file");
    assert_eq!(
        names_in(here.path()),
        ["top", "top/1", "top/a", "top/empty"]
    );

    // A file does not take the place of a folder either.
    let single = write(&here, "docs", b"x");
    let there = open(some_files()).await;
    there.files.upload(vec![single], &path(HOME));
    assert_eq!(
        failure(&there.over().await),
        format!("{HOME}/docs exists already")
    );
    assert_eq!(there.at_home("docs"), Some(Node::Folder));
}

#[tokio::test]
async fn names_that_cannot_be_used_here_are_asked_about() {
    // A backslash is allowed on the server and nowhere here.
    let disk = Disk::new();
    disk.put(at_home("top").as_bytes(), Node::Folder);
    for name in [r"top/..\..\evil", r"top/a\b", "top/good"] {
        disk.file(at_home(name).as_bytes(), name.as_bytes());
    }
    let run = async |answers: Vec<Answer>| {
        let setup = open(disk.clone()).await;
        let outer = tempfile::tempdir().unwrap();
        let here = outer.path().join("x").join("y");
        fs::create_dir_all(&here).unwrap();
        setup.files.download(vec![at_home("top")], &here);
        for answer in answers {
            let question = setup.asked().await;
            assert!(
                matches!(&*question, Question::UnusableName { .. }),
                "{question:?}"
            );
            setup.answer(&question, answer);
        }
        setup.over().await;
        names_in(outer.path())
    };
    let save = |name: &str, for_all| Answer::SaveAs {
        name: LocalName::new(name).unwrap(),
        for_all,
    };
    assert_eq!(
        run(vec![save("one", false), save("two", false)]).await,
        [
            "x",
            "x/y",
            "x/y/top",
            "x/y/top/good",
            "x/y/top/one",
            "x/y/top/two"
        ]
    );
    assert_eq!(
        run(vec![save("one", true)]).await,
        [
            "x",
            "x/y",
            "x/y/top",
            "x/y/top/a_b",
            "x/y/top/good",
            "x/y/top/one"
        ]
    );
    assert_eq!(
        run(vec![Answer::Skip { for_all: true }]).await,
        ["x", "x/y", "x/y/top", "x/y/top/good"]
    );
}

#[tokio::test]
async fn too_deep_or_missing_things_are_refused() {
    let disk = Disk::new();
    let mut deep = "d".to_owned();
    for _ in 0..70 {
        disk.put(at_home(&deep).as_bytes(), Node::Folder);
        deep.push_str("/d");
    }
    let setup = open(disk).await;
    let here = tempfile::tempdir().unwrap();
    setup.files.download(vec![at_home("d")], here.path());
    assert!(failure(&setup.over().await).ends_with("holds too much to copy at once"));
    assert!(names_in(here.path()).is_empty());

    setup.files.download(vec![at_home("missing")], here.path());
    let missing = format!("{HOME}/missing does not exist on the server");
    assert_eq!(failure(&setup.over().await), missing);
    setup
        .files
        .upload(vec![here.path().join("missing")], &path(HOME));
    assert!(failure(&setup.over().await).starts_with("cannot use "));
}

#[tokio::test]
async fn transfers_wait_for_each_other() {
    let (setup, here) = with_file(&content(100_000)).await;
    let _ = setup.disk.clone().with(Mischief::Silent("read"));
    for _ in 0..3 {
        setup.files.download(vec![at_home("file")], here.path());
    }
    setup.files.upload(
        vec![write(&here, "a", b"1"), write(&here, "b", b"2")],
        &path(HOME),
    );
    let started =
        |t: &Transfer| !matches!(t.state, TransferState::Waiting | TransferState::Canceled);
    setup
        .wait("start", |_| setup.files.transfers().iter().any(started))
        .await;
    let transfers = setup.files.transfers();
    assert_eq!(transfers.iter().filter(|t| started(t)).count(), 1);
    assert_eq!(setup.files.active_transfers(), 4);
    assert_eq!(transfers[0].name, "file");
    assert_eq!(transfers[3].name, "2 items");
    assert_eq!(transfers[3].direction, Direction::Upload);

    // One that waits can be cancelled, and walking around goes on.
    setup.files.cancel(transfers[1].id);
    setup.files.cancel(transfers[2].id);
    assert_eq!(setup.files.active_transfers(), 2);
    setup.disk.behave();
    assert!(is_done(&setup.over().await));
    assert_eq!(setup.disk.names(), ["a", "b", "file"]);
    assert_eq!(names_in(here.path()), ["a", "b", "file"]);

    setup.files.clear_finished();
    assert!(setup.files.transfers().is_empty());
    assert!(setup.disk.most_open() <= 2);
}

#[tokio::test]
async fn an_answer_counts_only_for_its_question() {
    let (setup, here) = with_file(b"new").await;
    write(&here, "file", b"old");
    setup.files.download(vec![at_home("file")], here.path());
    let question = setup.asked().await;
    let copy = Arc::new((*question).clone());
    setup.answer(&copy, REPLACE);
    sleep(Duration::from_millis(20)).await;
    assert!(matches!(
        setup.files.transfers()[0].state,
        TransferState::Asking(_)
    ));

    // Cancelling is an answer too.
    setup.files.cancel(setup.files.transfers()[0].id);
    assert!(matches!(setup.over().await.state, TransferState::Canceled));
    assert_eq!(fs::read(here.path().join("file")).unwrap(), b"old");
}

#[tokio::test]
async fn progress_of_a_hidden_session_does_not_wake() {
    let (setup, here) = with_file(&content(3_000_000)).await;
    setup.files.set_shown(false);
    setup.calls.store(0, Ordering::Relaxed);
    setup.files.download(vec![at_home("file")], here.path());
    assert!(is_done(&setup.over().await));
    // Added, begun, found out, counted, and done.
    let calls = setup.calls.load(Ordering::Relaxed);
    assert!(calls <= 6, "{calls}");
}

#[tokio::test]
async fn a_lost_connection_ends_all_transfers() {
    let (setup, here) = with_file(&content(100_000)).await;
    let _ = setup.disk.clone().with(Mischief::Silent("read"));
    for _ in 0..2 {
        setup.files.download(vec![at_home("file")], here.path());
    }
    setup.transfer("start", |_| setup.disk.requests() > 0).await;
    setup.line.lock().unwrap().take().unwrap().cut();
    setup
        .wait("failure", |view| {
            matches!(view.state, FilesState::Failed(_))
        })
        .await;
    for transfer in setup.files.transfers() {
        assert_eq!(failure(&transfer), "the connection for files was lost");
    }
    assert_eq!(setup.files.active_transfers(), 0);
    setup
        .wait("clean folder", |_| names_in(here.path()).is_empty())
        .await;
}
