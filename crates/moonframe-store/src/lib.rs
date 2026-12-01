//! What the app remembers between runs, in SQLite: each mod's and each
//! instance's state, and the topics mods publish. The schema grows by
//! numbered migrations ([`MIGRATIONS`]), recorded in SQLite's
//! `user_version`, so an update upgrades the file it finds. A file from a
//! newer app is opened read-only rather than changed under it.
//!
//! Reads run on strictly read-only connections (`SQLITE_OPEN_READ_ONLY`,
//! `PRAGMA query_only = ON`). Writes go to a thread of their own, which keeps
//! only the latest value of each key, writes them in one transaction under
//! `PRAGMA synchronous = NORMAL`, and checkpoints the WAL when idle or large.

// keep-sorted start
mod json;
mod reader;
mod writer;
// keep-sorted end

use {
    crate::{
        reader::Readers,
        writer::{DROP_SHUTDOWN_TIMEOUT, Write, Writer},
    },
    moonframe_core::Data,
    rusqlite::{Connection, ErrorCode, OpenFlags, TransactionBehavior},
    std::{
        collections::BTreeMap,
        path::{Path, PathBuf},
        sync::atomic::{AtomicUsize, Ordering},
        thread,
        time::{Duration, Instant},
    },
};

/// SQLite busy timeout used for normal reads, writes, and migrations.
pub(crate) const BUSY_TIMEOUT: Duration = Duration::from_secs(5);
/// Deadline for retrying `SQLITE_BUSY` / `SQLITE_LOCKED` during cold WAL open.
const WAL_OPEN_TIMEOUT: Duration = Duration::from_secs(10);
/// Sleep between retries when racing on simultaneous cold WAL open.
const WAL_RETRY_DELAY: Duration = Duration::from_millis(5);

/// The schema, one step per migration, in order. Only ever append: a
/// shipped step must never change, since files already ran it.
pub const MIGRATIONS: &[&str] = &[
    // 1: the state of each mod and instance, by key, as JSON.
    "CREATE TABLE state (
        key        TEXT PRIMARY KEY,
        value      TEXT NOT NULL,
        updated_at INTEGER NOT NULL
    );",
    // 2: the last value published on each topic, as JSON.
    "CREATE TABLE topics (
        name       TEXT PRIMARY KEY,
        value      TEXT NOT NULL,
        updated_at INTEGER NOT NULL
    );",
];

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("cannot open the state database {path}: {source}")]
    Open {
        path: PathBuf,
        source: rusqlite::Error,
    },
    #[error("cannot create {path}: {source}")]
    Folder {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("migration {step} failed: {source}")]
    Migration {
        step: usize,
        source: rusqlite::Error,
    },
    #[error("cannot start the writer: {0}")]
    Thread(std::io::Error),
}

/// Which table a value lives in.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Table {
    State,
    Topics,
}

pub struct Store {
    readers: Readers,
    writer: Option<Writer>,
}

impl Store {
    /// Opens (or creates) the database at `path` and brings its schema up to
    /// date.
    pub fn open(path: &Path) -> Result<Self, Error> {
        if let Some(folder) = path.parent() {
            std::fs::create_dir_all(folder).map_err(|source| Error::Folder {
                path: folder.to_owned(),
                source,
            })?;
        }
        let writer_flags = OpenFlags::SQLITE_OPEN_READ_WRITE
            | OpenFlags::SQLITE_OPEN_CREATE
            | OpenFlags::SQLITE_OPEN_NO_MUTEX;
        let mut connection =
            Connection::open_with_flags(path, writer_flags).map_err(|source| Error::Open {
                path: path.to_owned(),
                source,
            })?;
        let newer = prepare(&mut connection, true)?;
        if newer {
            tracing::warn!(
                "{} was written by a newer app; reading it without saving",
                path.display()
            );
            drop(connection);
            return Ok(Self {
                readers: Readers::open_disk(path)?,
                writer: None,
            });
        }
        let readers = Readers::open_disk(path)?;
        let writer = Writer::start(connection)?;
        Ok(Self {
            readers,
            writer: Some(writer),
        })
    }

