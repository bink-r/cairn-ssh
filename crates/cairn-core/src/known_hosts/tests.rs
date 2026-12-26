use std::fs;
use std::process::Command;
use std::sync::Arc;
use std::thread;

use russh::keys::key::safe_rng;
use russh::keys::{EcdsaCurve, PrivateKey};
use tempfile::TempDir;

use super::*;

fn key_of(algorithm: Algorithm) -> HostKey {
    let private = PrivateKey::random(&mut safe_rng(), algorithm).unwrap();
    HostKey::from(private.public_key())
}

fn key() -> HostKey {
    key_of(Algorithm::Ed25519)
}

fn text(key: &HostKey) -> String {
    key.to_openssh().unwrap()
}

/// Cairn's file and the one of OpenSSH, in a directory of their own.
struct Files {
    dir: TempDir,
    known: KnownHosts,
}

impl Files {
    fn new(own: &str, openssh: &str) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let (own_path, openssh_path) = (dir.path().join("own"), dir.path().join("openssh"));
        fs::write(&own_path, own).unwrap();
        fs::write(&openssh_path, openssh).unwrap();
        Self {
            known: KnownHosts::new(own_path, Some(openssh_path)),
            dir,
        }
    }

    fn check(&self, host: &str, port: u16, key: &HostKey) -> Check {
        self.known.check(host, port, key).unwrap()
    }

    fn doubt(&self, host: &str, port: u16, key: &HostKey) -> Doubt {
        match self.check(host, port, key) {
            Check::Ask(doubt) => doubt,
            other => panic!("expected a question, got {other:?}"),
        }
    }

    fn save(&self, host: &str, port: u16, key: &HostKey) -> Result<(), KnownHostsError> {
        let doubt = self.doubt(host, port, key);
        self.known.save(host, port, key, &doubt)
    }

    fn own(&self) -> String {
        fs::read_to_string(self.known.path()).unwrap()
    }

    /// Everything in the directory apart from the lock.
    fn names(&self) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(self.dir.path())
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .filter(|name| name != "own.lock")
            .collect();
        names.sort();
        names
    }
}

/// `names` hashed the way `ssh-keygen -H` does it, with a fixed salt.
fn hashed(name: &str) -> String {
    use russh::keys::ssh_key::known_hosts::HostPatterns;
    let salt = b"0123456789abcdefghij".to_vec();
    let key = ring::hmac::Key::new(ring::hmac::HMAC_SHA1_FOR_LEGACY_USE_ONLY, &salt);
    let hash = ring::hmac::sign(&key, name.as_bytes())
        .as_ref()
        .try_into()
        .unwrap();
    HostPatterns::HashedName { salt, hash }.to_string()
}

