//! SSH integration tests against a real OpenSSH server. They need Docker and run
//! with `scripts/check.ps1 -Integration`.

mod support;

use std::io::{BufRead, BufReader};
use std::net::TcpStream;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use cairn_core::keymap::Modifiers;
use cairn_core::session::{CloseReason, Session, SessionState, Trust};
use cairn_core::ssh::{ConnectError, Credentials};
use cairn_core::terminal::{
    CellPosition, MouseAction, MouseButton, MouseReporting, Scroll, TerminalSize, encode_mouse,
    encode_paste,
};
use support::keys;
use support::session::*;
use support::{Auth, HostKey, SshServer, SshServerOptions, TestResult, USER};

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs Docker"]
async fn server_sends_an_openssh_banner() -> TestResult {
    let server = SshServer::start(SshServerOptions::default()).await?;

    let stream = TcpStream::connect((server.host.as_str(), server.port))?;
    stream.set_read_timeout(Some(Duration::from_secs(10)))?;
    let mut banner = String::new();
    BufReader::new(stream).read_line(&mut banner)?;

    assert!(
        banner.starts_with("SSH-2.0-OpenSSH"),
        "unexpected banner: {banner:?}"
    );
    Ok(())
}

/// Cases 1, 5, 15, and 18: password login and what a shell does with it.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs Docker"]
async fn password_login() -> TestResult {
    let server = SshServer::start(SshServerOptions::default()).await?;
    let mut manager = manager()?;

    let wrong = open(
        &mut manager,
        &server,
        Credentials::Password("not-the-password".into()),
    )?;
    accept_key(get(&manager, &wrong), &server).await;
    let reason = wait_closed(get(&manager, &wrong), DEADLINE).await;
    let error = failure(SessionState::Closed(reason));
    assert!(
        matches!(*error, ConnectError::PasswordRejected),
        "{error:?}"
    );

    let first = open(&mut manager, &server, password(&server))?;
    let second = open(&mut manager, &server, password(&server))?;
    assert_ne!(first, second);
    assert_ne!(first.to_string(), second.to_string());
    let (first, second) = (get(&manager, &first), get(&manager, &second));
    log_in(first, &server).await;
    log_in(second, &server).await;
    server_log_accepts(&server, "password").await?;

    type_text(first, "ls /\r");
    wait_for(first, "listing of /", |session| {
        let text = screen(session);
        ["etc", "usr", "var"].iter().all(|name| text.contains(name)) && at_prompt(session)
    })
    .await;

    type_text(first, "echo one-$((40+1))\r");
    type_text(second, "echo two-$((40+2))\r");
    wait_screen(first, "one-41").await;
    wait_screen(second, "two-42").await;
    assert!(!screen(first).contains("two-"), "{}", screen(first));
    assert!(!screen(second).contains("one-"), "{}", screen(second));

    type_text(first, "exit 3\r");
    let reason = wait_closed(first, DEADLINE).await;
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
    assert!(screen(first).contains("one-41"), "{}", screen(first));
    assert!(matches!(second.state(), SessionState::Connected));
    Ok(())
}

async fn server_log_accepts(server: &SshServer, method: &str) -> TestResult {
    let line = format!("Accepted {method}");
    wait_log(server, &line, |log| log.contains(&line)).await?;
    Ok(())
}

/// Cases 2 and 5: the server asks for the password as a question.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs Docker"]
async fn keyboard_interactive_login() -> TestResult {
    let server = SshServer::start(SshServerOptions {
        auth: Auth::KeyboardInteractive,
        ..SshServerOptions::default()
    })
    .await?;

    let (manager_one, id) = shell(&server).await?;
    let session = get(&manager_one, &id);
    server_log_accepts(&server, "keyboard-interactive").await?;
    type_text(session, "echo asked-$((6*7))\r");
    wait_screen(session, "asked-42").await;

    let mut manager = manager()?;
    let wrong = open(
        &mut manager,
        &server,
        Credentials::Password("not-the-password".into()),
    )?;
    accept_key(get(&manager, &wrong), &server).await;
    let reason = wait_closed(get(&manager, &wrong), DEADLINE).await;
    let error = failure(SessionState::Closed(reason));
    assert!(
        matches!(*error, ConnectError::PasswordRejected),
        "{error:?}"
    );
    Ok(())
}

