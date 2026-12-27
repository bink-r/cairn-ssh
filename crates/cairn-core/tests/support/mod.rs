//! Starts a throwaway OpenSSH server in Docker for integration tests.
//!
//! The server listens on a random port on 127.0.0.1. Its container is removed
//! when [`SshServer`] is dropped, also while a failed test unwinds. Tests that
//! use it need `#[tokio::test(flavor = "multi_thread")]`, so that removal can
//! finish inside `drop`.

// Every test binary compiles this module and uses only a part of it.
#![allow(dead_code)]

use std::collections::HashMap;
use std::error::Error;
use std::hash::{BuildHasher, RandomState};

use testcontainers::bollard::models::PortBinding;
use testcontainers::core::{ContainerPort, WaitFor};
use testcontainers::runners::{AsyncBuilder, AsyncRunner};
use testcontainers::{ContainerAsync, GenericBuildableImage, GenericImage, ImageExt};
use tokio::sync::OnceCell;

pub mod keys;
pub mod session;

/// Result type of test helpers and tests.
pub type TestResult<T = ()> = Result<T, Box<dyn Error + Send + Sync>>;

/// The only account that can log in.
pub const USER: &str = "cairn";

const IMAGE: &str = "cairn-test-sshd";
const TAG: &str = "latest";
const SSH_PORT: ContainerPort = ContainerPort::Tcp(22);

/// How the server asks for the password.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Auth {
    /// The SSH `password` method.
    #[default]
    Password,
    /// The SSH `keyboard-interactive` method, answered through PAM.
    KeyboardInteractive,
}

/// The host key types that the server offers.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum HostKey {
    #[default]
    Ed25519,
    Rsa,
    Ecdsa,
    /// One key of each of the types above.
    All,
}

/// A host key of a running server.
#[derive(Debug, Clone)]
pub struct ServerKey {
    /// Key type as SSH names it, for example `ssh-ed25519`.
    pub algorithm: String,
    /// Fingerprint as `SHA256:...`.
    pub fingerprint: String,
    /// The type and the key in base64, as `known_hosts` holds them.
    pub public: String,
}

/// What to start. The default is password login with an ed25519 host key.
#[derive(Debug, Clone)]
pub struct SshServerOptions {
    /// Allow login with the generated password.
    pub password_login: bool,
    /// Content of `authorized_keys`; empty means no key is accepted.
    pub authorized_keys: String,
    pub auth: Auth,
    pub host_key: HostKey,
    /// Overrides sshd's `HostKeyAlgorithms`, for example `ssh-rsa` for SHA-1 only.
    pub host_key_algorithms: Option<String>,
    /// The password to use instead of a random one, so that a test can look for
    /// it afterwards. Only used with `password_login`.
    pub password: Option<String>,
    /// The login shell of the user.
    pub shell: &'static str,
    /// The shell fish is there too.
    pub has_fish: bool,
    /// Root can log in as well, with a key of `authorized_keys`.
    pub root_login: bool,
    /// How many channels one connection may have at once.
    pub max_sessions: u32,
}

impl Default for SshServerOptions {
    fn default() -> Self {
        Self {
            password_login: true,
            authorized_keys: String::new(),
            auth: Auth::default(),
            host_key: HostKey::default(),
            host_key_algorithms: None,
            password: None,
            shell: "/bin/bash",
            has_fish: false,
            root_login: false,
            max_sessions: 10,
        }
    }
}

/// A running OpenSSH server.
pub struct SshServer {
    /// Address to connect to.
    pub host: String,
    /// Port to connect to.
    pub port: u16,
    /// Password of [`USER`], new for every server. Empty without password login.
    pub password: String,
    /// Type of the first host key, for example `ssh-ed25519`.
    pub host_key_type: String,
    /// Expected fingerprint of the first host key, as `SHA256:...`.
    pub fingerprint: String,
    /// Every host key, ed25519 first if there is one.
    pub host_keys: Vec<ServerKey>,
    container: ContainerAsync<GenericImage>,
}