#[test]
fn names_decide_which_lines_count() {
    let hash = hashed("example.org");
    let hash_port = hashed("[example.org]:2222");
    // (names in the file, host, port, whether they match)
    let cases = [
        ("example.org", "example.org", 22, true),
        ("example.org", "EXAMPLE.org", 22, true),
        ("Example.ORG", "example.org", 22, true),
        ("example.org", "example.org", 2222, false),
        ("example.org", "www.example.org", 22, false),
        ("example.org", "example.org.evil.test", 22, false),
        ("[example.org]:2222", "example.org", 2222, true),
        ("[example.org]:2222", "example.org", 22, false),
        ("[example.org]:2222", "example.org", 2223, false),
        ("a.test,example.org,b.test", "example.org", 22, true),
        ("192.0.2.1", "192.0.2.1", 22, true),
        ("192.0.2.1", "192.0.2.10", 22, false),
        ("::1", "::1", 22, true),
        ("[::1]:2222", "::1", 2222, true),
        ("2001:DB8::1", "2001:db8::1", 22, true),
        ("*.example.org", "www.example.org", 22, true),
        ("*.example.org", "a.b.example.org", 22, true),
        ("*.example.org", "example.org", 22, false),
        ("*", "example.org", 22, true),
        ("*", "example.org", 2222, true),
        ("[*.example.org]:2222", "www.example.org", 2222, true),
        ("web?.example.org", "web1.example.org", 22, true),
        ("web?.example.org", "web12.example.org", 22, false),
        ("web?.example.org", "web.example.org", 22, false),
        ("*a*b*c", "xxaxxbxxabc", 22, true),
        ("*a*b*c", "xxaxxbxxabd", 22, false),
        ("*.org,!example.org", "example.org", 22, false),
        ("!example.org,*.org", "example.org", 22, false),
        ("*.org,!example.org", "other.org", 22, true),
        ("!*.org", "example.com", 22, false),
        (hash.as_str(), "example.org", 22, true),
        (hash.as_str(), "Example.Org", 22, true),
        (hash.as_str(), "example.org", 2222, false),
        (hash_port.as_str(), "example.org", 2222, true),
        (hash_port.as_str(), "example.org", 22, false),
    ];
    let key = key();
    for (names, host, port, matches) in cases {
        for (own, openssh) in [(true, false), (false, true)] {
            let line = format!("{names} {}\n", text(&key));
            let content = |present| if present { line.as_str() } else { "" };
            let files = Files::new(content(own), content(openssh));
            let expected = if matches {
                Check::Known
            } else {
                Check::Ask(Doubt::default())
            };
            assert_eq!(
                files.check(host, port, &key),
                expected,
                "{names} {host} {port} own={own}"
            );
        }
    }
}

#[test]
fn a_different_key_is_a_change_also_of_another_type() {
    let presented = key();
    let ecdsa = key_of(Algorithm::Ecdsa {
        curve: EcdsaCurve::NistP256,
    });
    for saved in [key(), ecdsa] {
        for own in [true, false] {
            let line = format!("# comment\n\nhost {}\n", text(&saved));
            let files = if own {
                Files::new(&line, "")
            } else {
                Files::new("", &line)
            };
            let doubt = files.doubt("host", 22, &presented);
            assert!(doubt.is_change());
            assert!(doubt.is_replaceable());
            let [found] = doubt.saved() else {
                panic!("{doubt:?}");
            };
            assert_eq!(found.key(), &saved);
            assert_eq!(found.line(), 3);
            assert_eq!(found.path().ends_with("own"), own);
        }
    }
}

#[test]
fn one_of_several_keys_is_enough() {
    let (first, second) = (key(), key());
    let content = format!("host {}\nhost {}\n", text(&first), text(&second));
    let files = Files::new(&content, "");
    assert_eq!(files.check("host", 22, &first), Check::Known);
    assert_eq!(files.check("host", 22, &second), Check::Known);
    assert_eq!(files.doubt("host", 22, &key()).saved().len(), 2);
}

#[test]
fn cairns_file_goes_first() {
    let (own, openssh) = (key(), key());
    let files = Files::new(
        &format!("host {}\n", text(&own)),
        &format!("host {}\nother {}\n", text(&openssh), text(&openssh)),
    );
    assert_eq!(files.check("host", 22, &own), Check::Known);
    // What OpenSSH trusts does not count once Cairn has a key of its own.
    let doubt = files.doubt("host", 22, &openssh);
    assert_eq!(doubt.saved().len(), 1);
    assert_eq!(doubt.saved()[0].key(), &own);
    assert_eq!(files.check("other", 22, &openssh), Check::Known);
}

#[test]
fn a_revoked_key_is_refused_whatever_else_is_saved() {
    let key = key();
    let trusted = format!("host {}\n", text(&key));
    for names in ["host", "*", "h?st"] {
        let revoked = format!("@revoked {names} {}\n", text(&key));
        for (own, openssh, path, line) in [
            (format!("{trusted}{revoked}"), String::new(), "own", 2),
            (trusted.clone(), revoked.clone(), "openssh", 1),
            (String::new(), revoked.clone(), "openssh", 1),
        ] {
            let files = Files::new(&own, &openssh);
            assert_eq!(
                files.check("host", 22, &key),
                Check::Revoked {
                    path: files.dir.path().join(path),
                    line
                }
            );
        }
    }

    // Another key, or another server, is not affected.
    let revoked = format!("@revoked host {}\n", text(&key));
    let files = Files::new(&revoked, "");
    assert!(!files.doubt("host", 22, &self::key()).is_change());
    assert!(!files.doubt("other", 22, &key).is_change());
}

