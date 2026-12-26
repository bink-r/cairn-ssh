//! Reading and matching single lines.

use ring::hmac;
pub(super) use russh::keys::ssh_key::known_hosts::Entry;
use russh::keys::ssh_key::known_hosts::HostPatterns;

use super::name::LookupName;

/// What a line holds.
pub(super) enum Content {
    /// Nothing, or a comment.
    Nothing,
    /// Something that is not a valid entry.
    Broken,
    /// A key and who it belongs to.
    Entry(Box<Entry>),
}

/// The lines of a file, each with its line break.
pub(super) fn split(content: &[u8]) -> impl Iterator<Item = &[u8]> {
    content.split_inclusive(|&byte| byte == b'\n')
}

pub(super) fn parse(raw: &[u8]) -> Content {
    // Only a comment at the end can hold other text than ASCII, and it is not
    // used. Whatever is damaged elsewhere does not parse.
    let text = String::from_utf8_lossy(raw);
    let text = text.trim();
    if text.is_empty() || text.starts_with('#') {
        return Content::Nothing;
    }
    match text.parse() {
        Ok(entry) => Content::Entry(Box::new(entry)),
        Err(_) => Content::Broken,
    }
}

/// Whether a line with these names is about `name`, by the rules of OpenSSH: at
/// least one name matches, and none that is negated with `!`.
pub(super) fn matches(patterns: &HostPatterns, name: &LookupName) -> bool {
    match patterns {
        HostPatterns::Patterns(patterns) => {
            matches_list(patterns.iter().map(String::as_str), name.as_str())
        }
        HostPatterns::HashedName { salt, hash } => {
            // Prescribed by the file format. It hides names and secures nothing.
            let key = hmac::Key::new(hmac::HMAC_SHA1_FOR_LEGACY_USE_ONLY, salt);
            hmac::verify(&key, name.as_str().as_bytes(), hash).is_ok()
        }
    }
}

fn matches_list<'a>(patterns: impl Iterator<Item = &'a str>, name: &str) -> bool {
    let mut matched = false;
    for pattern in patterns {
        match pattern.strip_prefix('!') {
            Some(negated) if matches_pattern(negated, name) => return false,
            Some(_) => {}
            None => matched |= matches_pattern(pattern, name),
        }
    }
    matched
}

/// Compares without regard to case. `*` stands for any text and `?` for one
/// character. Runs in time proportional to the product of the lengths.
fn matches_pattern(pattern: &str, name: &str) -> bool {
    let pattern = pattern.as_bytes();
    let name = name.as_bytes();
    let (mut p, mut n) = (0, 0);
    // Where to go on when the text behind the last `*` does not match.
    let mut retry = None;
    while let Some(byte) = name.get(n) {
        match pattern.get(p) {
            Some(b'*') => {
                retry = Some((p, n));
                p += 1;
            }
            Some(expected) if *expected == b'?' || expected.eq_ignore_ascii_case(byte) => {
                p += 1;
                n += 1;
            }
            _ => match retry {
                Some((star, start)) => {
                    // The `*` takes one more character.
                    retry = Some((star, start + 1));
                    p = star + 1;
                    n = start + 1;
                }
                None => return false,
            },
        }
    }
    pattern
        .get(p..)
        .is_some_and(|rest| rest.iter().all(|&byte| byte == b'*'))
}

/// Whether the line is about `name` only because it says so literally, and not
/// through a pattern. Such a line can be corrected for this one server.
pub(super) fn names_exactly(patterns: &HostPatterns, name: &LookupName) -> bool {
    match patterns {
        HostPatterns::HashedName { .. } => matches(patterns, name),
        HostPatterns::Patterns(patterns) => {
            matches_list(patterns.iter().map(String::as_str), name.as_str())
                && !matches_list(others(patterns, name), name.as_str())
        }
    }
}

/// The names of a line apart from `name` itself.
fn others<'a>(patterns: &'a [String], name: &'a LookupName) -> impl Iterator<Item = &'a str> {
    patterns
        .iter()
        .map(String::as_str)
        .filter(|pattern| !pattern.eq_ignore_ascii_case(name.as_str()))
}

/// The line without `name`, or `None` if nothing is left of it. Call this only
/// for lines without a marker that [`names_exactly`] is true for.
pub(super) fn without(raw: &[u8], patterns: &HostPatterns, name: &LookupName) -> Option<Vec<u8>> {
    let HostPatterns::Patterns(patterns) = patterns else {
        return None;
    };
    let rest: Vec<&str> = others(patterns, name).collect();
    if rest.iter().all(|pattern| pattern.starts_with('!')) {
        return None;
    }
    // The names are the first word. Everything around them stays as it is.
    let start = raw.iter().position(|byte| !byte.is_ascii_whitespace())?;
    let (indent, line) = raw.split_at(start);
    let end = line.iter().position(u8::is_ascii_whitespace)?;
    let (_, tail) = line.split_at(end);
    Some([indent, rest.join(",").as_bytes(), tail].concat())
}
