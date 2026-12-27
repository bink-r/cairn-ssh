//! Files on a real OpenSSH server. They need Docker and run with
//! `scripts/check.ps1 -Integration`.

// Helpers outside of `#[test]` functions may panic as well.
#![allow(clippy::expect_used)]

mod support;

use std::fs;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use cairn_core::session::{CloseReason, Session, SessionState};
use cairn_core::sftp::{
    Answer, EntryKind, Files, FilesState, FilesView, Question, RemotePath, SortBy, Transfer,
    TransferState,
};
use cairn_core::ssh::ConnectRequest;
use support::session::*;
use support::{SshServer, SshServerOptions, TestResult, USER, keys};
use tempfile::tempdir;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::tcp::{OwnedReadHalf, OwnedWriteHalf};
use tokio::net::{TcpListener, TcpStream};
use tokio::time::{Instant, sleep, sleep_until};

const HOME: &str = "/home/cairn";
/// Long enough for the large file.
const LONG: Duration = Duration::from_secs(60);
/// The longest that the echo of a key may usually take during a transfer. The pace
/// of a transfer lets a quarter of a second of data wait, and a slow computer, such
/// as the one of CI, gets that far without a slow line.
const ECHO: Duration = Duration::from_millis(500);

async fn wait_files(files: &Files, what: &str, done: impl Fn(&FilesView) -> bool) -> FilesView {
    let deadline = Instant::now() + LONG;
    loop {
        let view = files.view();
        if done(&view) {
            return view;
        }
        assert!(Instant::now() < deadline, "no {what}: {view:?}");
        sleep(Duration::from_millis(5)).await;
    }
}

/// Waits until what was asked for is done.
async fn settle(files: &Files) -> FilesView {
    sleep(Duration::from_millis(50)).await;
    wait_files(files, "rest", |view| {
        !view.is_busy && !matches!(view.state, FilesState::Opening)
    })
    .await
}

async fn wait_transfer(files: &Files, what: &str, done: impl Fn(&Transfer) -> bool) -> Transfer {
    let deadline = Instant::now() + LONG;
    loop {
        if let Some(last) = files.transfers().pop().filter(|last| done(last)) {
            return last;
        }
        assert!(
            Instant::now() < deadline,
            "no {what}: {:?}",
            files.transfers()
        );
        sleep(Duration::from_millis(2)).await;
    }
}

async fn over(files: &Files) -> Transfer {
    wait_transfer(files, "end", |transfer| transfer.state.is_over()).await
}

async fn done(files: &Files) -> Transfer {
    let transfer = over(files).await;
    let is_done = matches!(transfer.state, TransferState::Done);
    assert!(is_done && transfer.notes.is_empty(), "{transfer:?}");
    transfer
}

fn path(text: &str) -> RemotePath {
    RemotePath::new(text).expect("an absolute path")
}

fn names(files: &Files) -> Vec<String> {
    let folder = files.view().folder.expect("a folder");
    let order = folder.arranged(SortBy::Name, false, false).into_iter();
    order
        .map(|index| folder.entries[index].name.to_string())
        .collect()
}

fn problem(files: &Files) -> String {
    let problem = files.view().problem;
    problem.map_or_else(String::new, |problem| problem.to_string())
}

/// Runs a command in the shell and waits until it is done.
async fn run(session: &Session, command: &str) {
    // A number of its own, so that the end of an earlier one does not count.
    static COUNT: AtomicUsize = AtomicUsize::new(1000);
    let number = COUNT.fetch_add(1, Ordering::Relaxed);
    let end = format!("done-{number}");
    type_text(
        session,
        &format!("clear; {command}; echo done-$(({number}+0))\r"),
    );
    wait_within(session, LONG, "end of the command", |session| {
        screen(session).contains(&end) && at_prompt(session)
    })
    .await;
}

/// Whether a line on the screen is exactly this.
fn shows(session: &Session, line: &str) -> bool {
    screen(session).lines().any(|shown| shown == line)
}

/// What `sha256sum` says about a file on the server.
async fn remote_sum(session: &Session, file: &str) -> String {
    run(session, &format!("sha256sum {file} | cut -c1-64")).await;
    let text = screen(session);
    let sum = text
        .lines()
        .find(|line| line.len() == 64 && !line.contains(' '));
    sum.unwrap_or_else(|| panic!("no sum:\n{text}")).to_owned()
}