#[test]
fn a_certificate_authority_does_not_identify_a_server() {
    let key = key();
    let files = Files::new(&format!("@cert-authority * {}\n", text(&key)), "");
    assert!(!files.doubt("host", 22, &key).is_change());
}

#[test]
fn comments_and_loose_formatting_are_accepted() {
    let key = key();
    let content = format!("  # x\r\n\r\n \thost\t{}   me at home # 1\r\n", text(&key));
    let files = Files::new(&content, "");
    assert_eq!(files.check("host", 22, &key), Check::Known);

    // Text that is not UTF-8 can only be in a comment.
    let mut bytes = format!("host {} caf", text(&key)).into_bytes();
    bytes.extend_from_slice(b"\xe9\n");
    fs::write(files.known.path(), bytes).unwrap();
    assert_eq!(files.check("host", 22, &key), Check::Known);
}

#[test]
fn lines_without_sense_are_counted() {
    let key = key();
    let broken = "host\nhost ssh-ed25519\nhost ssh-ed25519 AAAA\n@strange host x y\n";
    let files = Files::new(&format!("{broken}good {}\n", text(&key)), "nonsense\n");
    assert_eq!(files.check("good", 22, &key), Check::Known);
    assert_eq!(
        files.doubt("host", 22, &key).gaps(),
        [
            Gap::Lines {
                path: files.dir.path().join("own"),
                count: 4
            },
            Gap::Lines {
                path: files.dir.path().join("openssh"),
                count: 1
            }
        ]
    );
}

#[test]
fn missing_files_are_empty_and_unreadable_ones_are_not() {
    let dir = tempfile::tempdir().unwrap();
    let (missing, unreadable) = (dir.path().join("missing"), dir.path().join("directory"));
    fs::create_dir(&unreadable).unwrap();
    let key = key();

    let known = KnownHosts::new(&missing, Some(missing.clone()));
    assert_eq!(
        known.check("host", 22, &key).unwrap(),
        Check::Ask(Doubt::default())
    );
    assert!(!missing.exists());

    let known = KnownHosts::new(&missing, Some(unreadable.clone()));
    match known.check("host", 22, &key).unwrap() {
        Check::Ask(doubt) => {
            assert!(matches!(doubt.gaps(), [Gap::File { path, .. }] if *path == unreadable));
        }
        other => panic!("{other:?}"),
    }

    let known = KnownHosts::new(&unreadable, None);
    assert!(matches!(
        known.check("host", 22, &key),
        Err(KnownHostsError::Read { .. })
    ));
    assert!(matches!(
        known.key_types("host", 22),
        Err(KnownHostsError::Read { .. })
    ));
}

#[test]
fn a_file_that_is_too_large_is_an_error() {
    let files = Files::new("", "");
    fs::write(files.known.path(), vec![b'\n'; 16 * 1024 * 1024 + 1]).unwrap();
    assert!(matches!(
        files.known.check("host", 22, &key()),
        Err(KnownHostsError::Read { .. })
    ));
}

#[test]
fn key_types_come_from_the_file_that_decides() {
    let ecdsa = Algorithm::Ecdsa {
        curve: EcdsaCurve::NistP256,
    };
    let files = Files::new(
        &format!("own {}\n", text(&key_of(ecdsa.clone()))),
        &format!("own {0}\nopenssh {0}\n@revoked revoked {0}\n", text(&key())),
    );
    let types = |host| files.known.key_types(host, 22).unwrap();
    assert_eq!(types("own"), [ecdsa]);
    assert_eq!(types("openssh"), [Algorithm::Ed25519]);
    assert_eq!(types("revoked"), []);
    assert_eq!(types("unknown"), []);
}

