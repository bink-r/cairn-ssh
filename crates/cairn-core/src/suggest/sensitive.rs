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
    "storepass",
    "keypass",
    "from-literal",
    "plaintext",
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

/// Options with a secret as their value: the programs, the option, and whether the
/// value may also stand right against it.
const SECRET_OPTIONS: &[(&[&str], &str, bool)] = &[
    (&["redis-cli", "valkey-cli", "keydb-cli"], "-a", false),
    (&["redis-cli", "valkey-cli", "keydb-cli"], "--pass", false),
    (
        &[
            "mongo",
            "mongosh",
            "mongodump",
            "mongorestore",
            "mongoexport",
            "mongoimport",
        ],
        "-p",
        true,
    ),
    (&["zip", "unzip", "zipcloak"], "-P", true),
    (&["rar", "unrar"], "-p", true),
    (&["rar", "unrar"], "-hp", true),
    (
        &[
            "ldapsearch",
            "ldapadd",
            "ldapmodify",
            "ldapdelete",
            "ldapwhoami",
            "ldappasswd",
        ],
        "-w",
        true,
    ),
    (&["ldappasswd"], "-s", true),
    (&["useradd", "usermod", "adduser"], "-p", false),
    (&["openssl"], "-k", false),
    (&["openssl"], "-K", false),
    (&["sqlcmd", "osql", "bcp", "isql", "ipmitool"], "-P", true),
    (
        &["snmpwalk", "snmpget", "snmpset", "snmpbulkwalk"],
        "-c",
        true,
    ),
    (
        &["snmpwalk", "snmpget", "snmpset", "snmpbulkwalk"],
        "-A",
        true,
    ),
    (
        &["snmpwalk", "snmpget", "snmpset", "snmpbulkwalk"],
        "-X",
        true,
    ),
];

/// A word with the secret behind it: the programs, and the word in small letters.
const SECRET_WORDS: &[(&[&str], &str)] = &[
    (&["redis-cli", "valkey-cli", "keydb-cli"], "auth"),
    (&["redis-cli", "valkey-cli", "keydb-cli"], "requirepass"),
    (&["redis-cli", "valkey-cli", "keydb-cli"], "masterauth"),
    (&["nmcli"], "password"),
    (&["openssl"], "passwd"),
];

/// Programs that are given a secret as it is.
const TAKES_SECRET: &[&str] = &["mkpasswd", "wpa_passphrase"];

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
        || is_sql_with_password(&lower)
        || gives_a_secret(&words, &programs)
}

/// `ALTER USER bob PASSWORD 'x'` and `CREATE USER bob IDENTIFIED BY 'x'`, also as an
/// argument of a program.
fn is_sql_with_password(lower: &str) -> bool {
    let has_identified = lower
        .split("identified")
        .skip(1)
        .any(|rest| matches!(rest.split_whitespace().next(), Some("by" | "with" | "via")));
    has_identified
        || lower.split("password").skip(1).any(|rest| {
            // Not a closing quote around the word itself.
            let value = rest.trim_start();
            let is_apart = value.len() < rest.len();
            value.starts_with('(')
                || (is_apart && value.starts_with(['\'', '"', '$', '\\']))
                || (is_apart && (value.starts_with("e'") || value.starts_with("u&'")))
        })
}

