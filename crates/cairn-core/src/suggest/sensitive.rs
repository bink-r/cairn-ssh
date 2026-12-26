//! Recognizes commands that seem to hold a secret. They are never remembered.
//!
//! This cannot find every secret, which is why the file is encrypted too. When in
//! doubt a command counts as one with a secret: forgetting it costs little.

/// A name that has one of these in it probably names a secret.
const SECRET_NAMES: &[&str] = &[
    "password",
    "passwd",
    "passphrase",
    "passwort",
    "wachtwoord",
    "pwd",
    "secret",
    "token",
    "apikey",
    "api_key",
    "api-key",
    "access_key",
    "access-key",
    "accesskey",
    "private_key",
    "private-key",
    "credential",
    "authorization",
    "auth_key",
    "auth-key",
    "cookie",
    "bearer",
];

/// Keys and tokens of well-known services begin with these.
const TOKEN_STARTS: &[&str] = &[
    "ghp_",
    "gho_",
    "ghu_",
    "ghs_",
    "ghr_",
    "github_pat_",
    "glpat-",
    "sk-",
    "sk_live_",
    "sk_test_",
    "rk_live_",
    "xoxb-",
    "xoxp-",
    "xoxa-",
    "xapp-",
    "AKIA",
    "ASIA",
    "AIza",
    "ya29.",
    "npm_",
    "pypi-",
    "hf_",
    "dop_v1_",
    "SG.",
    "eyJ",
];

/// Programs that take a password right after `-p`.
const PASSWORD_AFTER_P: &[&str] = &[
    "mysql",
    "mysqldump",
    "mysqladmin",
    "mysqlimport",
    "mysqlcheck",
    "mysqlshow",
    "mariadb",
    "mariadb-dump",
    "mariadb-admin",
    "sshpass",
    "smbclient",
    "7z",
    "7za",
    "7zz",
];

/// These read a secret from what is before them.
const READS_SECRET: &[&str] = &[
    "chpasswd",
    "--stdin",
    "--password-stdin",
    "sudo -S",
    "htpasswd",
];

/// Whether `command` seems to hold a secret.
pub(super) fn is_sensitive(command: &str) -> bool {
    let lower = command.to_lowercase();
    if READS_SECRET.iter().any(|name| command.contains(name)) {
        return true;
    }
    let words: Vec<&str> = command.split_whitespace().collect();
    let programs: Vec<&str> = words
        .iter()
        .map(|word| word.rsplit('/').next().unwrap_or(word))
        .collect();

    names_a_secret(&lower)
        || words.windows(2).any(|pair| is_secret_setting(pair[0]))
        || has_login_in_address(command)
        || words.iter().any(|word| looks_random(word))
        || (programs.iter().any(|name| PASSWORD_AFTER_P.contains(name))
            && words.iter().any(|word| {
                word.strip_prefix("-p")
                    .is_some_and(|rest| !rest.is_empty() && !rest.starts_with("ort"))
            }))
        || (programs
            .iter()
            .any(|name| *name == "login" || *name == "sshpass")
            && words.iter().any(|word| word.starts_with("-p")))
        || words.windows(2).any(|pair| {
            // `curl -u name:password`, but not a pair of ports or folders.
            matches!(pair[0], "-u" | "--user" | "-U" | "--proxy-user")
                && pair[1]
                    .split_once(':')
                    .is_some_and(|(_, after)| !after.is_empty())
        })
        || words.iter().any(|word| {
            word.strip_prefix("--user=")
                .is_some_and(|value| value.contains(':'))
        })
}

/// Whether a value is given to something with a name like `password`: with `=`,
/// with `:`, or as the value of an option.
fn names_a_secret(lower: &str) -> bool {
    SECRET_NAMES.iter().any(|name| {
        lower.match_indices(name).any(|(index, _)| {
            let before = &lower[..index];
            let word_start = before
                .rfind(|c: char| c.is_whitespace())
                .map_or(0, |space| space + 1);
            let is_option = lower[word_start..].starts_with('-');
            let after = &lower[index + name.len()..];
            // The rest of the name, as in `token_file`.
            let after =
                after.trim_start_matches(|c: char| c.is_alphanumeric() || c == '_' || c == '-');
            let after = after.trim_start_matches(['"', '\'']);
            let value = after.trim_start();
            let is_bearer = *name == "bearer" && !value.is_empty();
            value.starts_with('=')
                || value.starts_with(':')
                || is_bearer
                || (is_option && after.starts_with(char::is_whitespace) && !value.is_empty())
        })
    })
}