/// Case 3: every supported kind of key file.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs Docker"]
async fn key_login() -> TestResult {
    let ed25519 = keys::ed25519()?;
    let rsa = keys::rsa_3072()?;
    let encrypted = keys::encrypted_ed25519("open sesame")?;
    let server = SshServer::start(SshServerOptions {
        password_login: false,
        authorized_keys: [&ed25519, &rsa, &encrypted]
            .map(|key| key.public.as_str())
            .join("\n"),
        ..SshServerOptions::default()
    })
    .await?;

    let mut manager = manager()?;
    for (name, file, passphrase) in [
        ("ed25519", &ed25519, None),
        ("rsa", &rsa, None),
        ("encrypted", &encrypted, Some("open sesame")),
    ] {
        let id = open(&mut manager, &server, key(&file.path, passphrase))?;
        let session = get(&manager, &id);
        log_in(session, &server).await;
        wait_log(&server, &format!("the {name} key being accepted"), |log| {
            log.lines()
                .any(|line| line.contains("Accepted publickey") && line.contains(&file.fingerprint))
        })
        .await?;
        manager.remove(&id);
    }
    Ok(())
}

/// Case 6: logins that cannot work, and what the server gets to see of them.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs Docker"]
async fn unusable_logins() -> TestResult {
    let known = keys::ed25519()?;
    let unknown = keys::ed25519()?;
    let encrypted = keys::encrypted_ed25519("open sesame")?;
    let server = SshServer::start(SshServerOptions {
        password_login: false,
        authorized_keys: known.public.clone(),
        ..SshServerOptions::default()
    })
    .await?;
    let mut manager = manager()?;

    // These two come first: the server must not have been contacted at all.
    let id = open(&mut manager, &server, key(&encrypted.path, None))?;
    let error = wait_failed(get(&manager, &id)).await;
    assert!(
        matches!(*error, ConnectError::PassphraseRequired { .. }),
        "{error:?}"
    );
    let id = open(&mut manager, &server, key(&encrypted.path, Some("wrong")))?;
    let error = wait_failed(get(&manager, &id)).await;
    assert!(
        matches!(*error, ConnectError::WrongPassphrase { .. }),
        "{error:?}"
    );
    // A connection of our own shows up in the log, so an earlier one would too.
    let probe = TcpStream::connect((server.host.as_str(), server.port))?;
    let log = wait_log(&server, "the probe", |log| log.contains(CONNECTION)).await?;
    assert_eq!(log.matches(CONNECTION).count(), 1, "{log}");
    drop(probe);

    let id = open(
        &mut manager,
        &server,
        Credentials::Password("not-the-password".into()),
    )?;
    let session = get(&manager, &id);
    accept_key(session, &server).await;
    let error = failure(SessionState::Closed(wait_closed(session, DEADLINE).await));
    assert!(
        matches!(
            *error,
            ConnectError::MethodNotOffered {
                wanted: "password",
                ..
            }
        ),
        "{error:?}"
    );
    // The end of that connection is the last thing sshd logs about it.
    let log = wait_log(&server, "the end of the password session", |log| {
        log.lines()
            .any(|line| connection_ended(line) && line.contains(USER))
    })
    .await?;
    assert!(
        !log.contains("password") && !log.contains("keyboard-interactive"),
        "the server saw a password attempt:\n{log}"
    );

    let id = open(&mut manager, &server, key(&unknown.path, None))?;
    let session = get(&manager, &id);
    accept_key(session, &server).await;
    let error = failure(SessionState::Closed(wait_closed(session, DEADLINE).await));
    assert!(matches!(*error, ConnectError::KeyRejected), "{error:?}");
    Ok(())
}

