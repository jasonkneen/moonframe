//! The `secrets` capability: a provider's own sign-in secrets (tokens,
//! passwords a mod handed it), kept where the app keeps its own: the macOS
//! login Keychain in a signed release, the Linux Secret Service, Windows
//! Credential Manager, or, in a macOS development build, a private `0600`
//! file (`<data>/secrets`). One entry per provider and folder, so no
//! provider reads another's, nor one of the same name from another package.
//!
//! - `get { name }` answers `{ value }` (null when there is none).
//! - `set { name, value }` keeps a string.
//! - `delete { name }` answers `{ deleted }`.
//! - `names` answers `{ names }`.
//!
//! A provider keeps up to 64 KiB of secrets in all. Nothing here is logged,
//! and errors never carry a value.

use {
    herdr_credentials::{Store, file, keyring_read, keyring_save},
    secrecy::{ExposeSecret as _, SecretString},
    serde::Deserialize,
    serde_json::{Map, Value, json},
    std::{ffi::CString, path::PathBuf},
};

/// The keyring service every provider's entry is under; the account is
/// the provider's slot.
const SERVICE: &str = "Moonframe provider secrets";
/// Longest name.
const MAX_NAME: usize = 128;

/// One provider's secrets.
pub(crate) struct Secrets {
    /// Kept for this run only, in a run without a data folder (one that
    /// keeps nothing of the user's, such as `--no-user`).
    memory: Option<Map<String, Value>>,
    store: Store,
    /// Its entry: the keyring's account, and the private file's name.
    slot: String,
    /// Where the private file goes, when that is the store.
    dir: Option<PathBuf>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Name {
    name: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Set {
    name: String,
    value: String,
}

/// A record this app wrote: a JSON object, within the size a store keeps.
fn validate(record: &SecretString) -> Result<(), herdr_credentials::Error> {
    let text = record.expose_secret();
    if text.len() > herdr_credentials::LIMIT
        || !serde_json::from_str::<Value>(text).is_ok_and(|value| value.is_object())
    {
        return Err(herdr_credentials::Error::Policy);
    }
    Ok(())
}

impl Secrets {
    /// Its secrets in the system's store, or in memory for this run when
    /// there is no data folder (`dir`).
    pub(crate) fn new(slot: &str, dir: Option<PathBuf>) -> Self {
        let in_memory = dir.is_none();
        let mut secrets = Self::with_store(Store::for_policy(false), slot, dir);
        if in_memory {
            secrets.memory = Some(Map::new());
        }
        secrets
    }

    pub(crate) fn with_store(store: Store, slot: &str, dir: Option<PathBuf>) -> Self {
        Self {
            memory: None,
            store,
            slot: slot.to_owned(),
            dir,
        }
    }

    fn file(&self) -> Result<(PathBuf, CString), String> {
        let dir = self
            .dir
            .clone()
            .ok_or_else(|| "secrets: this app keeps no folder for them".to_owned())?;
        let name = CString::new(format!("{}.json", self.slot))
            .map_err(|_| "secrets: a provider's name cannot name a file".to_owned())?;
        Ok((dir, name))
    }

    /// Every secret it keeps, by name.
    fn read(&self) -> Result<Map<String, Value>, String> {
        if let Some(memory) = &self.memory {
            return Ok(memory.clone());
        }
        let unreadable =
            |_| "secrets: the keyring could not be read; unlock it and try again".to_owned();
        let record = match self.store {
            Store::Keyring => keyring_read(SERVICE, &self.slot).map_err(unreadable)?,
            Store::File => {
                let (dir, name) = self.file()?;
                std::fs::create_dir_all(&dir).map_err(|error| format!("secrets: {error}"))?;
                file::read_checked(&dir, &name, validate).map_err(unreadable)?
            },
            Store::Environment => return Err(no_store()),
        };
        Ok(match record {
            Some(record) => match serde_json::from_str(record.expose_secret()) {
                Ok(Value::Object(secrets)) => secrets,
                _ => Map::new(),
            },
            None => Map::new(),
        })
    }

    /// Keeps `secrets`, or forgets the entry when there are none.
    fn write(&mut self, secrets: &Map<String, Value>) -> Result<(), String> {
        let record = (!secrets.is_empty())
            .then(|| SecretString::from(Value::Object(secrets.clone()).to_string()));
        if let Some(record) = &record {
            validate(record).map_err(|_| {
                format!(
                    "secrets: a provider keeps at most {} bytes of them",
                    herdr_credentials::LIMIT
                )
            })?;
        }
        if let Some(memory) = &mut self.memory {
            *memory = secrets.clone();
            return Ok(());
        }
        let unwritable =
            |_| "secrets: the keyring refused the change; unlock it and try again".to_owned();
        match self.store {
            Store::Keyring => keyring_save(
                SERVICE,
                "Moonframe provider secrets",
                record.as_ref(),
                &self.slot,
            )
            .map_err(unwritable),
            Store::File => {
                let (dir, name) = self.file()?;
                std::fs::create_dir_all(&dir).map_err(|error| format!("secrets: {error}"))?;
                file::store_checked(&dir, &name, record.as_ref(), true, validate)
                    .map_err(unwritable)
            },
            Store::Environment => Err(no_store()),
        }
    }

    /// `host_call("secrets", method, args)`.
    pub(crate) fn call(&mut self, method: &str, text: &str) -> Result<String, String> {
        let parse = |text: &str| -> Result<Value, String> {
            serde_json::from_str(if text.trim().is_empty() {
                "{}"
            } else {
                text
            })
            .map_err(|error| format!("`{method}`'s arguments: {error}"))
        };
        let named = |name: &str| {
            if name.is_empty() || name.len() > MAX_NAME {
                Err(format!("a secret's name is 1 to {MAX_NAME} bytes"))
            } else {
                Ok(())
            }
        };
        let answer = match method {
            "get" => {
                let Name { name } =
                    serde_json::from_value(parse(text)?).map_err(|error| error.to_string())?;
                named(&name)?;
                json!({ "value": self.read()?.get(&name).cloned().unwrap_or(Value::Null) })
            },
            "set" => {
                let Set { name, value } =
                    serde_json::from_value(parse(text)?).map_err(|error| error.to_string())?;
                named(&name)?;
                let mut secrets = self.read()?;
                secrets.insert(name, Value::String(value));
                self.write(&secrets)?;
                json!({})
            },
            "delete" => {
                let Name { name } =
                    serde_json::from_value(parse(text)?).map_err(|error| error.to_string())?;
                named(&name)?;
                let mut secrets = self.read()?;
                let deleted = secrets.remove(&name).is_some();
                if deleted {
                    self.write(&secrets)?;
                }
                json!({ "deleted": deleted })
            },
            "names" => json!({ "names": self.read()?.keys().collect::<Vec<_>>() }),
            other => {
                return Err(format!(
                    "`secrets` has no method `{other}`; it has `get`, `set`, `delete` and `names`"
                ));
            },
        };
        Ok(answer.to_string())
    }
}

fn no_store() -> String {
    "secrets: this system has no keyring this app can keep them in".to_owned()
}

#[cfg(all(test, unix))]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn call(secrets: &mut Secrets, method: &str, args: Value) -> Value {
        serde_json::from_str(&secrets.call(method, &args.to_string()).unwrap()).unwrap()
    }