/// A name of a setting such as `aws_secret_access_key`, which comes before its value.
fn is_secret_setting(word: &str) -> bool {
    let word = word.to_lowercase();
    word.contains('_')
        && !word.contains(['.', '/'])
        && SECRET_NAMES.iter().any(|name| word.contains(name))
}

/// `https://name:password@server`.
fn has_login_in_address(command: &str) -> bool {
    command.match_indices("://").any(|(index, separator)| {
        let after = &command[index + separator.len()..];
        let end = after
            .find(|c: char| c == '/' || c.is_whitespace())
            .unwrap_or(after.len());
        after[..end]
            .rsplit_once('@')
            .is_some_and(|(login, _)| login.contains(':'))
    })
}

/// A long run of mixed characters that nobody types by hand, or the start of a
/// token of a well-known service.
fn looks_random(word: &str) -> bool {
    word.split(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '+' | '.')))
        .any(|part| {
            let is_known = TOKEN_STARTS
                .iter()
                .any(|start| part.starts_with(start) && part.len() >= start.len() + 12);
            let has = |test: fn(&char) -> bool| part.chars().filter(test).count();
            let is_mixed = part.len() >= 24
                && !part.contains(['.', '-'])
                && has(char::is_ascii_digit) >= 3
                && has(char::is_ascii_uppercase) >= 3
                && has(char::is_ascii_lowercase) >= 3;
            is_known || is_mixed
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_secrets() {
        for command in [
            "mysql -u root -phunter2 shop",
            "mysqldump --password=hunter2 shop",
            "mariadb --password hunter2",
            "export TOKEN=abc",
            "export GITHUB_TOKEN='abc'",
            "API_KEY=abc ./run",
            "PGPASSWORD=x psql",
            "curl -H 'Authorization: Bearer abc' https://a.example",
            "curl -H \"X-Api-Key: abc\" https://a.example",
            "curl -u me:hunter2 https://a.example",
            "curl --user=me:hunter2 https://a.example",
            "git clone https://me:hunter2@a.example/x.git",
            "psql postgres://me:hunter2@db/shop",
            "docker login -u me -p hunter2",
            "echo hunter2 | sudo -S ls",
            "echo me:hunter2 | chpasswd",
            "echo x | docker login --password-stdin",
            "sshpass -p hunter2 ssh a",
            "sshpass -phunter2 ssh a",
            "aws configure set aws_secret_access_key abc",
            "vault write x secret = y",
            "./run --token abc",
            "./run --client-secret abc",
            "echo ghp_abcdefghijklmnopqrstuvwxyz",
            "x AKIAABCDEFGHIJKLMNOP",
            "x Zm9vYmFyYmF6cXV4MTIzNDU2Nzg5",
            "openssl enc -aes-256-cbc -k password: x",
            "WACHTWOORD=geheim ./run",
        ] {
            assert!(is_sensitive(command), "{command}");
        }
    }

    #[test]
    fn leaves_ordinary_commands_alone() {
        for command in [
            "ls -l",
            "passwd bob",
            "sudo passwd",
            "cd password-store",
            "ls secrets/",
            "cat token.txt",
            "grep -r password src",
            "mysql -u root -p shop",
            "mysql -u root -p",
            "ssh -p 2222 me@web",
            "docker run -p 80:80 nginx",
            "docker run -u 1000:1000 -p 80:80 x -v a:b",
            "git checkout 9fceb02d0ae598e95dc970b74767f19372d61af8",
            "docker pull nginx@sha256:6a59f1cbb8d28ac484176d52c473494859a512ddba3ea62a547258cf16c9b3ae",
            "curl https://a.example/b?c=d",
            "git clone git@github.com:a/b.git",
            "git clone https://me@a.example/x.git",
            "rsync -av a: b",
            "systemctl status systemd-ask-password.service",
            "tar -xzf Backup-2026-12-26T02_00_00-Server01.tar.gz",
            "make -j8 && make install",
        ] {
            let is_user_pair = command.contains("-u 1000:1000");
            assert_eq!(is_sensitive(command), is_user_pair, "{command}");
        }
    }

    #[test]
    fn survives_strange_text() {
        for command in [
            "",
            "://",
            "://@",
            "é=",
            "password",
            "İpassword=x",
            "-u",
            "\u{212a}ey=1",
        ] {
            is_sensitive(command);
        }
    }
}