/// Cases 7 and 8: nothing about the user is sent without an accepted host key.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs Docker"]
async fn host_key_decision() -> TestResult {
    let (rejecting, leaving, other) = tokio::try_join!(
        SshServer::start(SshServerOptions::default()),
        SshServer::start(SshServerOptions::default()),
        SshServer::start(SshServerOptions::default()),
    )?;
    let mut manager = manager()?;

    let id = open(&mut manager, &other, password(&other))?;
    let other_question = wait_question(get(&manager, &id)).await;
    manager.remove(&id);

    let id = open(&mut manager, &rejecting, password(&rejecting))?;
    let session = get(&manager, &id);
    let shown = wait_question(session).await;
    assert_ne!(shown.key(), other_question.key());
    session.accept_host_key(&other_question, Trust::Once);
    assert!(
        matches!(session.state(), SessionState::ConfirmHostKey(ref question) if *question == shown),
        "{:?}",
        session.state()
    );
    // Had the wrong key been taken as a yes, this would come too late and the
    // session would log in.
    session.reject_host_key();
    let error = failure(SessionState::Closed(wait_closed(session, DEADLINE).await));
    assert!(matches!(*error, ConnectError::HostKeyRejected), "{error:?}");
    assert_no_login(&rejecting).await?;

    let id = open(&mut manager, &leaving, password(&leaving))?;
    let session = get(&manager, &id);
    wait_question(session).await;
    session.disconnect();
    let reason = wait_closed(session, DEADLINE).await;
    assert!(matches!(reason, CloseReason::ByUser), "{reason:?}");
    assert_no_login(&leaving).await?;
    Ok(())
}

/// Case 4: RSA and ECDSA host keys are shown as what they are.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs Docker"]
async fn rsa_and_ecdsa_host_keys() -> TestResult {
    for (host_key, algorithm) in [
        (HostKey::Rsa, "ssh-rsa"),
        (HostKey::Ecdsa, "ecdsa-sha2-nistp256"),
    ] {
        let server = SshServer::start(SshServerOptions {
            host_key,
            ..SshServerOptions::default()
        })
        .await?;
        assert_eq!(server.host_key_type, algorithm);
        assert!(server.fingerprint.starts_with("SHA256:"));
        // Checks the shown type and fingerprint against the server's.
        shell(&server).await?;
    }
    Ok(())
}

/// Case 9: a server that can only sign with SHA-1.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs Docker"]
async fn sha1_only_server_is_refused() -> TestResult {
    let server = SshServer::start(SshServerOptions {
        host_key: HostKey::Rsa,
        host_key_algorithms: Some("ssh-rsa".to_owned()),
        ..SshServerOptions::default()
    })
    .await?;
    let mut manager = manager()?;
    let id = open(&mut manager, &server, password(&server))?;

    let error = wait_failed(get(&manager, &id)).await;

    assert!(
        matches!(
            *error,
            ConnectError::NoCommonAlgorithm {
                kind: "host key",
                ..
            }
        ),
        "{error:?}"
    );
    Ok(())
}

/// Case 10: the remote terminal has the size of the local one.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs Docker"]
async fn terminal_size_and_type() -> TestResult {
    let server = SshServer::start(SshServerOptions::default()).await?;
    let (manager_one, id) = shell(&server).await?;
    let session = get(&manager_one, &id);

    type_text(session, "echo a=$(stty size),$TERM.\r");
    wait_screen(session, "a=24 80,xterm-256color.").await;

    session.resize(TerminalSize::new(100, 30));
    // The new size and the typed line travel separately, so ask until it shows.
    wait_size(session, "b", "30 100").await;

    // Resized while the host key question is open, so before there is a shell.
    let mut manager = manager()?;
    let id = open(&mut manager, &server, password(&server))?;
    let session = get(&manager, &id);
    wait_question(session).await;
    session.resize(TerminalSize::new(132, 43));
    log_in(session, &server).await;
    type_text(session, "echo c=$(stty size).\r");
    wait_screen(session, "c=43 132.").await;
    Ok(())
}

/// Asks for the remote size until it is `size`.
async fn wait_size(session: &Session, marker: &str, size: &str) {
    let expected = format!("{marker}={size}.");
    let deadline = Instant::now() + DEADLINE;
    while !screen(session).contains(&expected) {
        assert!(
            Instant::now() < deadline,
            "no {expected:?}:\n{}",
            screen(session)
        );
        type_text(session, &format!("clear; echo {marker}=$(stty size).\r"));
        wait_for(session, "answer to stty", |session| {
            screen(session).starts_with(&format!("{marker}=")) && at_prompt(session)
        })
        .await;
    }
}

