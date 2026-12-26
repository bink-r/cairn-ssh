//! Reading and writing the hosts file.
//!
//! The file is checked by hand instead of being deserialized, because the
//! messages of the TOML library quote the file.

use std::collections::HashSet;
use std::fs::File;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::Serialize;
use toml::Spanned;
use toml::de::{DeTable, DeValue};

use super::{HostDetails, HostId, HostLogin, HostProfile, HostsError};
use crate::files::{FileLock, LockError, Replacement};
use crate::ssh::RequestError;

const SCHEMA: i64 = 1;

const DEFAULT_PORT: u16 = 22;

const MAX_FILE_BYTES: usize = 16 * 1024 * 1024;

/// How long another copy of Cairn may keep the file to itself. Saving takes
/// milliseconds.
const LOCK_TIMEOUT: Duration = Duration::from_secs(1);

const SECRET_REASON: &str =
    "passwords and passphrases do not belong in this file; Cairn keeps them in the keychain";

const PORT_REASON: &str = "port must be a whole number from 1 to 65535";

/// Parts of a field name that show someone meant to write a secret.
const SECRET_NAMES: [&str; 3] = ["password", "passphrase", "secret"];

const ROOT_FIELDS: [&str; 2] = ["schema", "hosts"];

const HOST_FIELDS: [&str; 7] = ["id", "name", "host", "port", "user", "login", "key-file"];

/// The hosts file at a path chosen by the app.
#[derive(Debug, Clone)]
pub struct HostStore {
    path: PathBuf,
}

impl HostStore {
    /// A store for the file at `path`. Nothing is read or created yet.
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into() }
    }

    /// The hosts file.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Reads the saved hosts, in the order of the file. A missing file holds
    /// none.
    ///
    /// # Errors
    ///
    /// Fails if the file cannot be read, is not a valid hosts file, or uses an
    /// unknown schema.
    pub fn load(&self) -> Result<Vec<HostProfile>, HostsError> {
        let Some(content) = self.read().map_err(|source| HostsError::Read {
            path: self.path.clone(),
            source,
        })?
        else {
            return Ok(Vec::new());
        };
        parse(&content).map_err(|problem| match problem {
            Problem::Schema(found) => HostsError::UnsupportedSchema {
                path: self.path.clone(),
                found,
            },
            Problem::Invalid { line, reason } => HostsError::Invalid {
                path: self.path.clone(),
                line,
                reason: reason.to_owned(),
            },
        })
    }

    /// Saves a new host after the others, with a new id.
    ///
    /// Waits for the disk, and up to a second for another copy of Cairn.
    ///
    /// # Errors
    ///
    /// Fails, leaving the file as it was, if it cannot be read, is not valid, or
    /// cannot be written.
    pub fn add(&self, details: HostDetails) -> Result<HostProfile, HostsError> {
        let _lock = self.lock()?;
        let mut hosts = self.load()?;
        let id = loop {
            let id = HostId::random();
            if hosts.iter().all(|host| host.id() != &id) {
                break id;
            }
        };
        let profile = HostProfile::new(id, details);
        hosts.push(profile.clone());
        self.write(&hosts)?;
        Ok(profile)
    }

    /// Replaces the details of a saved host. It keeps its id and its place.
    ///
    /// Waits for the disk, and up to a second for another copy of Cairn.
    ///
    /// # Errors
    ///
    /// Fails, leaving the file as it was, if the host is gone, or if the file
    /// cannot be read, is not valid, or cannot be written.
    pub fn update(&self, id: &HostId, details: HostDetails) -> Result<HostProfile, HostsError> {
        let _lock = self.lock()?;
        let mut hosts = self.load()?;
        let host = hosts
            .iter_mut()
            .find(|host| host.id() == id)
            .ok_or(HostsError::NotFound)?;
        let profile = HostProfile::new(id.clone(), details);
        *host = profile.clone();
        self.write(&hosts)?;
        Ok(profile)
    }

    /// Removes a saved host. A host that is already gone is not an error.
    ///
    /// Waits for the disk, and up to a second for another copy of Cairn.
    ///
    /// # Errors
    ///
    /// Fails, leaving the file as it was, if it cannot be read, is not valid, or
    /// cannot be written.
    pub fn remove(&self, id: &HostId) -> Result<(), HostsError> {
        let _lock = self.lock()?;
        let mut hosts = self.load()?;
        let count = hosts.len();
        hosts.retain(|host| host.id() != id);
        if hosts.len() == count {
            return Ok(());
        }
        self.write(&hosts)
    }

    /// The content of the file, or `None` if there is no file.
    fn read(&self) -> io::Result<Option<Vec<u8>>> {
        let file = match File::open(&self.path) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error),
        };
        let mut content = Vec::new();
        file.take(MAX_FILE_BYTES as u64 + 1)
            .read_to_end(&mut content)?;
        check_size(content.len())?;
        Ok(Some(content))
    }

    fn write(&self, hosts: &[HostProfile]) -> Result<(), HostsError> {
        let file = HostsFile {
            schema: SCHEMA,
            hosts: hosts.iter().map(Entry::new).collect::<Result<_, _>>()?,
        };
        let text = toml::to_string(&file)
            .map_err(|_| self.write_error(io::ErrorKind::InvalidData.into()))?;
        // A file that is too large to read again must not be written.
        check_size(text.len())
            .and_then(|()| Replacement::prepare(&self.path, text.as_bytes()))
            .and_then(Replacement::commit)
            .map_err(|source| self.write_error(source))
    }

    fn lock(&self) -> Result<FileLock, HostsError> {
        FileLock::acquire(&self.path, LOCK_TIMEOUT).map_err(|error| match error {
            LockError::Busy => HostsError::Busy {
                path: self.path.clone(),
            },
            LockError::Io(source) => self.write_error(source),
        })
    }

    fn write_error(&self, source: io::Error) -> HostsError {
        HostsError::Write {
            path: self.path.clone(),
            source,
        }
    }
}

