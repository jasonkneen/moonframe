//! Signing in, and the session kept between launches: `session.json`
//! (mode 0600) beside an encrypted SQLite store holding the device's keys.
//! A new sign-in builds its store in a folder of its own and replaces the
//! old session only once it went through, so a mistyped password or a
//! server that is down never costs the keys of the device signed in now.

use std::{
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
    time::Duration,
};

use {
    anyhow::{Context, Result, bail},
    matrix_sdk::{
        Client, authentication::matrix::MatrixSession, config::RequestConfig,
        ruma::api::error::ErrorKind,
    },
    serde::{Deserialize, Serialize},
};

/// What is kept to sign in again without the password.
#[derive(Serialize, Deserialize)]
struct Saved {
    homeserver: String,
    /// Encrypts the SQLite store; made once per sign-in.
    passphrase: String,
    session: MatrixSession,
    /// The store's folder, in the data folder.
    #[serde(default = "first_store")]
    store: String,
}

fn first_store() -> String {
    "store".into()
}

pub struct Paths {
    dir: PathBuf,
    session: PathBuf,
}

impl Paths {
    pub fn new(dir: &Path) -> Self {
        Self {
            dir: dir.to_owned(),
            session: dir.join("session.json"),
        }
    }

    fn saved(&self) -> Option<Saved> {
        serde_json::from_slice(&fs::read(&self.session).ok()?).ok()
    }

    /// Every store folder in the data folder: `store` and `store-<id>`.
    fn stores(&self) -> Vec<PathBuf> {
        let Ok(entries) = fs::read_dir(&self.dir) else {
            return Vec::new();
        };
        entries
            .filter_map(|e| e.ok())
            .map(|e| e.path())
            .filter(|p| {
                p.file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n == "store" || n.starts_with("store-"))
            })
            .collect()
    }

    pub fn has_session(&self) -> bool {
        self.session.is_file()
    }
}

async fn build(homeserver: &str, store: &Path, passphrase: &str) -> Result<Client> {
    Client::builder()
        .server_name_or_homeserver_url(homeserver)
        .sqlite_store(store, Some(passphrase))
        // A few retries, not the default's many: a refused or rate-limited
        // request should reach the user rather than wait for minutes.
        .request_config(RequestConfig::short_retry())
        .build()
        .await
        .with_context(|| format!("could not reach {homeserver}"))
}

/// Signs in with a password on a fresh device, replacing what was saved.
pub async fn login(paths: &Paths, homeserver: &str, user: &str, password: &str) -> Result<Client> {
    if homeserver.trim().is_empty() || user.trim().is_empty() || password.is_empty() {
        bail!("homeserver, user and password are all needed");
    }
    let store = format!("store-{}", random_hex(6)?);
    let folder = paths.dir.join(&store);
    match sign_in(paths, &store, homeserver, user, password).await {
        Ok(client) => {
            // The new session is saved: the stores of earlier ones go.
            for old in paths.stores() {
                if old != folder {
                    let _ = fs::remove_dir_all(old);
                }
            }
            Ok(client)
        },
        Err(error) => {
            let _ = fs::remove_dir_all(&folder);
            Err(error)
        },
    }
}

async fn sign_in(
    paths: &Paths,
    store: &str,
    homeserver: &str,
    user: &str,
    password: &str,
) -> Result<Client> {
    let passphrase = random_hex(32)?;
    let client = build(homeserver.trim(), &paths.dir.join(store), &passphrase).await?;
    let request = client
        .matrix_auth()
        .login_username(user.trim(), password)
        .initial_device_display_name("Chorus")
        .send();
    match tokio::time::timeout(Duration::from_secs(45), request).await {
        Err(_) => bail!(
            "the homeserver did not answer the sign-in in time; it may be limiting sign-in attempts, so try again in a few minutes"
        ),
        Ok(Err(error)) => {
            let limited = matches!(
                error.client_api_error_kind(),
                Some(ErrorKind::LimitExceeded { .. })
            );
            if limited {
                bail!("too many sign-in attempts; the homeserver asks to wait a little");
            }
            return Err(anyhow::Error::new(error).context("sign-in refused"));
        },
        Ok(Ok(_)) => {},
    }
    let session = client
        .matrix_auth()
        .session()
        .context("signed in without a session")?;
    let saved = Saved {
        homeserver: client.homeserver().to_string(),
        passphrase,
        session,
        store: store.to_owned(),
    };
    write_private(&paths.session, &serde_json::to_vec_pretty(&saved)?)?;
    Ok(client)
}

/// Signs in again with the saved session, or `None` when there is none.
pub async fn restore(paths: &Paths) -> Result<Option<Client>> {
    if !paths.has_session() {
        return Ok(None);
    }
    let saved = paths.saved().context("the saved session is unreadable")?;
    let client = build(
        &saved.homeserver,
        &paths.dir.join(&saved.store),
        &saved.passphrase,
    )
    .await?;
    client
        .restore_session(saved.session)
        .await
        .context("the saved session was refused")?;
    Ok(Some(client))
}

/// Drops the saved session and the device's store.
pub fn forget(paths: &Paths) {
    let _ = fs::remove_file(&paths.session);
    for store in paths.stores() {
        let _ = fs::remove_dir_all(store);
    }
}

fn write_private(path: &Path, bytes: &[u8]) -> Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("tmp");
    let mut options = fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut file = options.open(&tmp)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    fs::rename(&tmp, path)?;
    Ok(())
}

fn random_hex(bytes: usize) -> Result<String> {
    let mut buf = vec![0u8; bytes];
    fs::File::open("/dev/urandom")?.read_exact(&mut buf)?;
    Ok(buf.iter().map(|b| format!("{b:02x}")).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_session_file_is_private() {
        let dir = std::env::temp_dir().join(format!("chorus-matrix-test-{}", std::process::id()));
        let file = dir.join("session.json");
        write_private(&file, b"{}").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                fs::metadata(&file).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_failed_sign_in_keeps_the_saved_session() {
        let dir = std::env::temp_dir().join(format!("chorus-matrix-keep-{}", std::process::id()));
        let paths = Paths::new(&dir);
        write_private(&paths.session, br#"{"kept": true}"#).unwrap();
        fs::create_dir_all(dir.join("store-old")).unwrap();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        // Nothing listens on port 9: the sign-in fails.
        let failed = runtime.block_on(login(&paths, "http://127.0.0.1:9", "alice", "pw"));
        assert!(failed.is_err());
        assert_eq!(fs::read(&paths.session).unwrap(), br#"{"kept": true}"#);
        assert_eq!(paths.stores(), vec![dir.join("store-old")]);
        forget(&paths);
        assert!(!paths.has_session() && paths.stores().is_empty());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn passphrases_differ() {
        let a = random_hex(16).unwrap();
        assert_eq!(a.len(), 32);
        assert_ne!(a, random_hex(16).unwrap());
    }
}