    /// A database in memory, gone when dropped: for tests.
    pub fn in_memory() -> Result<Self, Error> {
        // Two connections must share one in-memory database.
        let name = format!(
            "file:moonframe-{}?mode=memory&cache=shared",
            NEXT.fetch_add(1, Ordering::Relaxed)
        );
        let writer_flags = OpenFlags::SQLITE_OPEN_READ_WRITE
            | OpenFlags::SQLITE_OPEN_CREATE
            | OpenFlags::SQLITE_OPEN_URI
            | OpenFlags::SQLITE_OPEN_NO_MUTEX;
        let mut connection =
            Connection::open_with_flags(&name, writer_flags).map_err(|source| Error::Open {
                path: PathBuf::from(&name),
                source,
            })?;
        prepare(&mut connection, false)?;
        let readers = Readers::open_memory(&name)?;
        let writer = Writer::start(connection)?;
        Ok(Self {
            readers,
            writer: Some(writer),
        })
    }

    /// Whether it saves: false for a file a newer app wrote.
    pub fn writable(&self) -> bool {
        self.writer.is_some()
    }

    /// The saved state at `key`, such as `mod:explorer`.
    pub fn state(&self, key: &str) -> Option<Data> {
        self.readers.read(Table::State, key)
    }

    /// Saves `value` at `key`, after anything saved before it.
    pub fn save_state(&self, key: &str, value: &Data) {
        self.send(Write::Set(
            Table::State,
            key.to_owned(),
            json::to_text(value),
        ));
    }

    pub fn forget_state(&self, key: &str) {
        self.send(Write::Delete(Table::State, key.to_owned()));
    }

    /// Every topic's last value.
    pub fn topics(&self) -> BTreeMap<String, Data> {
        self.readers.topics()
    }

    pub fn save_topic(&self, name: &str, value: &Data) {
        self.send(Write::Set(
            Table::Topics,
            name.to_owned(),
            json::to_text(value),
        ));
    }

    /// Waits until everything saved so far is written.
    pub fn flush(&self) {
        if let Some(writer) = &self.writer {
            writer.flush();
        }
    }

    fn send(&self, write: Write) {
        if let Some(writer) = &self.writer {
            writer.send(write);
        }
    }

    #[cfg(test)]
    pub(crate) fn shutdown_with_timeout(&mut self, timeout: Duration) -> bool {
        self.readers.clear_idle();
        match self.writer.take() {
            Some(mut writer) => writer.shutdown(timeout),
            None => true,
        }
    }

    #[cfg(test)]
    pub(crate) fn writer_pragmas(&self) -> Option<(i64, i64)> {
        let writer = self.writer.as_ref()?;
        let (tx, rx) = std::sync::mpsc::channel();
        writer.send(Write::InspectPragmas(tx));
        rx.recv().ok()
    }

    #[cfg(test)]
    pub(crate) fn passive_checkpoint_count(&self) -> u64 {
        self.writer
            .as_ref()
            .map_or(0, Writer::passive_checkpoint_count)
    }
}

impl Drop for Store {
    fn drop(&mut self) {
        self.readers.clear_idle();
        if let Some(mut writer) = self.writer.take() {
            writer.shutdown(DROP_SHUTDOWN_TIMEOUT);
        }
    }
}

static NEXT: AtomicUsize = AtomicUsize::new(0);

fn is_busy(error: &rusqlite::Error) -> bool {
    matches!(
        error.sqlite_error_code(),
        Some(ErrorCode::DatabaseBusy | ErrorCode::DatabaseLocked)
    )
}

fn read_user_version(connection: &Connection) -> rusqlite::Result<usize> {
    let deadline = Instant::now() + WAL_OPEN_TIMEOUT;
    loop {
        match connection.pragma_query_value::<i64, _>(None, "user_version", |row| row.get(0)) {
            Ok(version) => return Ok(usize::try_from(version).unwrap_or(0)),
            Err(error) if is_busy(&error) && Instant::now() < deadline => {
                thread::sleep(WAL_RETRY_DELAY);
            },
            Err(error) => return Err(error),
        }
    }
}