fn check_size(length: usize) -> io::Result<()> {
    if length > MAX_FILE_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::FileTooLarge,
            "the file is larger than 16 MiB",
        ));
    }
    Ok(())
}

#[derive(Serialize)]
struct HostsFile<'a> {
    schema: i64,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    hosts: Vec<Entry<'a>>,
}

#[derive(Serialize)]
#[serde(rename_all = "kebab-case")]
struct Entry<'a> {
    id: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    name: Option<&'a str>,
    host: &'a str,
    port: u16,
    user: &'a str,
    login: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    key_file: Option<&'a str>,
}

impl<'a> Entry<'a> {
    fn new(profile: &'a HostProfile) -> Result<Self, HostsError> {
        let details = profile.details();
        let (login, key_file) = match details.login() {
            HostLogin::Password => ("password", None),
            HostLogin::Key { path } => (
                "key",
                Some(path.to_str().ok_or(HostsError::PathNotUnicode)?),
            ),
        };
        Ok(Self {
            id: profile.id().as_str(),
            name: details.name(),
            host: details.host(),
            port: details.port(),
            user: details.user(),
            login,
            key_file,
        })
    }
}

/// What is wrong with the content of the file. It holds only our own texts.
enum Problem {
    Schema(i64),
    Invalid {
        line: Option<usize>,
        reason: &'static str,
    },
}

/// The text of the file, to turn positions into line numbers.
struct Lines<'a>(&'a [u8]);

impl Lines<'_> {
    /// A problem on the line that holds byte `position`.
    fn at(&self, position: usize, reason: &'static str) -> Problem {
        let before = self.0.iter().take(position);
        Problem::Invalid {
            line: Some(1 + before.filter(|&&byte| byte == b'\n').count()),
            reason,
        }
    }
}

fn parse(content: &[u8]) -> Result<Vec<HostProfile>, Problem> {
    let lines = Lines(content);
    let text = std::str::from_utf8(content)
        .map_err(|error| lines.at(error.valid_up_to(), "this is not UTF-8 text"))?;
    let document = DeTable::parse(text).map_err(|error| {
        let reason = "this is not valid TOML";
        match error.span() {
            Some(span) => lines.at(span.start, reason),
            None => Problem::Invalid { line: None, reason },
        }
    })?;
    let root = document.get_ref();

    check_schema(&lines, root)?;
    if let Some(position) = first_secret(root) {
        return Err(lines.at(position, SECRET_REASON));
    }
    check_fields(&lines, root, &ROOT_FIELDS)?;

    let Some(hosts) = root.get("hosts") else {
        return Ok(Vec::new());
    };
    let not_tables = "hosts must be written as [[hosts]] tables";
    let DeValue::Array(entries) = hosts.get_ref() else {
        return Err(lines.at(hosts.span().start, not_tables));
    };
    let mut ids = HashSet::new();
    let mut profiles = Vec::new();
    for entry in entries.iter() {
        let DeValue::Table(table) = entry.get_ref() else {
            return Err(lines.at(entry.span().start, not_tables));
        };
        let host = Host {
            lines: &lines,
            table,
            start: entry.span().start,
        };
        profiles.push(host.profile(&mut ids)?);
    }
    Ok(profiles)
}

fn check_schema(lines: &Lines, root: &DeTable) -> Result<(), Problem> {
    let Some(value) = root.get("schema") else {
        return Err(Problem::Invalid {
            line: None,
            reason: "schema is missing",
        });
    };
    let found = match value.get_ref() {
        DeValue::Integer(number) => i64::from_str_radix(number.as_str(), number.radix()).ok(),
        _ => None,
    };
    match found {
        Some(SCHEMA) => Ok(()),
        Some(found) => Err(Problem::Schema(found)),
        None => Err(lines.at(value.span().start, "schema must be a whole number")),
    }
}

