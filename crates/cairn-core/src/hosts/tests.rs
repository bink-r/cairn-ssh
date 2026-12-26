use std::collections::HashSet;
use std::error::Error;
use std::fs;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::Duration;

use tempfile::TempDir;

use super::*;
use crate::files::FileLock;

const ID: &str = "3f9c2a7be04d5168";

/// Stands for a password that someone wrote into the file.
const MARKER: &str = "MARKER-hunter2";

fn store() -> (TempDir, HostStore) {
    let dir = tempfile::tempdir().unwrap();
    let store = HostStore::new(dir.path().join("hosts.toml"));
    (dir, store)
}

fn password(host: &str) -> HostDetails {
    HostDetails::new("", host, 22, "deploy", HostLogin::Password).unwrap()
}

fn key(name: &str, host: &str, port: u16, path: &str) -> HostDetails {
    let login = HostLogin::Key { path: path.into() };
    HostDetails::new(name, host, port, "me", login).unwrap()
}

/// A valid host table. The id is on line 3 of a file that starts with it.
fn entry() -> String {
    format!(
        "schema = 1\n[[hosts]]\nid = \"{ID}\"\nhost = \"example.org\"\n\
         user = \"me\"\nlogin = \"password\"\n"
    )
}

fn load_text(text: &[u8]) -> Result<Vec<HostProfile>, HostsError> {
    let (_dir, store) = store();
    fs::write(store.path(), text).unwrap();
    store.load()
}

fn invalid(text: &str) -> (Option<usize>, String) {
    match load_text(text.as_bytes()) {
        Err(HostsError::Invalid { line, reason, .. }) => (line, reason),
        other => panic!("{text:?} gave {other:?}"),
    }
}

/// Everything an error can print, including its sources.
fn printed(error: &HostsError) -> String {
    let mut text = format!("{error} {error:?} {error:#?}");
    let mut source = error.source();
    while let Some(next) = source {
        text.push_str(&format!(" {next} {next:?}"));
        source = next.source();
    }
    text
}

#[test]
fn a_missing_file_holds_no_hosts() {
    let (dir, store) = store();
    assert_eq!(store.path(), dir.path().join("hosts.toml"));
    assert!(store.load().unwrap().is_empty());
    assert!(!store.path().exists());
}

#[test]
fn round_trips_and_keeps_the_order() {
    let (_dir, store) = store();
    let all = [
        password("example.org"),
        password("[2001:db8::1]"),
        key("Wéb \"sérver\" 🚀 'x'", "::1", 2222, r"C:\Users\me\.ssh\id"),
        key("", "192.0.2.1", 65535, "/home/me/it's \"a\" key"),
        key("", "host", 1, "multi\nline"),
    ];
    let added: Vec<HostProfile> = all
        .iter()
        .map(|details| store.add(details.clone()).unwrap())
        .collect();
    assert_eq!(store.load().unwrap(), added);
    for (profile, details) in added.iter().zip(&all) {
        assert_eq!(profile.details(), details);
    }
}

#[test]
fn writes_the_documented_format() {
    let (_dir, store) = store();
    let profile = store.add(key("Web", "web.example.org", 22, "key")).unwrap();
    let id = profile.id();
    assert_eq!(
        fs::read_to_string(store.path()).unwrap(),
        format!(
            "schema = 1\n\n[[hosts]]\nid = \"{id}\"\nname = \"Web\"\n\
             host = \"web.example.org\"\nport = 22\nuser = \"me\"\n\
             login = \"key\"\nkey-file = \"key\"\n"
        )
    );
    store.remove(id).unwrap();
    assert_eq!(fs::read_to_string(store.path()).unwrap(), "schema = 1\n");
    assert!(store.load().unwrap().is_empty());
}

#[test]
fn reads_a_handwritten_file() {
    let text = format!(
        "\u{feff}# mine\r\nschema = 1\r\n[[hosts]]\r\nid = \"{ID}\"\r\n\
         name = \"  \"\r\nhost = \" [::1] \"\r\nuser = 'me'\r\nlogin = \"key\"\r\n\
         key-file = 'C:\\key'\r\n"
    );
    let hosts = load_text(text.as_bytes()).unwrap();
    let details = hosts[0].details();
    assert_eq!(hosts[0].id().to_string(), ID);
    assert_eq!(details.name(), None);
    assert_eq!(details.host(), "::1");
    assert_eq!(details.port(), 22);
    assert_eq!(details.key_file(), Some(Path::new(r"C:\key")));

    assert!(load_text(b"schema = 1\n").unwrap().is_empty());
    assert!(load_text(b"schema = 1\nhosts = []\n").unwrap().is_empty());
}