/// Cases 11 and 12: full-screen programs.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs Docker"]
async fn top_and_vim() -> TestResult {
    let server = SshServer::start(SshServerOptions::default()).await?;
    let (manager, id) = shell(&server).await?;
    let session = get(&manager, &id);

    // The long delay rules out a periodic redraw, so that the one after the
    // resize can only be the reaction to it.
    type_text(session, "top -d 1000\r");
    wait_for(session, "top", |session| {
        let text = screen(session);
        text.contains("load average") && text.lines().any(|line| line.ends_with(" top"))
    })
    .await;
    // Empties the local screen and history only, so that the resize cannot bring
    // old lines back. The server does not notice.
    session.terminal().advance(b"\x1b[H\x1b[2J\x1b[3J");
    assert!(!screen(session).contains("load average"));
    session.resize(TerminalSize::new(100, 30));
    wait_screen(session, "load average").await;
    type_text(session, "q");
    wait_for(session, "prompt after top", at_prompt).await;
    type_text(session, "echo back-$((6*7))\r");
    wait_screen(session, "back-42").await;

    type_text(session, "clear; vim /tmp/notes.txt\r");
    wait_for(session, "vim", |session| {
        session.terminal().input_modes().alternate_screen && screen(session).contains("notes.txt")
    })
    .await;
    type_text(session, "ifirst-é\rsecond-line");
    wait_screen(session, "second-line").await;
    type_text(session, "\x1b:wq\r");
    wait_for(session, "end of vim", |session| {
        !session.terminal().input_modes().alternate_screen && at_prompt(session)
    })
    .await;
    type_text(session, "clear; cat -n /tmp/notes.txt\r");
    wait_for(session, "the saved lines", |session| {
        let text = screen(session);
        text.contains("1  first-é") && text.contains("2  second-line")
    })
    .await;
    Ok(())
}

/// Letters outside ASCII show on the command line as they are typed, and are
/// deleted whole.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs Docker"]
async fn typing_accents_and_the_euro_sign() -> TestResult {
    let server = SshServer::start(SshServerOptions::default()).await?;
    let (manager, id) = shell(&server).await?;
    let session = get(&manager, &id);

    type_text(session, "echo é€日");
    wait_screen(session, "$ echo é€日").await;
    type_text(session, "\x7f\x7f-$((6*7))\r");
    wait_screen(session, "\né-42\n").await;
    Ok(())
}

/// A click moves the cursor of a program that asked for the mouse.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs Docker"]
async fn a_click_in_vim() -> TestResult {
    let server = SshServer::start(SshServerOptions::default()).await?;
    let (manager, id) = shell(&server).await?;
    let session = get(&manager, &id);
    let reporting = |session: &Session| session.terminal().input_modes().mouse;
    assert_eq!(reporting(session), MouseReporting::Off);

    type_text(
        session,
        "clear; printf 'one\\ntwo\\nthree\\n' >/tmp/click; \
         vim -u NONE -c 'set nocp mouse=a ttymouse=sgr' /tmp/click\r",
    );
    wait_for(session, "vim with the mouse", |session| {
        reporting(session) != MouseReporting::Off && screen(session).contains("three")
    })
    .await;

    // The second "e" of "three".
    let position = CellPosition { column: 4, row: 2 };
    let modes = session.terminal().input_modes();
    for action in [
        MouseAction::Press(MouseButton::Left),
        MouseAction::Release(MouseButton::Left),
    ] {
        let report = encode_mouse(action, position, Modifiers::default(), modes);
        session.send(report.ok_or("nothing to send")?);
    }
    type_text(session, "iX");
    wait_screen(session, "threXe").await;

    type_text(session, "\x1b:q!\r");
    wait_for(session, "end of vim", |session| {
        reporting(session) == MouseReporting::Off && at_prompt(session)
    })
    .await;
    Ok(())
}