#[test]
fn saving_makes_a_server_known() {
    for (host, port, name) in [
        ("Example.org", 22, "example.org"),
        ("example.org", 2222, "[example.org]:2222"),
        ("::1", 22, "::1"),
        ("fe80::1%eth0", 2222, "[fe80::1%eth0]:2222"),
    ] {
        let files = Files::new("", "");
        let key = key();
        files.save(host, port, &key).unwrap();
        assert_eq!(files.own(), format!("{name} {}\n", text(&key)));
        assert_eq!(files.check(host, port, &key), Check::Known);
        assert!(files.doubt(host, port + 1, &key).saved().is_empty());
        assert_eq!(files.names(), ["openssh", "own"]);
    }
}

#[test]
fn saving_creates_the_file_and_its_directory() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("a").join("b").join("known_hosts");
    let known = KnownHosts::new(&path, None);
    let key = key();
    known.save("host", 22, &key, &Doubt::default()).unwrap();
    assert_eq!(known.check("host", 22, &key).unwrap(), Check::Known);
}

#[test]
fn everything_else_stays_byte_for_byte() {
    let (old, other, new) = (text(&key()), text(&key()), key());
    let hash = hashed("host");
    let before = format!(
        "# my servers\r\n\n  nonsense \u{e9}\n@revoked host {other}\n@cert-authority host {other}\n\
         host {old}\nHOST {old} old comment\n{hash} {old}\n\t a,host,*.b,!c\t{old}  kept  \r\n\
         host,!c {old}\n[host]:2222 {old}\nother {old}"
    );
    let after = format!(
        "# my servers\r\n\n  nonsense \u{e9}\n@revoked host {other}\n@cert-authority host {other}\n\
         \t a,*.b,!c\t{old}  kept  \r\n[host]:2222 {old}\nother {old}\nhost {}\n",
        text(&new)
    );
    let files = Files::new(&before, "");
    files.save("host", 22, &new).unwrap();
    assert_eq!(files.own(), after);
}

#[test]
fn windows_line_endings_are_kept() {
    let (old, new) = (key(), key());
    let files = Files::new(&format!("other {}\r\n", text(&old)), "");
    files.save("host", 22, &new).unwrap();
    assert_eq!(
        files.own(),
        format!("other {}\r\nhost {}\r\n", text(&old), text(&new))
    );
}

#[test]
fn a_key_changed_since_openssh_saved_it_goes_to_cairns_file() {
    let (old, new) = (key(), key());
    let openssh = format!("host {}\n", text(&old));
    let files = Files::new("", &openssh);
    files.save("host", 22, &new).unwrap();
    assert_eq!(files.check("host", 22, &new), Check::Known);
    assert_eq!(files.doubt("host", 22, &old).saved()[0].key(), &new);
    let untouched = fs::read_to_string(files.dir.path().join("openssh")).unwrap();
    assert_eq!(untouched, openssh);
}

#[test]
fn a_key_saved_for_a_pattern_is_not_replaced() {
    let (old, new) = (key(), key());
    for names in ["*.org", "a.org,*.org", "?.org"] {
        let content = format!("{names} {}\n", text(&old));
        let files = Files::new(&content, "");
        assert!(!files.doubt("a.org", 22, &new).is_replaceable());
        assert!(matches!(
            files.save("a.org", 22, &new),
            Err(KnownHostsError::Pattern { line: 1, .. })
        ));
        assert_eq!(files.own(), content);
    }
    // In the file of OpenSSH it is not in the way.
    let files = Files::new("", &format!("*.org {}\n", text(&old)));
    files.save("a.org", 22, &new).unwrap();
    assert_eq!(files.check("a.org", 22, &new), Check::Known);
    assert_eq!(files.check("b.org", 22, &old), Check::Known);
}

