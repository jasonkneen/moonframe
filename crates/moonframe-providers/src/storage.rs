//! The `storage` capability: a provider's own data, kept on this computer
//! across launches, as keys and JSON values in an SQLite file of its own
//! (`<data>/storage/<provider>-<folder digest>.sqlite`). No provider reads
//! another's, nor one of the same name from another package.
//!
//! - `get { key }` answers `{ value }` (null when there is none).
//! - `set { key, value }` keeps any JSON value.
//! - `delete { key }` answers `{ deleted }`.
//! - `keys { prefix?, after?, limit? }` answers `{ keys }`, in order, up to
//!   `limit` (1000 at most) after `after`: page through with the last.
//! - `clear` forgets everything it kept.
//!
//! Keys are up to 512 bytes, values up to 1 MiB as JSON writes them, and a
//! provider keeps up to 64 MiB in all.

use {
    rusqlite::{Connection, OptionalExtension as _, params},
    serde::Deserialize,
    serde_json::{Value, json},
    std::path::PathBuf,
};

const MAX_KEY: usize = 512;
const MAX_VALUE: usize = 1024 * 1024;
pub(crate) const MAX_TOTAL: i64 = 64 * 1024 * 1024;
const MAX_KEYS: usize = 1000;

/// One provider's store, opened at its first call.
pub(crate) struct Storage {
    /// The file, without its extension; none keeps it in memory, for
    /// this run.
    path: Option<PathBuf>,
    db: Option<Connection>,
    #[cfg(test)]
    pub(crate) most: i64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Key {
    key: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Set {
    key: String,
    value: Value,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Keys {
    #[serde(default)]
    prefix: Option<String>,
    #[serde(default)]
    after: Option<String>,
    #[serde(default)]
    limit: Option<usize>,
}

fn args<'a, T: Deserialize<'a>>(method: &str, args: &'a str) -> Result<T, String> {
    serde_json::from_str(args).map_err(|error| format!("`{method}`'s arguments: {error}"))
}

fn key(key: &str) -> Result<(), String> {
    if key.is_empty() || key.len() > MAX_KEY {
        return Err(format!("a key is 1 to {MAX_KEY} bytes"));
    }
    Ok(())
}

fn sql(error: rusqlite::Error) -> String {
    format!("storage: {error}")
}

impl Storage {
    pub(crate) fn new(path: Option<PathBuf>) -> Self {
        Self {
            path,
            db: None,
            #[cfg(test)]
            most: MAX_TOTAL,
        }
    }

    fn most(&self) -> i64 {
        #[cfg(test)]
        return self.most;
        #[cfg(not(test))]
        MAX_TOTAL
    }

    fn db(&mut self) -> Result<&Connection, String> {
        if self.db.is_none() {
            let db = match &self.path {
                Some(path) => {
                    if let Some(dir) = path.parent() {
                        std::fs::create_dir_all(dir)
                            .map_err(|error| format!("storage: {}: {error}", dir.display()))?;
                    }
                    Connection::open(path.with_extension("sqlite")).map_err(sql)?
                },
                None => Connection::open_in_memory().map_err(sql)?,
            };
            db.execute_batch(
                "PRAGMA journal_mode = WAL;
                 CREATE TABLE IF NOT EXISTS kept (key TEXT PRIMARY KEY, value TEXT NOT NULL) WITHOUT ROWID;",
            )
            .map_err(sql)?;
            self.db = Some(db);
        }
        self.db
            .as_ref()
            .ok_or_else(|| "storage: not open".to_owned())
    }

    /// `host_call("storage", method, args)`.
    pub(crate) fn call(&mut self, method: &str, text: &str) -> Result<String, String> {
        let answer = match method {
            "get" => {
                let Key { key: name } = args(method, text)?;
                key(&name)?;
                let value: Option<String> = self
                    .db()?
                    .query_row("SELECT value FROM kept WHERE key = ?1", [&name], |row| {
                        row.get(0)
                    })
                    .optional()
                    .map_err(sql)?;
                let value = match value {
                    Some(text) => serde_json::from_str(&text).map_err(|error| error.to_string())?,
                    None => Value::Null,
                };
                json!({ "value": value })
            },
            "set" => {
                let Set { key: name, value } = args(method, text)?;
                key(&name)?;
                let value = value.to_string();
                if value.len() > MAX_VALUE {
                    return Err(format!("a value is at most {MAX_VALUE} bytes as JSON"));
                }
                let most = self.most();
                let db = self.db()?;
                let others: i64 = db
                    .query_row(
                        "SELECT COALESCE(SUM(LENGTH(CAST(key AS BLOB)) + LENGTH(CAST(value AS BLOB))), 0) FROM kept WHERE key != ?1",
                        [&name],
                        |row| row.get(0),
                    )
                    .map_err(sql)?;
                let size = i64::try_from(name.len() + value.len()).unwrap_or(i64::MAX);
                if others.saturating_add(size) > most {
                    return Err(format!(
                        "storage is full: a provider keeps at most {most} bytes"
                    ));
                }
                db.execute(
                    "INSERT INTO kept (key, value) VALUES (?1, ?2)
                     ON CONFLICT (key) DO UPDATE SET value = excluded.value",
                    params![name, value],
                )
                .map_err(sql)?;
                json!({})
            },
            "delete" => {
                let Key { key: name } = args(method, text)?;
                key(&name)?;
                let deleted = self
                    .db()?
                    .execute("DELETE FROM kept WHERE key = ?1", [&name])
                    .map_err(sql)?;
                json!({ "deleted": deleted > 0 })
            },
            "keys" => {
                let Keys {
                    prefix,
                    after,
                    limit,
                } = args(
                    method,
                    if text.trim().is_empty() {
                        "{}"
                    } else {
                        text
                    },
                )?;
                let limit = i64::try_from(limit.unwrap_or(MAX_KEYS).min(MAX_KEYS)).unwrap_or(0);
                let prefix = prefix.unwrap_or_default();
                let after = after.unwrap_or_default();
                let db = self.db()?;
                let mut query = db
                    .prepare(
                        "SELECT key FROM kept WHERE key > ?1 AND substr(key, 1, length(?2)) = ?2 ORDER BY key LIMIT ?3",
                    )
                    .map_err(sql)?;
                let keys = query
                    .query_map(params![after, prefix, limit], |row| row.get::<_, String>(0))
                    .map_err(sql)?
                    .collect::<Result<Vec<_>, _>>()
                    .map_err(sql)?;
                json!({ "keys": keys })
            },
            "clear" => {
                self.db()?.execute("DELETE FROM kept", []).map_err(sql)?;
                json!({})
            },
            other => {
                return Err(format!(
                    "`storage` has no method `{other}`; it has `get`, `set`, `delete`, `keys` and `clear`"
                ));
            },
        };
        Ok(answer.to_string())
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn call(storage: &mut Storage, method: &str, args: Value) -> Value {
        serde_json::from_str(&storage.call(method, &args.to_string()).unwrap()).unwrap()
    }

    #[test]
    fn values_are_kept_by_key_across_opens() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("storage/chat-0011");
        let mut storage = Storage::new(Some(path.clone()));
        call(
            &mut storage,
            "set",
            json!({ "key": "sync/token", "value": "s72" }),
        );
        call(
            &mut storage,
            "set",
            json!({ "key": "sync/rooms", "value": { "a": [1, 2] } }),
        );
        call(&mut storage, "set", json!({ "key": "user", "value": "me" }));
        call(
            &mut storage,
            "set",
            json!({ "key": "user", "value": "you" }),
        );
        drop(storage);

        let mut storage = Storage::new(Some(path));
        assert_eq!(
            call(&mut storage, "get", json!({ "key": "user" })),
            json!({ "value": "you" })
        );
        assert_eq!(
            call(&mut storage, "get", json!({ "key": "sync/rooms" })),
            json!({ "value": { "a": [1, 2] } })
        );
        assert_eq!(
            call(&mut storage, "get", json!({ "key": "gone" })),
            json!({ "value": null })
        );
        assert_eq!(
            call(&mut storage, "keys", json!({ "prefix": "sync/" })),
            json!({ "keys": ["sync/rooms", "sync/token"] })
        );
        assert_eq!(
            call(
                &mut storage,
                "keys",
                json!({ "after": "sync/rooms", "limit": 1 })
            ),
            json!({ "keys": ["sync/token"] })
        );
        assert_eq!(
            call(&mut storage, "delete", json!({ "key": "user" })),
            json!({ "deleted": true })
        );
        assert_eq!(
            call(&mut storage, "delete", json!({ "key": "user" })),
            json!({ "deleted": false })
        );
        call(&mut storage, "clear", json!({}));
        assert_eq!(call(&mut storage, "keys", json!({})), json!({ "keys": [] }));
    }

    #[test]
    fn keys_values_and_the_whole_are_bounded() {
        let mut storage = Storage::new(None);
        storage.most = 100;
        for (method, args, problem) in [
            ("set", json!({ "key": "", "value": 1 }), "1 to 512"),
            (
                "set",
                json!({ "key": "k".repeat(513), "value": 1 }),
                "1 to 512",
            ),
            (
                "set",
                json!({ "key": "big", "value": "x".repeat(MAX_VALUE) }),
                "at most",
            ),
            (
                "set",
                json!({ "key": "k", "value": "x".repeat(200) }),
                "storage is full",
            ),
            ("get", json!({ "name": "k" }), "unknown field"),
            ("drop", json!({}), "has no method `drop`"),
        ] {
            let error = storage.call(method, &args.to_string()).unwrap_err();
            assert!(error.contains(problem), "{method} {args}: {error}");
        }
        call(
            &mut storage,
            "set",
            json!({ "key": "k", "value": "x".repeat(50) }),
        );
        // Replacing a value counts the new one, not both.
        call(
            &mut storage,
            "set",
            json!({ "key": "k", "value": "y".repeat(80) }),
        );
    }
}