impl SshServer {
    /// Builds the image if needed, starts a server, and waits until it listens.
    pub async fn start(options: SshServerOptions) -> TestResult<Self> {
        build_image().await?;

        let password = if options.password_login {
            options.password.unwrap_or_else(random_password)
        } else {
            String::new()
        };
        let auth = match options.auth {
            Auth::Password => "password",
            Auth::KeyboardInteractive => "keyboard-interactive",
        };
        let host_key = match options.host_key {
            HostKey::Ed25519 => "ed25519",
            HostKey::Rsa => "rsa",
            HostKey::Ecdsa => "ecdsa",
            HostKey::All => "all",
        };

        let container = GenericImage::new(IMAGE, TAG)
            .with_wait_for(WaitFor::message_on_stderr("Server listening on"))
            .with_env_var("CAIRN_TEST_PASSWORD", password.as_str())
            .with_env_var("CAIRN_TEST_AUTHORIZED_KEYS", options.authorized_keys)
            .with_env_var("CAIRN_TEST_AUTH", auth)
            .with_env_var("CAIRN_TEST_HOST_KEY", host_key)
            .with_env_var("CAIRN_TEST_SHELL", options.shell)
            .with_env_var("CAIRN_TEST_FISH", if options.has_fish { "1" } else { "" })
            .with_env_var("CAIRN_TEST_ROOT", if options.root_login { "1" } else { "" })
            .with_env_var("CAIRN_TEST_MAX_SESSIONS", options.max_sessions.to_string())
            .with_env_var(
                "CAIRN_TEST_HOST_KEY_ALGORITHMS",
                options.host_key_algorithms.unwrap_or_default(),
            )
            .with_label("cairn.test", "sshd")
            // testcontainers publishes on all interfaces by default.
            .with_host_config_modifier(|host_config| {
                host_config.publish_all_ports = Some(false);
                host_config.port_bindings = Some(HashMap::from([(
                    SSH_PORT.to_string(),
                    Some(vec![PortBinding {
                        host_ip: Some("127.0.0.1".to_owned()),
                        host_port: None,
                    }]),
                )]));
            })
            .start()
            .await?;

        let port = container.get_host_port_ipv4(SSH_PORT).await?;
        let log = String::from_utf8(container.stderr_to_vec().await?)?;
        let publics = log
            .lines()
            .filter_map(|line| line.strip_prefix("host-public-key "));
        let host_keys: Vec<ServerKey> = log
            .lines()
            .filter_map(|line| line.strip_prefix("host-key ")?.split_once(' '))
            .zip(publics)
            .map(|((algorithm, fingerprint), public)| ServerKey {
                algorithm: algorithm.to_owned(),
                fingerprint: fingerprint.trim_end().to_owned(),
                public: public.trim_end().to_owned(),
            })
            .collect();
        let first = host_keys
            .first()
            .ok_or("the server log has no host-key lines")?;

        Ok(Self {
            host: "127.0.0.1".to_owned(),
            port,
            password,
            host_key_type: first.algorithm.clone(),
            fingerprint: first.fingerprint.clone(),
            host_keys,
            container,
        })
    }

    /// Everything the server has logged, including every login attempt.
    pub async fn log(&self) -> TestResult<String> {
        let log = self.container.stderr_to_vec().await?;
        Ok(String::from_utf8_lossy(&log).into_owned())
    }

    /// Stops the server, which closes open connections. The log stays readable.
    pub async fn stop(&self) -> TestResult {
        self.container.stop().await?;
        Ok(())
    }
}

/// Builds the image once per test binary. Docker's cache makes this quick when
/// the files in `tests/sshd` have not changed.
async fn build_image() -> TestResult {
    static BUILT: OnceCell<()> = OnceCell::const_new();

    BUILT
        .get_or_try_init(|| async {
            let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/sshd");
            // The returned image is rebuilt by name in `start`.
            let _image = GenericBuildableImage::new(IMAGE, TAG)
                .with_dockerfile(format!("{dir}/Dockerfile"))
                .with_file(format!("{dir}/entrypoint.sh"), "entrypoint.sh")
                .build_image()
                .await?;
            TestResult::Ok(())
        })
        .await?;
    Ok(())
}

/// A password for one server. `RandomState` is seeded by the operating system,
/// which is enough for a server that only listens on the loopback interface.
fn random_password() -> String {
    let word = |index: u8| RandomState::new().hash_one(index);
    format!("{:016x}{:016x}", word(0), word(1))
}