/// Enable WAL mode without failing on simultaneous first-open races, where
/// SQLite returns `SQLITE_BUSY` immediately instead of waiting `busy_timeout`.
fn enable_wal(connection: &Connection) -> rusqlite::Result<()> {
    let deadline = Instant::now() + WAL_OPEN_TIMEOUT;
    loop {
        match connection.pragma_query_value::<String, _>(None, "journal_mode", |row| row.get(0)) {
            Ok(mode) if mode.eq_ignore_ascii_case("wal") => return Ok(()),
            Ok(_) => {},
            Err(error) if is_busy(&error) && Instant::now() < deadline => {
                thread::sleep(WAL_RETRY_DELAY);
                continue;
            },
            Err(error) => return Err(error),
        }
        match connection.pragma_update(None, "journal_mode", "WAL") {
            Ok(()) => return Ok(()),
            Err(error) if is_busy(&error) && Instant::now() < deadline => {
                thread::sleep(WAL_RETRY_DELAY);
            },
            Err(error) => return Err(error),
        }
    }
}

fn run_migrations(connection: &mut Connection) -> Result<bool, Error> {
    let deadline = Instant::now() + WAL_OPEN_TIMEOUT;
    loop {
        match connection.transaction_with_behavior(TransactionBehavior::Immediate) {
            Ok(transaction) => {
                let current: i64 = transaction
                    .pragma_query_value(None, "user_version", |row| row.get(0))
                    .map_err(|source| Error::Migration { step: 0, source })?;
                let current = usize::try_from(current).unwrap_or(0);
                if current > MIGRATIONS.len() {
                    return Ok(true);
                }
                if current < MIGRATIONS.len() {
                    for (index, sql) in MIGRATIONS.iter().enumerate().skip(current) {
                        let step = index + 1;
                        transaction
                            .execute_batch(sql)
                            .map_err(|source| Error::Migration { step, source })?;
                        transaction
                            .pragma_update(
                                None,
                                "user_version",
                                i64::try_from(step).unwrap_or(i64::MAX),
                            )
                            .map_err(|source| Error::Migration { step, source })?;
                    }
                    transaction.commit().map_err(|source| Error::Migration {
                        step: MIGRATIONS.len(),
                        source,
                    })?;
                }
                return Ok(false);
            },
            Err(error) if is_busy(&error) && Instant::now() < deadline => {
                thread::sleep(WAL_RETRY_DELAY);
            },
            Err(source) => return Err(Error::Migration { step: 1, source }),
        }
    }
}

/// Sets the connection up and runs the migrations it lacks. Returns whether
/// the file is from a newer app, which it leaves as it is.
fn prepare(connection: &mut Connection, use_wal: bool) -> Result<bool, Error> {
    let migration = |step: usize| move |source| Error::Migration { step, source };
    connection
        .busy_timeout(BUSY_TIMEOUT)
        .map_err(migration(0))?;
    let version = read_user_version(connection).map_err(migration(0))?;
    if version > MIGRATIONS.len() {
        return Ok(true);
    }
    if use_wal {
        // Writes from the writer and reads from read-only connections can overlap.
        enable_wal(connection).map_err(migration(0))?;
    }
    connection
        .pragma_update(None, "synchronous", "NORMAL")
        .map_err(migration(0))?;
    if version < MIGRATIONS.len() {
        return run_migrations(connection);
    }
    Ok(false)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests;

impl moonframe_core::Persist for Store {
    fn state(&self, key: &str) -> Option<Data> {
        Store::state(self, key)
    }

    fn save_state(&self, key: &str, value: &Data) {
        Store::save_state(self, key, value);
    }

    fn topics(&self) -> BTreeMap<String, Data> {
        Store::topics(self)
    }

    fn save_topic(&self, name: &str, value: &Data) {
        Store::save_topic(self, name, value);
    }

    fn flush(&self) {
        Store::flush(self);
    }
}