/// Where the first field that is named like a secret is, at any depth.
fn first_secret(table: &DeTable) -> Option<usize> {
    table
        .iter()
        .filter_map(|(key, value)| {
            let name = key.get_ref().to_lowercase();
            if SECRET_NAMES.iter().any(|secret| name.contains(secret)) {
                Some(key.span().start)
            } else {
                secret_within(value)
            }
        })
        .min()
}

fn secret_within(value: &Spanned<DeValue>) -> Option<usize> {
    match value.get_ref() {
        DeValue::Table(table) => first_secret(table),
        DeValue::Array(array) => array.iter().filter_map(secret_within).min(),
        _ => None,
    }
}

fn check_fields(lines: &Lines, table: &DeTable, known: &[&str]) -> Result<(), Problem> {
    let unknown = table
        .keys()
        .filter(|key| !known.contains(&key.get_ref().as_ref()))
        .map(|key| key.span().start)
        .min();
    match unknown {
        Some(position) => Err(lines.at(position, "unknown field")),
        None => Ok(()),
    }
}

/// One `[[hosts]]` table that is being checked.
struct Host<'a, 'i> {
    lines: &'a Lines<'a>,
    table: &'a DeTable<'i>,
    /// Where the table begins, for problems that have no line of their own.
    start: usize,
}

impl Host<'_, '_> {
    /// A problem with `field`, on its line if it is there.
    fn problem(&self, field: &str, reason: &'static str) -> Problem {
        let position = self.table.get(field).map(|value| value.span().start);
        self.lines.at(position.unwrap_or(self.start), reason)
    }

    fn optional(&self, field: &str, wrong_type: &'static str) -> Result<Option<&str>, Problem> {
        match self.table.get(field).map(Spanned::get_ref) {
            None => Ok(None),
            Some(DeValue::String(text)) => Ok(Some(text.as_ref())),
            Some(_) => Err(self.problem(field, wrong_type)),
        }
    }

    fn required(
        &self,
        field: &str,
        missing: &'static str,
        wrong_type: &'static str,
    ) -> Result<&str, Problem> {
        self.optional(field, wrong_type)?
            .ok_or_else(|| self.problem(field, missing))
    }

    fn port(&self) -> Result<u16, Problem> {
        let Some(value) = self.table.get("port") else {
            return Ok(DEFAULT_PORT);
        };
        let port = match value.get_ref() {
            DeValue::Integer(number) => u16::from_str_radix(number.as_str(), number.radix()).ok(),
            _ => None,
        };
        port.ok_or_else(|| self.problem("port", PORT_REASON))
    }

    fn login(&self) -> Result<HostLogin, Problem> {
        let wrong = "login must be \"password\" or \"key\"";
        let login = self.required("login", "login is missing", wrong)?;
        let key_file = self.optional("key-file", "key-file must be a string")?;
        match (login, key_file) {
            ("password", None) => Ok(HostLogin::Password),
            ("password", Some(_)) => {
                Err(self.problem("key-file", "key-file is only allowed with login = \"key\""))
            }
            ("key", Some(path)) => Ok(HostLogin::Key { path: path.into() }),
            ("key", None) => Err(self.problem("key-file", "login = \"key\" needs a key-file")),
            _ => Err(self.problem("login", wrong)),
        }
    }

    fn profile(&self, ids: &mut HashSet<HostId>) -> Result<HostProfile, Problem> {
        check_fields(self.lines, self.table, &HOST_FIELDS)?;

        let wrong_id = "id must be 16 lowercase hexadecimal digits";
        let id = self.required("id", "id is missing", wrong_id)?;
        let id = HostId::parse(id).ok_or_else(|| self.problem("id", wrong_id))?;
        if !ids.insert(id.clone()) {
            return Err(self.problem("id", "this id is used by an earlier host"));
        }
        let name = self.optional("name", "name must be a string")?;
        let host = self.required("host", "host is missing", "host must be a string")?;
        let port = self.port()?;
        let user = self.required("user", "user is missing", "user must be a string")?;
        let login = self.login()?;

        let details = HostDetails::new(name.unwrap_or_default(), host, port, user, login).map_err(
            |error| match error {
                RequestError::Host => self.problem("host", "host is not a usable host name"),
                RequestError::Port => self.problem("port", PORT_REASON),
                RequestError::User => self.problem("user", "user is not a usable user name"),
                RequestError::KeyFile => self.problem("key-file", "key-file is empty"),
            },
        )?;
        Ok(HostProfile::new(id, details))
    }
}