#[test]
fn update_keeps_id_and_place() {
    let (_dir, store) = store();
    let first = store.add(password("one")).unwrap();
    let second = store.add(password("two")).unwrap();
    let third = store.add(password("three")).unwrap();

    let changed = store.update(second.id(), password("new")).unwrap();
    assert_eq!(changed.id(), second.id());
    assert_eq!(changed.details().host(), "new");
    assert_eq!(store.load().unwrap(), [first, changed, third]);
}

#[test]
fn remove_and_update_of_a_host_that_is_gone() {
    let (_dir, store) = store();
    let gone = store.add(password("one")).unwrap();
    let kept = store.add(password("two")).unwrap();
    store.remove(gone.id()).unwrap();
    assert_eq!(store.load().unwrap(), std::slice::from_ref(&kept));

    let before = fs::read(store.path()).unwrap();
    store.remove(gone.id()).unwrap();
    assert!(matches!(
        store.update(gone.id(), password("x")),
        Err(HostsError::NotFound)
    ));
    assert_eq!(fs::read(store.path()).unwrap(), before);
}

#[test]
fn removing_without_a_file_does_not_make_one() {
    let (_dir, store) = store();
    store.remove(&HostId::random()).unwrap();
    assert!(!store.path().exists());
}

#[test]
fn names_the_line_of_every_problem() {
    let id_line = format!("id = \"{ID}\"\n");
    let cases: &[(&str, &str, Option<usize>, &str)] = &[
        // Missing fields point at the table.
        (&id_line, "", Some(2), "id is missing"),
        ("host = \"example.org\"\n", "", Some(2), "host is missing"),
        ("user = \"me\"\n", "", Some(2), "user is missing"),
        ("login = \"password\"\n", "", Some(2), "login is missing"),
        // Wrong types and values.
        (&id_line, "id = 1\n", Some(3), "16 lowercase"),
        (
            &id_line,
            "id = \"3F9C2A7BE04D5168\"\n",
            Some(3),
            "16 lowercase",
        ),
        (&id_line, "id = \"abc\"\n", Some(3), "16 lowercase"),
        ("\"example.org\"", "1", Some(4), "host must be a string"),
        ("example.org", "a b", Some(4), "usable host"),
        ("example.org", "[]", Some(4), "usable host"),
        ("\"me\"", "true", Some(5), "user must be a string"),
        ("\"me\"", "\" \"", Some(5), "usable user"),
        ("\"password\"", "1", Some(6), "login must be"),
        ("\"password\"", "\"agent\"", Some(6), "login must be"),
        ("\"password\"", "\"key\"", Some(2), "needs a key-file"),
        (
            "\"password\"",
            "\"key\"\nkey-file = \"\"",
            Some(7),
            "is empty",
        ),
        (
            "\"password\"",
            "\"key\"\nkey-file = 1",
            Some(7),
            "must be a string",
        ),
        (
            "\"password\"",
            "\"password\"\nkey-file = \"k\"",
            Some(7),
            "only allowed",
        ),
        (
            "\"password\"",
            "\"password\"\nname = 1",
            Some(7),
            "name must be",
        ),
        (
            "\"password\"",
            "\"password\"\nport = 0",
            Some(7),
            "from 1 to 65535",
        ),
        (
            "\"password\"",
            "\"password\"\nport = -1",
            Some(7),
            "from 1 to 65535",
        ),
        (
            "\"password\"",
            "\"password\"\nport = 65536",
            Some(7),
            "from 1 to 65535",
        ),
        (
            "\"password\"",
            "\"password\"\nport = \"22\"",
            Some(7),
            "from 1 to 65535",
        ),
        (
            "\"password\"",
            "\"password\"\nport = 22.0",
            Some(7),
            "from 1 to 65535",
        ),
        (
            "\"password\"",
            "\"password\"\nextra = 1",
            Some(7),
            "unknown field",
        ),
        (
            "\"password\"",
            "\"password\"\n[other]",
            Some(7),
            "unknown field",
        ),
        (
            "\"password\"",
            "\"password\"\n[hosts.more]",
            Some(7),
            "unknown field",
        ),
        (
            "schema = 1\n",
            "schema = 1\nextra = 1\n",
            Some(2),
            "unknown field",
        ),
        ("schema = 1\n", "", None, "schema is missing"),
        ("schema = 1", "schema = \"1\"", Some(1), "schema must be"),
        ("\"password\"", "", Some(6), "not valid TOML"),
        (
            "\"password\"",
            "\"password\"\nuser = \"x\"",
            Some(7),
            "not valid TOML",
        ),
    ];
    for (from, to, line, reason) in cases {
        let text = entry().replacen(from, to, 1);
        assert_ne!(text, entry());
        let found = invalid(&text);
        assert_eq!(found.0, *line, "{text}{}", found.1);
        assert!(found.1.contains(reason), "{text}{}", found.1);
    }
}