/// Whether a program gets a secret in its own way.
fn gives_a_secret(words: &[&str], programs: &[&str]) -> bool {
    let runs = |names: &[&str]| programs.iter().any(|program| names.contains(program));
    let is_value = |word: &&str| !word.starts_with('-');

    let has_option = SECRET_OPTIONS.iter().any(|(names, option, may_touch)| {
        runs(names)
            && words.iter().enumerate().any(|(index, word)| {
                (word == option && words.get(index + 1).is_some_and(is_value))
                    || (*may_touch
                        && word
                            .strip_prefix(option)
                            .is_some_and(|value| !value.is_empty()))
            })
    });
    let has_word = SECRET_WORDS.iter().any(|(names, name)| {
        runs(names)
            && words.iter().enumerate().any(|(index, word)| {
                word.to_lowercase() == *name && words.iter().skip(index + 1).any(is_value)
            })
    });
    let has_argument = programs.iter().enumerate().any(|(index, program)| {
        TAKES_SECRET.contains(program) && words.iter().skip(index + 1).any(is_value)
    });
    // `curl -uname:password` and `curl -su name:password`.
    let has_login = runs(&["curl"])
        && words.iter().enumerate().any(|(index, word)| {
            let Some((flags, value)) = word
                .strip_prefix('-')
                .filter(|rest| !rest.starts_with('-'))
                .and_then(|rest| rest.split_once(['u', 'U']))
            else {
                return false;
            };
            let value = if value.is_empty() {
                words.get(index + 1).copied().unwrap_or_default()
            } else {
                value
            };
            flags.chars().all(|c| c.is_ascii_alphabetic()) && value.contains(':')
        });
    // `lftp -u name,password` and `smbclient -U name%password`.
    let has_pair = [
        (&["lftp"][..], "-u", ','),
        (&["smbclient", "rpcclient"], "-U", '%'),
    ]
    .iter()
    .any(|(names, option, between)| {
        runs(names)
            && words.iter().enumerate().any(|(index, word)| {
                word.strip_prefix(option).is_some_and(|value| {
                    value.contains(*between)
                        || (value.is_empty()
                            && words
                                .get(index + 1)
                                .is_some_and(|next| next.contains(*between)))
                })
            })
    });
    // `net user name password` on Windows.
    let is_windows_user = words
        .windows(4)
        .any(|four| is_net(four[0]) && four[1] == "user" && !four[3].starts_with(['/', '*']));
    // `openssl ... -passin pass:x` and `xfreerdp /p:x`.
    let has_start = words.iter().any(|word| {
        let word = word.trim_start_matches(['"', '\'']);
        (word.starts_with("pass:") && word.len() > 5)
            || (word.starts_with("/p:") && runs(&["xfreerdp", "xfreerdp3", "wfreerdp"]))
    });

    has_option || has_word || has_argument || has_login || has_pair || is_windows_user || has_start
}

fn is_net(word: &str) -> bool {
    matches!(word.to_lowercase().as_str(), "net" | "net.exe")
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
            "ALTER USER bob PASSWORD 'geheim';",
            "alter role bob with login password \"geheim\"",
            "ALTER USER bob PASSWORD E'geheim';",
            "CREATE USER 'bob'@'%' IDENTIFIED BY 'geheim';",
            "CREATE USER bob IDENTIFIED WITH caching_sha2_password BY 'geheim'",
            "SET PASSWORD FOR bob = PASSWORD('geheim')",
            "sudo -u postgres psql -c \"ALTER USER bob PASSWORD 'geheim'\"",
            "redis-cli -a geheim",
            "redis-cli -h db --pass geheim ping",
            "redis-cli AUTH geheim",
            "redis-cli CONFIG SET requirepass geheim",
            "curl -unaam:geheim https://a.example",
            "curl -su naam:geheim https://a.example",
            "mongosh -u me -p geheim",
            "mongodump -pgeheim",
            "zip -P geheim a.zip b",
            "unzip -Pgeheim a.zip",
            "rar a -hpgeheim a.rar b",
            "ldapsearch -x -w geheim",
            "sudo useradd -p geheim bob",
            "openssl enc -aes-256-cbc -k geheim",
            "openssl rsa -in a.pem -passin pass:geheim",
            "openssl passwd -6 geheim",
            "mkpasswd -m sha-512 geheim",
            "wpa_passphrase home geheim",
            "nmcli dev wifi connect home password geheim",
            "sqlcmd -S db -U sa -P geheim",
            "ipmitool -H a -U b -P geheim power status",
            "snmpwalk -v2c -c geheim a.example",
            "lftp -u me,geheim a.example",
            "smbclient //a/b -U me%geheim",
            "net user bob geheim /add",
            "xfreerdp /u:me /p:geheim /v:a",
            "keytool -list -storepass geheim",
            "kubectl create secret generic x --from-literal=a=geheim",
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
            "SELECT password FROM users;",
            "psql -U postgres -c 'select 1'",
            "redis-cli -h db -p 6379 ping",
            "redis-cli CONFIG GET maxmemory",
            "curl -fsSL https://a.example",
            "curl -sS -X POST http://localhost:8080/users",
            "curl -o out.txt http://localhost:8080",
            "mongosh shop",
            "mongodump --port 27017",
            "zip -r a.zip b",
            "unzip -l a.zip",
            "openssl x509 -in a.pem -noout -text",
            "openssl s_client -connect a.example:443",
            "sudo useradd -m -s /bin/bash bob",
            "sudo usermod -aG sudo bob",
            "ldapsearch -x -b dc=example",
            "snmpwalk -v2c a.example",
            "smbclient -L a -U me",
            "net user",
            "net user bob",
            "net user bob /active:no",
            "nmcli dev wifi",
            "docker run -v /p:/q x",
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