/// A session that waits for an answer does not hold up another one.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs Docker"]
async fn a_question_holds_up_only_its_own_session() -> TestResult {
    let server = SshServer::start(SshServerOptions::default()).await?;
    let mut manager = manager()?;
    let waiting = open(&mut manager, &server, password(&server))?;
    wait_question(get(&manager, &waiting)).await;

    let other = open(&mut manager, &server, password(&server))?;
    log_in(get(&manager, &other), &server).await;
    type_text(get(&manager, &other), "echo other-$((6*7))\r");
    wait_screen(get(&manager, &other), "other-42").await;

    let session = get(&manager, &waiting);
    assert!(matches!(session.state(), SessionState::ConfirmHostKey(_)));
    log_in(session, &server).await;
    assert!(!screen(session).contains("other"));

    // Ending one leaves the other.
    manager.remove(&other);
    type_text(get(&manager, &waiting), "echo still-$((6*7))\r");
    wait_screen(get(&manager, &waiting), "still-42").await;
    Ok(())
}

/// A flood of output that nobody sees costs no drawing and no time elsewhere.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs Docker"]
async fn a_flood_in_a_hidden_session() -> TestResult {
    let server = SshServer::start(SshServerOptions::default()).await?;
    let calls = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&calls);
    let mut manager = manager_with_wake(Arc::new(move || {
        counter.fetch_add(1, Ordering::Relaxed);
    }))?;
    let hidden = open(&mut manager, &server, password(&server))?;
    log_in(get(&manager, &hidden), &server).await;
    let shown = open(&mut manager, &server, password(&server))?;
    log_in(get(&manager, &shown), &server).await;
    let (hidden, shown) = (get(&manager, &hidden), get(&manager, &shown));
    // Lets the last output of both shells arrive.
    tokio::time::sleep(Duration::from_millis(300)).await;

    hidden.set_shown(false);
    assert!(!hidden.has_unseen_output());
    calls.store(0, Ordering::Relaxed);
    type_text(hidden, "yes flood\r");
    let started = Instant::now();
    wait_for(hidden, "a second of flood", |session| {
        started.elapsed() > Duration::from_secs(1) && screen(session).contains("flood\nflood")
    })
    .await;
    assert_eq!(calls.load(Ordering::Relaxed), 1);
    assert!(hidden.has_unseen_output());
    assert!(!shown.has_unseen_output());

    for number in 0..5 {
        let asked = Instant::now();
        type_text(shown, &format!("echo at-$(({number}+100))\r"));
        wait_screen(shown, &format!("at-{}", number + 100)).await;
        let waited = asked.elapsed();
        assert!(waited < Duration::from_millis(500), "took {waited:?}");
    }

    hidden.set_shown(true);
    assert!(!hidden.has_unseen_output());
    calls.store(0, Ordering::Relaxed);
    wait_for(hidden, "calls again", |_| calls.load(Ordering::Relaxed) > 5).await;
    hidden.send(vec![0x03]);
    wait_for(hidden, "prompt after the flood", at_prompt).await;
    Ok(())
}