    #[test]
    fn a_providers_secrets_are_its_own_and_kept() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("secrets");
        let mut chat = Secrets::with_store(Store::File, "chat-00aa", Some(folder.clone()));
        call(
            &mut chat,
            "set",
            json!({ "name": "token", "value": "s3cret" }),
        );
        call(&mut chat, "set", json!({ "name": "user", "value": "me" }));
        let mut again = Secrets::with_store(Store::File, "chat-00aa", Some(folder.clone()));
        assert_eq!(
            call(&mut again, "get", json!({ "name": "token" })),
            json!({ "value": "s3cret" })
        );
        assert_eq!(
            call(&mut again, "names", json!({})),
            json!({ "names": ["token", "user"] })
        );
        let mut other = Secrets::with_store(Store::File, "chat-00bb", Some(folder.clone()));
        assert_eq!(
            call(&mut other, "get", json!({ "name": "token" })),
            json!({ "value": null }),
            "another package's provider of the same name"
        );
        assert_eq!(
            call(&mut again, "delete", json!({ "name": "token" })),
            json!({ "deleted": true })
        );
        call(&mut again, "delete", json!({ "name": "user" }));
        assert!(
            !folder.join("chat-00aa.json").exists(),
            "an empty record is forgotten"
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            call(&mut chat, "set", json!({ "name": "token", "value": "x" }));
            let mode = std::fs::metadata(folder.join("chat-00aa.json"))
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o600);
        }
    }

    #[test]
    fn errors_never_carry_a_value_and_the_whole_is_bounded() {
        let dir = tempfile::tempdir().unwrap();
        let mut secrets = Secrets::with_store(Store::File, "p-1", Some(dir.path().to_owned()));
        let big = "v".repeat(herdr_credentials::LIMIT);
        let error = secrets
            .call("set", &json!({ "name": "big", "value": big }).to_string())
            .unwrap_err();
        assert!(
            error.contains("at most") && !error.contains("vvv"),
            "{error}"
        );
        for (method, args, problem) in [
            ("get", json!({ "name": "" }), "1 to 128"),
            ("set", json!({ "name": "a", "value": 1 }), "invalid type"),
            ("list", json!({}), "has no method"),
        ] {
            let error = secrets.call(method, &args.to_string()).unwrap_err();
            assert!(error.contains(problem), "{method}: {error}");
        }
        // A run without a data folder keeps them for itself alone.
        let mut private = Secrets::new("p-1", None);
        call(
            &mut private,
            "set",
            json!({ "name": "token", "value": "t" }),
        );
        assert_eq!(
            call(&mut private, "get", json!({ "name": "token" })),
            json!({ "value": "t" })
        );
        let error = private
            .call(
                "set",
                &json!({ "name": "big", "value": "v".repeat(herdr_credentials::LIMIT) })
                    .to_string(),
            )
            .unwrap_err();
        assert!(error.contains("at most"), "kept in memory or not: {error}");
        let mut next = Secrets::new("p-1", None);
        assert_eq!(
            call(&mut next, "get", json!({ "name": "token" })),
            json!({ "value": null })
        );
        let mut nowhere = Secrets::with_store(Store::Environment, "p-1", None);
        assert!(
            nowhere
                .call("names", "{}")
                .unwrap_err()
                .contains("no keyring")
        );
    }
}