#[test]
fn nothing_is_saved_when_the_question_is_outdated() {
    let (first, second, new) = (key(), key(), key());
    let files = Files::new("", "");
    let asked = files.doubt("host", 22, &new);
    let changed = [
        format!("host {}\n", text(&first)),
        format!("@revoked host {}\n", text(&new)),
    ];
    for content in changed {
        fs::write(files.known.path(), &content).unwrap();
        assert!(matches!(
            files.known.save("host", 22, &new, &asked),
            Err(KnownHostsError::Outdated)
        ));
        assert_eq!(files.own(), content);
    }

    fs::write(files.known.path(), format!("host {}\n", text(&first))).unwrap();
    let asked = files.doubt("host", 22, &new);
    fs::write(files.known.path(), format!("host {}\n", text(&second))).unwrap();
    assert!(matches!(
        files.known.save("host", 22, &new, &asked),
        Err(KnownHostsError::Outdated)
    ));
}

#[test]
fn names_with_a_special_meaning_are_not_saved() {
    let key = key();
    for host in [
        "*", "a*", "?", "!a", "a,b", "#a", "|1|a|b", "@revoked", "a b", "",
    ] {
        let files = Files::new("", "");
        let result = files.known.save(host, 22, &key, &Doubt::default());
        assert!(matches!(result, Err(KnownHostsError::Name)), "{host:?}");
        assert_eq!(files.own(), "");
    }
    let files = Files::new("", "");
    let result = files.known.save("*", 2222, &key, &Doubt::default());
    assert!(matches!(result, Err(KnownHostsError::Name)));
}

#[test]
fn a_failed_write_leaves_the_file_alone() {
    let dir = tempfile::tempdir().unwrap();
    // A file where the directory should be.
    let blocker = dir.path().join("blocker");
    fs::write(&blocker, "x").unwrap();
    let known = KnownHosts::new(blocker.join("known_hosts"), None);
    let result = known.save("host", 22, &key(), &Doubt::default());
    assert!(
        matches!(
            result,
            Err(KnownHostsError::Write { .. } | KnownHostsError::Read { .. })
        ),
        "{result:?}"
    );
    assert_eq!(fs::read(&blocker).unwrap(), b"x");
}

#[test]
fn a_file_in_use_is_reported() {
    let files = Files::new("", "");
    let lock = File::create(files.dir.path().join("own.lock")).unwrap();
    lock.lock().unwrap();
    assert!(matches!(
        files.save("host", 22, &key()),
        Err(KnownHostsError::Busy { .. })
    ));
    drop(lock);
    files.save("host", 22, &key()).unwrap();
}

#[test]
fn writers_do_not_lose_each_others_keys() {
    let files = Arc::new(Files::new("", ""));
    let threads: Vec<_> = (0..8)
        .map(|index| {
            let files = Arc::clone(&files);
            thread::spawn(move || {
                let host = format!("host{index}");
                let key = key();
                // A slow disk can keep some of them waiting too long.
                while let Err(error) = files.save(&host, 22, &key) {
                    assert!(matches!(error, KnownHostsError::Busy { .. }), "{error:?}");
                }
                (host, key)
            })
        })
        .collect();
    for thread in threads {
        let (host, key) = thread.join().unwrap();
        assert_eq!(files.check(&host, 22, &key), Check::Known);
    }
    assert_eq!(files.own().lines().count(), 8);
}