/// Case 13: Ctrl+C gets through, also while output floods in.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs Docker"]
async fn ctrl_c_interrupts() -> TestResult {
    let server = SshServer::start(SshServerOptions::default()).await?;
    let (manager, id) = shell(&server).await?;
    let session = get(&manager, &id);
    let interrupted = |session: &Session| screen(session).contains("^C") && at_prompt(session);

    type_text(session, "echo go-$((1+1)); sleep 1000\r");
    wait_screen(session, "go-2").await;
    session.send(vec![0x03]);
    wait_for(session, "prompt after sleep", interrupted).await;

    type_text(session, "clear; yes flood\r");
    wait_screen(session, "flood\nflood\nflood").await;
    // Let the flood run for a while first, so that output piles up.
    let flooding = Instant::now();
    let mut waits = Vec::new();
    while waits.len() < 50 || flooding.elapsed() < Duration::from_secs(1) {
        let asked = Instant::now();
        drop(session.terminal());
        waits.push(asked.elapsed());
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    waits.sort();
    let (median, longest) = (waits[waits.len() / 2], waits[waits.len() - 1]);
    println!("the terminal was locked for {median:?}, at most {longest:?}");
    // A busy computer can stop a thread for longer now and then.
    assert!(median < Duration::from_millis(50), "{waits:?}");
    session.send(vec![0x03]);
    let stopped = Instant::now();
    // What is on its way is still shown, and never more than the connection may hold. A
    // slow and busy computer needs a while for that.
    wait_within(
        session,
        Duration::from_secs(10),
        "prompt after the flood",
        interrupted,
    )
    .await;
    println!("the flood ended after {:?}", stopped.elapsed());
    Ok(())
}

/// A shell that is killed is told apart from one that ends.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs Docker"]
async fn a_killed_shell_is_reported() -> TestResult {
    let server = SshServer::start(SshServerOptions::default()).await?;
    let (manager, id) = shell(&server).await?;
    let session = get(&manager, &id);
    type_text(session, "kill -9 $$\r");
    let reason = wait_closed(session, DEADLINE).await;
    let CloseReason::Exited { was_killed, .. } = reason else {
        panic!("{reason:?}");
    };
    assert!(was_killed);
    Ok(())
}

/// Case 14: much input while much output arrives.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs Docker"]
async fn large_paste_while_output_arrives() -> TestResult {
    let server = SshServer::start(SshServerOptions::default()).await?;
    let (manager, id) = shell(&server).await?;
    let session = get(&manager, &id);

    // 2 MiB in lines that fit the line buffer of the remote terminal.
    let line = format!("{}\n", "x".repeat(63));
    let text = line.repeat(32 * 1024);
    // `wc` also shows that every byte arrived. The terminal echoes the input,
    // and `seq` prints at the same time.
    type_text(
        session,
        "clear; echo go-$((1+1)); read -r start; seq 100000 & wc -c; wait; echo end-$((2+3))\r",
    );
    wait_screen(session, "go-2").await;
    // Starts `seq` and `wc`. The shell is not reading lines itself any more, so
    // the text that follows goes to `wc`.
    type_text(session, "\r");
    let modes = session.terminal().input_modes();
    session.send(encode_paste(&text, modes));
    // Ctrl+D on an empty line ends the input.
    session.send(vec![0x04]);

    wait_screen(session, "end-5").await;
    assert_eq!(text.len(), 2 * 1024 * 1024);
    let mut count_shown = screen(session).contains("2097152");
    // Output of `seq` may have pushed the count into the history.
    for _ in 0..1000 {
        if count_shown {
            break;
        }
        session.terminal().scroll(Scroll::PageUp);
        count_shown = screen(session).contains("2097152");
    }
    assert!(count_shown, "wc did not report all bytes");
    Ok(())
}

/// Cases 16 and 17: how a connection ends.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs Docker"]
async fn connection_end() -> TestResult {
    let (leaving, dropping, stopping) = tokio::try_join!(
        SshServer::start(SshServerOptions::default()),
        SshServer::start(SshServerOptions::default()),
        SshServer::start(SshServerOptions::default()),
    )?;

    let (manager, id) = shell(&leaving).await?;
    let session = get(&manager, &id);
    session.disconnect();
    let reason = wait_closed(session, DEADLINE).await;
    assert!(matches!(reason, CloseReason::ByUser), "{reason:?}");
    wait_log(&leaving, "the goodbye", |log| {
        log.contains("Received disconnect from") && log.contains("Disconnected from user")
    })
    .await?;

    let (manager, _) = shell(&dropping).await?;
    assert!(!connection_ended(&dropping.log().await?));
    drop(manager);
    wait_log(&dropping, "the end of the connection", connection_ended).await?;

    let (manager, id) = shell(&stopping).await?;
    let session = get(&manager, &id);
    stopping.stop().await?;
    let reason = wait_closed(session, Duration::from_secs(15)).await;
    let CloseReason::Lost(error) = reason else {
        panic!("expected a lost connection, got {reason:?}");
    };
    assert!(matches!(*error, ConnectError::ClosedByServer), "{error:?}");
    assert_eq!(error.to_string(), "the server closed the connection");
    assert!(screen(session).ends_with('$'), "{}", screen(session));
    Ok(())
}