fn local_sum(file: &Path) -> String {
    // The test only has what the crate has, so the hash comes from the key code.
    let digest = ring::digest::digest(&ring::digest::SHA256, &fs::read(file).expect("a file"));
    digest
        .as_ref()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// Bytes without a pattern that could hide a mistake.
fn noise(length: usize) -> Vec<u8> {
    let mut state = 0x2545_f491_4f6c_dd1d_u64;
    let mut bytes = Vec::with_capacity(length + 8);
    while bytes.len() < length {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        bytes.extend_from_slice(&state.to_le_bytes());
    }
    bytes.truncate(length);
    bytes
}

/// Walking around, and changing things.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs Docker"]
async fn browsing() -> TestResult {
    let server = SshServer::start(SshServerOptions::default()).await?;
    let (manager, id) = shell(&server).await?;
    let session = get(&manager, &id);
    let files = session.files();
    run(
        session,
        "mkdir -p full/x; touch 'a b' $'bad\\xff' $'new\\nline' é.txt; ln -s full link; mkfifo pipe",
    )
    .await;

    files.open();
    let view = settle(files).await;
    assert!(matches!(view.state, FilesState::Open), "{view:?}");
    let folder = view.folder.unwrap();
    assert_eq!(folder.path, path(HOME));
    let found = names(files);
    for name in [
        "full",
        "a b",
        "bad\\xff",
        "new\\u{a}line",
        "é.txt",
        "link",
        "pipe",
    ] {
        assert!(found.contains(&name.to_owned()), "{name}: {found:?}");
    }
    let kind = |name: &str| {
        let entry = folder
            .entries
            .iter()
            .find(|entry| entry.name.to_string() == name);
        entry.map(|entry| entry.kind)
    };
    assert_eq!(kind("full"), Some(EntryKind::Folder));
    assert_eq!(kind("link"), Some(EntryKind::Link));
    assert_eq!(kind("pipe"), Some(EntryKind::Other));

    files.go_to_typed("full/../link");
    settle(files).await;
    assert_eq!(files.view().folder.unwrap().path, path("/home/cairn/full"));
    files.go_to_typed("/root");
    settle(files).await;
    assert_eq!(problem(files), "the server denies access to /root");
    files.go_to_typed("~");
    settle(files).await;

    // Nothing is replaced, and only what is empty goes.
    files.make_folder(&path(HOME), "full");
    settle(files).await;
    assert_eq!(problem(files), "/home/cairn/full exists already");
    files.rename(&path("/home/cairn/a b"), "é.txt");
    settle(files).await;
    assert_eq!(problem(files), "/home/cairn/é.txt exists already");
    files.delete(vec![path("/home/cairn/full")]);
    settle(files).await;
    assert!(problem(files).starts_with("cannot delete /home/cairn/full"));

    // Also names that are not text.
    let folder = files.view().folder.unwrap();
    let odd = folder.entries.iter().filter(|entry| {
        let name = entry.name.to_string();
        name.contains('\\') || name == "link"
    });
    files.delete(odd.map(|entry| folder.path.join(&entry.name)).collect());
    settle(files).await;
    assert_eq!(problem(files), "");
    files.rename(&path("/home/cairn/a b"), "c d");
    settle(files).await;
    assert_eq!(names(files), ["full", "c d", "pipe", "é.txt"]);
    run(session, "ls full").await;
    assert!(shows(session, "x"), "only the link was deleted");
    Ok(())
}

/// Files of different sizes, with a checksum on both sides.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs Docker"]
async fn copying_files() -> TestResult {
    let server = SshServer::start(SshServerOptions::default()).await?;
    let (manager, id) = shell(&server).await?;
    let session = get(&manager, &id);
    let files = session.files();
    files.open();
    settle(files).await;
    let here = tempdir()?;
    let back = tempdir()?;

    for (name, length) in [
        ("zero", 0),
        ("one", 1),
        ("été 1", 40_000),
        ("big", 300 << 20),
    ] {
        let source = here.path().join(name);
        fs::write(&source, noise(length))?;
        let started = Instant::now();
        files.upload(vec![source.clone()], &path(HOME));
        done(files).await;
        let up = started.elapsed();
        let sum = local_sum(&source);
        assert_eq!(
            remote_sum(session, &format!("'{name}'")).await,
            sum,
            "{name}"
        );

        let started = Instant::now();
        let remote = path(&format!("{HOME}/{name}"));
        files.download(vec![remote], back.path());
        done(files).await;
        let down = started.elapsed();
        assert_eq!(local_sum(&back.path().join(name)), sum, "{name}");
        println!("{name}: up {up:?}, down {down:?}");
    }
    run(session, "ls -A | grep -c part").await;
    assert!(
        screen(session).lines().any(|line| line == "0"),
        "{}",
        screen(session)
    );

    // Replacing keeps the rights of the old file.
    run(session, "chmod 640 one").await;
    files.upload(vec![here.path().join("one")], &path(HOME));
    let asking = |transfer: &Transfer| matches!(transfer.state, TransferState::Asking(_));
    let asked = wait_transfer(files, "question", asking).await;
    let TransferState::Asking(question) = &asked.state else {
        unreachable!()
    };
    assert!(matches!(&**question, Question::Exists { .. }));
    files.answer(asked.id, question, Answer::Replace { for_all: false });
    done(files).await;
    run(session, "stat -c %a one").await;
    assert!(shows(session, "640"), "{}", screen(session));

    // No permission, and no room.
    files.upload(vec![here.path().join("one")], &path("/etc"));
    let refused = over(files).await;
    let TransferState::Failed(error) = refused.state else {
        panic!("{refused:?}");
    };
    assert!(
        error
            .to_string()
            .starts_with("the server denies access to /etc/")
    );
    Ok(())
}

/// Uploads `source` over a file that is there, and returns the transfer.
async fn replace(files: &Files, source: &Path, folder: &str) -> Transfer {
    files.upload(vec![source.to_owned()], &path(folder));
    let asking = |transfer: &Transfer| matches!(transfer.state, TransferState::Asking(_));
    let asked = wait_transfer(files, "question", asking).await;
    let TransferState::Asking(question) = &asked.state else {
        unreachable!()
    };
    files.answer(asked.id, question, Answer::Replace { for_all: false });
    let transfer = over(files).await;
    assert!(
        matches!(transfer.state, TransferState::Done),
        "{transfer:?}"
    );
    transfer
}

/// A replaced file still belongs to the same user and group, or the user hears it.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs Docker"]
async fn replacing_keeps_the_owner() -> TestResult {
    let key_file = keys::ed25519()?;
    let server = SshServer::start(SshServerOptions {
        authorized_keys: key_file.public.clone(),
        root_login: true,
        ..SshServerOptions::default()
    })
    .await?;
    let here = tempdir()?;
    let source = here.path().join("page");
    fs::write(&source, "new\n")?;

    let mut manager = manager()?;
    let credentials = key(&key_file.path, None);
    let request = ConnectRequest::new(&server.host, server.port, "root", credentials)?;
    let root_id = open_request(&mut manager, request)?;
    let root = get(&manager, &root_id);
    accept_key(root, &server).await;
    wait_for(root, "prompt of root", |session| {
        screen(session).ends_with('#')
    })
    .await;
    // The helpers wait for the prompt of a user.
    type_text(root, "PS1='root$ '\r");
    let make = "mkdir -p /srv/web && cd /srv/web && echo old > page && chmod 640 page";
    run(root, &format!("{make} && chown www-data:www-data page")).await;
    root.files().open();
    settle(root.files()).await;
    let transfer = replace(root.files(), &source, "/srv/web").await;
    assert!(transfer.notes.is_empty(), "{:?}", transfer.notes);
    run(root, "stat -c %U:%G:%a page; cat page").await;
    assert!(shows(root, "www-data:www-data:640"), "{}", screen(root));
    assert!(shows(root, "new"), "{}", screen(root));

    // Others may not give a file away, but to a group of their own.
    run(root, "chown www-data:sudo page && chown cairn .").await;
    let id = open(&mut manager, &server, password(&server))?;
    let session = get(&manager, &id);
    log_in(session, &server).await;
    session.files().open();
    settle(session.files()).await;
    let transfer = replace(session.files(), &source, "/srv/web").await;
    let note = "/srv/web/page now belongs to you, because";
    assert!(transfer.notes[0].to_string().starts_with(note));
    run(session, "stat -c %U:%G:%a /srv/web/page").await;
    assert!(shows(session, "cairn:sudo:640"), "{}", screen(session));

    // The group of the user gets nothing that was meant for the old one.
    let root = get(&manager, &root_id);
    run(root, "chown www-data:www-data page").await;
    let session = get(&manager, &id);
    let transfer = replace(session.files(), &source, "/srv/web").await;
    assert_eq!(transfer.notes.len(), 1);
    run(session, "stat -c %U:%G:%a /srv/web/page").await;
    assert!(shows(session, "cairn:cairn:600"), "{}", screen(session));

    // Only the group is another one.
    let root = get(&manager, &root_id);
    run(root, "chown cairn:www-data page && chmod 664 page").await;
    let session = get(&manager, &id);
    let transfer = replace(session.files(), &source, "/srv/web").await;
    let note = "/srv/web/page has another group now, because";
    assert!(transfer.notes[0].to_string().starts_with(note));
    run(session, "stat -c %U:%G:%a /srv/web/page").await;
    assert!(shows(session, "cairn:cairn:644"), "{}", screen(session));
    Ok(())
}

/// Folders in both directions, and the shell ends meanwhile.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs Docker"]
async fn folders_outlive_the_shell() -> TestResult {
    let server = SshServer::start(SshServerOptions::default()).await?;
    let (manager, id) = shell(&server).await?;
    let session = get(&manager, &id);
    let files = session.files();
    files.open();
    settle(files).await;
    let here = tempdir()?;
    let top = here.path().join("top");
    for folder in 0..20 {
        let folder = top.join(format!("folder {folder}"));
        fs::create_dir_all(&folder)?;
        for file in 0..20 {
            fs::write(folder.join(format!("{file}.bin")), noise(file * 5_000))?;
        }
    }

    files.upload(vec![top.clone()], &path(HOME));
    wait_transfer(files, "start", |transfer| transfer.files_done > 3).await;
    type_text(session, "exit 3\r");
    wait_for(session, "end of the shell", |session| {
        matches!(
            session.state(),
            SessionState::Finishing {
                status: Some(3),
                ..
            }
        )
    })
    .await;
    // Asked for after the shell has ended.
    let back = tempdir()?;
    files.download(vec![path("/home/cairn/top")], back.path());
    assert_eq!(files.active_transfers(), 2);

    let reason = wait_closed(session, LONG).await;
    assert!(
        matches!(
            reason,
            CloseReason::Exited {
                status: Some(3),
                ..
            }
        ),
        "{reason:?}"
    );
    for transfer in files.transfers() {
        assert!(
            matches!(transfer.state, TransferState::Done),
            "{transfer:?}"
        );
        assert_eq!(transfer.files_done, 400);
    }
    for folder in 0..20 {
        for file in 0..20 {
            let copied = fs::read(back.path().join(format!("top/folder {folder}/{file}.bin")))?;
            assert!(copied == noise(file * 5_000), "{folder} {file}");
        }
    }
    assert!(matches!(files.view().state, FilesState::Closed));
    Ok(())
}

/// Closing the tab or the app removes what is not complete.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs Docker"]
async fn leaving_during_a_transfer() -> TestResult {
    let server = SshServer::start(SshServerOptions::default()).await?;
    let here = tempdir()?;
    let source = here.path().join("big");
    fs::write(&source, noise(300 << 20))?;
    let (watcher, watching) = shell(&server).await?;
    let watching = get(&watcher, &watching);

    for closes_app in [false, true] {
        let (mut manager, id) = shell(&server).await?;
        let files = get(&manager, &id).files();
        files.open();
        settle(files).await;
        files.upload(vec![source.clone()], &path(HOME));
        wait_transfer(files, "start", |transfer| transfer.bytes_done > 1 << 20).await;
        run(watching, "ls -A | grep -c part").await;
        assert!(screen(watching).lines().any(|line| line == "1"));

        if closes_app {
            drop(manager);
        } else {
            manager.remove(&id);
            sleep(Duration::from_secs(1)).await;
        }
        run(watching, "ls -A | grep -c -e part -e big").await;
        let text = screen(watching);
        assert!(
            text.lines().any(|line| line == "0"),
            "{closes_app}:\n{text}"
        );
    }
    Ok(())
}

/// Typing stays quick while a large file is copied.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs Docker"]
async fn typing_during_a_transfer() -> TestResult {
    let server = SshServer::start(SshServerOptions::default()).await?;
    let (manager, id) = shell(&server).await?;
    let session = get(&manager, &id);
    let files = session.files();
    files.open();
    settle(files).await;
    let here = tempdir()?;
    let source = here.path().join("big");
    fs::write(&source, noise(512 << 20))?;
    let back = tempdir()?;

    for upload in [true, false] {
        if upload {
            files.upload(vec![source.clone()], &path(HOME));
        } else {
            files.download(vec![path("/home/cairn/big")], back.path());
        }
        wait_transfer(files, "start", |transfer| transfer.bytes_done > 1 << 20).await;
        type_text(session, "clear\r");
        wait_for(session, "prompt", |session| {
            screen(session).lines().count() == 1
        })
        .await;
        let mut times = Vec::new();
        for count in 1..=20 {
            let asked = Instant::now();
            type_text(session, "x");
            let typed = "x".repeat(count);
            while !screen(session).ends_with(&format!("$ {typed}")) {
                assert!(asked.elapsed() < DEADLINE, "{}", screen(session));
                tokio::task::yield_now().await;
            }
            times.push(asked.elapsed());
        }
        type_text(session, "\x15");
        let is_running = files.active_transfers() == 1;
        times.sort();
        println!(
            "upload {upload}: echo median {:?}, max {:?}, still copying: {is_running}",
            times[10], times[19]
        );
        assert!(times[10] < ECHO, "{times:?}");
        done(files).await;
    }
    // Keeps the compiler from dropping it early.
    drop(Arc::new(manager));
    Ok(())
}

/// Passes on what comes in, at `speed` bytes for each second.
async fn trickle(mut from: OwnedReadHalf, mut to: OwnedWriteHalf, speed: f64) {
    let mut buffer = [0; 4096];
    let mut free_at = Instant::now();
    while let Ok(length @ 1..) = from.read(&mut buffer).await {
        let time = Duration::from_secs_f64(length as f64 / speed);
        free_at = free_at.max(Instant::now()) + time;
        sleep_until(free_at).await;
        if to.write_all(&buffer[..length]).await.is_err() {
            break;
        }
    }
}

/// A line to `port` with `speed` in each direction. Returns its own port.
async fn slow_line(port: u16, speed: f64) -> TestResult<u16> {
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let own = listener.local_addr()?.port();
    tokio::spawn(async move {
        while let Ok((near, _)) = listener.accept().await {
            let Ok(far) = TcpStream::connect(("127.0.0.1", port)).await else {
                break;
            };
            let _ = (near.set_nodelay(true), far.set_nodelay(true));
            let ((near_read, near_write), (far_read, far_write)) =
                (near.into_split(), far.into_split());
            tokio::spawn(trickle(near_read, far_write, speed));
            tokio::spawn(trickle(far_read, near_write, speed));
        }
    });
    Ok(own)
}

/// On a slow line the shell can still be used, and the line is used well.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs Docker"]
async fn typing_on_a_slow_line() -> TestResult {
    const SPEED: f64 = 1e6;
    let server = SshServer::start(SshServerOptions::default()).await?;
    let port = slow_line(server.port, SPEED).await?;
    let here = tempdir()?;
    let source = here.path().join("big");
    fs::write(&source, noise(30 << 20))?;

    for upload in [true, false] {
        let mut manager = manager()?;
        let request = ConnectRequest::new("127.0.0.1", port, USER, password(&server))?;
        let id = open_request(&mut manager, request)?;
        let session = get(&manager, &id);
        log_in(session, &server).await;
        let files = session.files();
        files.open();
        settle(files).await;
        if upload {
            files.upload(vec![source.clone()], &path(HOME));
        } else {
            run(session, "head -c 30000000 /dev/urandom > random").await;
            files.download(vec![path("/home/cairn/random")], here.path());
        }
        // Long enough to find the speed of the line.
        sleep(Duration::from_secs(5)).await;
        type_text(session, "clear\r");
        wait_for(session, "prompt", |session| {
            screen(session).lines().count() == 1
        })
        .await;
        let mut times = Vec::new();
        for count in 1..=12 {
            let asked = Instant::now();
            type_text(session, "x");
            let typed = format!("$ {}", "x".repeat(count));
            wait_for(session, "echo", |session| screen(session).ends_with(&typed)).await;
            times.push(asked.elapsed());
        }
        let transfer = files.transfers().pop().ok_or("no transfer")?;
        assert_eq!(files.active_transfers(), 1);
        times.sort();
        let speed = transfer.speed.ok_or("no speed")?;
        println!(
            "upload {upload}: echo {:?} to {:?}, {speed} B/s",
            times[0], times[11]
        );
        assert!(times[6] < ECHO, "{times:?}");
        assert!(speed as f64 > SPEED * 0.6, "{speed}");
        files.cancel(transfer.id);
        over(files).await;
    }
    Ok(())
}