/// `ssh-keygen -F` has to find the same lines as Cairn.
#[test]
fn openssh_finds_the_same_lines() {
    if Command::new("ssh-keygen").arg("-?").output().is_err() {
        eprintln!("skipped: ssh-keygen is not installed");
        return;
    }
    let key = text(&key());
    let names = [
        "example.org".to_owned(),
        "Example.ORG".to_owned(),
        "[example.org]:2222".to_owned(),
        "*.example.org".to_owned(),
        "*".to_owned(),
        "*.org,!example.org".to_owned(),
        "!www.example.org,*.example.org".to_owned(),
        "web?.example.org,192.0.2.*".to_owned(),
        "::1,[::1]:2222".to_owned(),
        hashed("example.org"),
        hashed("[example.org]:2222"),
    ];
    let mut content = String::from("# comment\n\n");
    for name in &names {
        content.push_str(&format!("{name} {key}\n"));
    }
    content.push_str(&format!(
        "@revoked *.org {key}\n@cert-authority *.org {key}\n"
    ));
    let files = Files::new(&content, "");
    let source = files.known.read_own().unwrap();
    let mut found = 0;

    for (host, port) in [
        ("example.org", 22),
        ("EXAMPLE.org", 22),
        ("example.org", 2222),
        ("www.example.org", 22),
        ("web1.example.org", 22),
        ("web12.example.org", 2222),
        ("192.0.2.7", 22),
        ("::1", 22),
        ("::1", 2222),
        ("unknown.test", 22),
    ] {
        let name = LookupName::new(host, port);
        let output = Command::new("ssh-keygen")
            .args(["-F", name.as_str(), "-f"])
            .arg(files.known.path())
            .output()
            .unwrap();
        let output = String::from_utf8_lossy(&output.stdout).into_owned();
        // "# Host example.org found: line 3", with "CA" or "REVOKED" after it.
        let theirs: Vec<usize> = output
            .lines()
            .filter_map(|line| {
                line.split_once(" found: line ")?
                    .1
                    .split(' ')
                    .next()?
                    .parse()
                    .ok()
            })
            .collect();
        let ours: Vec<usize> = source.matching(&name).map(|found| found.line).collect();
        assert_eq!(ours, theirs, "{name}\n{output}");
        found += theirs.len();
    }
    assert!(found > 20, "ssh-keygen found only {found} lines");
}

#[test]
fn entries_can_be_listed_and_removed() {
    let (first, second) = (key(), key());
    let hash = hashed("hidden.example");
    let content = format!(
        "# mine\r\nHost.example,[host.example]:2222 {}  note\nnonsense\n{hash} {}\n\
         @revoked *.org {}\n@cert-authority * {}",
        text(&first),
        text(&second),
        text(&first),
        text(&second)
    );
    let files = Files::new(&content, &format!("elsewhere {}\n", text(&first)));
    let entries = files.known.entries().unwrap();
    let shown: Vec<_> = entries
        .iter()
        .map(|entry| (entry.line(), entry.names(), entry.kind()))
        .collect();
    assert_eq!(
        shown,
        [
            (
                2,
                Some("Host.example,[host.example]:2222"),
                EntryKind::Trusted
            ),
            (4, None, EntryKind::Trusted),
            (5, Some("*.org"), EntryKind::Revoked),
            (6, Some("*"), EntryKind::Authority),
        ]
    );
    assert_eq!(entries[0].key(), &first);

    files.known.remove(&entries[1]).unwrap();
    let without = content.replace(&format!("{hash} {}\n", text(&second)), "");
    assert_eq!(files.own(), without);
    assert!(!files.doubt("hidden.example", 22, &second).is_change());

    // The lines below have moved, so the list has to be read again.
    assert!(matches!(
        files.known.remove(&entries[2]),
        Err(KnownHostsError::Outdated)
    ));
    // The same one a second time as well.
    assert!(matches!(
        files.known.remove(&entries[1]),
        Err(KnownHostsError::Outdated)
    ));
    assert_eq!(files.own(), without);

    for _ in 0..3 {
        let entries = files.known.entries().unwrap();
        files.known.remove(&entries[0]).unwrap();
    }
    assert_eq!(files.own(), "# mine\r\nnonsense\n");
    assert!(files.known.entries().unwrap().is_empty());
    assert_eq!(files.check("elsewhere", 22, &first), Check::Known);
}

#[test]
fn a_missing_file_has_no_entries_and_an_unreadable_one_is_an_error() {
    let dir = tempfile::tempdir().unwrap();
    let known = KnownHosts::new(dir.path().join("missing"), None);
    assert!(known.entries().unwrap().is_empty());
    let known = KnownHosts::new(dir.path(), None);
    assert!(matches!(known.entries(), Err(KnownHostsError::Read { .. })));
}