#[test]
fn rejects_bad_shapes_and_repeated_ids() {
    for text in [
        "schema = 1\nhosts = 1\n",
        "schema = 1\nhosts = [1]\n",
        "schema = 1\n[hosts]\n",
    ] {
        let (line, reason) = invalid(text);
        assert_eq!(line, Some(2), "{text}");
        assert!(reason.contains("[[hosts]]"), "{reason}");
    }
    let second = entry().replacen("schema = 1\n", "", 1);
    let (line, reason) = invalid(&format!("{}{second}", entry()));
    assert_eq!(line, Some(8));
    assert!(reason.contains("earlier host"), "{reason}");
}

#[test]
fn reports_an_unknown_schema_before_anything_else() {
    let error = load_text(b"schema = 2\npassword = 1\nhosts = 3\n").unwrap_err();
    assert!(
        matches!(error, HostsError::UnsupportedSchema { found: 2, .. }),
        "{error:?}"
    );
}

#[test]
fn says_where_secrets_belong() {
    for field in [
        "password = \"x\"",
        "Password = \"x\"",
        "passphrase = \"x\"",
        "ssh-PASSWORD-2 = \"x\"",
        "client_secret = \"x\"",
        "\"secret\" = 1",
        "options = { password = \"x\" }",
        "[hosts.secrets]",
    ] {
        let (line, reason) = invalid(&format!("{}{field}\n", entry()));
        assert_eq!(line, Some(7), "{field}");
        assert!(reason.contains("keeps them in the keychain"), "{reason}");
    }
    let (line, reason) = invalid("schema = 1\npassword = \"x\"\n");
    assert_eq!(line, Some(2));
    assert!(reason.contains("keychain"), "{reason}");
}

#[test]
fn errors_never_show_the_content_of_the_file() {
    let quoted = format!("\"{MARKER}\"");
    let mut texts = Vec::new();
    // Every value replaced by the marker, also with a wrong type around it.
    for value in [
        "1",
        &format!("\"{ID}\""),
        "\"example.org\"",
        "\"me\"",
        "\"password\"",
    ] {
        for planted in [
            quoted.clone(),
            format!("[{quoted}]"),
            format!("{{ {MARKER} = {quoted} }}"),
            format!("\"{MARKER} with space\""),
            MARKER.to_owned(),
            format!("\"{MARKER}"),
        ] {
            texts.push(entry().replacen(value, &planted, 1));
        }
    }
    // As a key, a table name, a comment, and next to broken syntax.
    for added in [
        format!("{MARKER} = 1"),
        format!("password = {quoted}"),
        format!("{MARKER}password = {quoted}"),
        format!("[{MARKER}]"),
        format!("# {MARKER}\nextra = 1"),
        format!("# {MARKER}\n["),
        format!("name = {quoted}\nname = {quoted}"),
        format!("port = {quoted}"),
        format!("key-file = {quoted}"),
        MARKER.to_owned(),
    ] {
        texts.push(format!("{}{added}\n", entry()));
    }
    texts.push(format!("schema = {quoted}\n"));
    texts.push(format!("hosts = {quoted}\n"));
    texts.push(format!("schema = 1\nhosts = [{quoted}]\n"));

    let mut failures = 0;
    for text in &texts {
        // Some places, like a name, accept any text.
        if let Err(error) = load_text(text.as_bytes()) {
            let printed = printed(&error);
            assert!(!printed.contains("MARKER"), "{text}{printed}");
            assert!(!printed.contains("hunter2"), "{text}{printed}");
            failures += 1;
        }
    }
    assert!(failures > 35, "{failures}");

    let mut not_text = format!("schema = 1\n# {MARKER}\n").into_bytes();
    not_text.push(0xff);
    let error = load_text(&not_text).unwrap_err();
    assert!(
        matches!(error, HostsError::Invalid { line: Some(3), .. }),
        "{error:?}"
    );
    assert!(!printed(&error).contains("MARKER"));
}

#[test]
fn the_message_names_the_file_and_line() {
    let (_dir, store) = store();
    fs::write(store.path(), "schema = 1\nx = 1\n").unwrap();
    let message = store.load().unwrap_err().to_string();
    let path = store.path().display();
    assert_eq!(
        message,
        format!("invalid hosts file {path}, line 2: unknown field")
    );
}

#[test]
fn a_broken_file_is_never_changed() {
    let secret = format!("{}password = \"{MARKER}\"\n", entry());
    for broken in [
        secret.as_bytes(),
        b"schema = [\r\n",
        b"schema = 2\n",
        b"\xff\x00",
        b"",
    ] {
        let (_dir, store) = store();
        fs::write(store.path(), broken).unwrap();
        let id = HostId::parse(ID).unwrap();
        for result in [
            store.add(password("host")).map(drop),
            store.update(&id, password("host")).map(drop),
            store.remove(&id),
        ] {
            assert!(
                matches!(
                    result,
                    Err(HostsError::Invalid { .. } | HostsError::UnsupportedSchema { .. })
                ),
                "{result:?}"
            );
        }
        assert_eq!(fs::read(store.path()).unwrap(), broken);
    }
}

#[test]
fn a_file_that_is_too_large_is_an_error() {
    let (_dir, store) = store();
    let mut content = b"schema = 1\n#".to_vec();
    content.resize(16 * 1024 * 1024 + 1, b'x');
    fs::write(store.path(), &content).unwrap();
    assert!(matches!(store.load(), Err(HostsError::Read { .. })));
    assert!(matches!(
        store.add(password("host")),
        Err(HostsError::Read { .. })
    ));

    content.pop();
    fs::write(store.path(), &content).unwrap();
    assert!(store.load().unwrap().is_empty());
}

#[test]
fn never_writes_a_file_too_large_to_read() {
    let (_dir, store) = store();
    let name = "x".repeat(16 * 1024 * 1024);
    let details = HostDetails::new(&name, "host", 22, "me", HostLogin::Password).unwrap();
    assert!(matches!(store.add(details), Err(HostsError::Write { .. })));
    assert!(!store.path().exists());
}

#[test]
fn a_path_that_is_not_unicode_cannot_be_saved() {
    #[cfg(windows)]
    let text = <std::ffi::OsString as std::os::windows::ffi::OsStringExt>::from_wide(&[0xd800]);
    #[cfg(unix)]
    let text = <std::ffi::OsString as std::os::unix::ffi::OsStringExt>::from_vec(vec![0xff]);

    let (_dir, store) = store();
    store.add(password("one")).unwrap();
    let before = fs::read(store.path()).unwrap();
    let login = HostLogin::Key {
        path: PathBuf::from(text),
    };
    let details = HostDetails::new("", "host", 22, "me", login).unwrap();
    assert!(matches!(
        store.add(details),
        Err(HostsError::PathNotUnicode)
    ));
    assert_eq!(fs::read(store.path()).unwrap(), before);
}

#[test]
fn two_writers_keep_all_hosts() {
    let (_dir, store) = store();
    thread::scope(|scope| {
        for writer in ["a", "b"] {
            let store = &store;
            scope.spawn(move || {
                for number in 0..25 {
                    // A slow disk can keep the other one waiting too long.
                    let details = password(&format!("{writer}{number}"));
                    while let Err(error) = store.add(details.clone()) {
                        assert!(matches!(error, HostsError::Busy { .. }), "{error:?}");
                    }
                }
            });
        }
    });
    let hosts = store.load().unwrap();
    let names: HashSet<&str> = hosts.iter().map(|host| host.details().host()).collect();
    assert_eq!((hosts.len(), names.len()), (50, 50));
}

#[test]
fn a_held_lock_is_busy() {
    let (_dir, store) = store();
    let profile = store.add(password("one")).unwrap();
    let before = fs::read(store.path()).unwrap();
    let _lock = FileLock::acquire(store.path(), Duration::ZERO).unwrap();

    assert!(matches!(
        store.remove(profile.id()),
        Err(HostsError::Busy { .. })
    ));
    assert_eq!(fs::read(store.path()).unwrap(), before);
    // Reading does not wait.
    assert_eq!(store.load().unwrap(), [profile]);
}

#[test]
fn creates_missing_directories() {
    let dir = tempfile::tempdir().unwrap();
    let store = HostStore::new(dir.path().join("a").join("b").join("hosts.toml"));
    let profile = store.add(password("one")).unwrap();
    assert_eq!(store.load().unwrap(), [profile]);
}
