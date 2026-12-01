//! Read-only SQLite access for [`crate::Store`].
//!
//! Disk-backed stores use a small pool of strictly read-only connections
//! (`SQLITE_OPEN_READ_ONLY | SQLITE_OPEN_NO_MUTEX`, `Deferred` transactions,
//! `PRAGMA query_only = ON`) so concurrent readers never serialize on a single
//! `Mutex<Connection>` and never acquire SQLite write locks. In-memory stores
//! share one URI-addressed connection through a mutex to preserve SQLite
//! shared-cache semantics.

use {
    crate::{BUSY_TIMEOUT, Error, Table, json},
    moonframe_core::Data,
    rusqlite::{Connection, OpenFlags, OptionalExtension as _, TransactionBehavior},
    std::{
        collections::BTreeMap,
        path::{Path, PathBuf},
        sync::Mutex,
    },
};

/// Maximum number of idle read-only connections kept warm per disk store.
const MAX_IDLE_READERS: usize = 8;

pub(crate) enum Readers {
    // keep-sorted start
    Disk(DiskPool),
    Memory(Mutex<Connection>),
    // keep-sorted end
}

pub(crate) struct DiskPool {
    path: PathBuf,
    idle: Mutex<Vec<Connection>>,
}

impl Readers {
    /// Opens a disk-backed strictly read-only pool, eagerly validating one
    /// connection so open errors surface during [`crate::Store::open`].
    pub(crate) fn open_disk(path: &Path) -> Result<Self, Error> {
        let initial = open_disk_read_only(path)?;
        let mut idle = Vec::with_capacity(MAX_IDLE_READERS);
        idle.push(initial);
        Ok(Self::Disk(DiskPool {
            path: path.to_owned(),
            idle: Mutex::new(idle),
        }))
    }

    /// Wraps a read-only connection to a shared-cache in-memory database.
    pub(crate) fn open_memory(uri: &str) -> Result<Self, Error> {
        let flags = OpenFlags::SQLITE_OPEN_READ_ONLY
            | OpenFlags::SQLITE_OPEN_URI
            | OpenFlags::SQLITE_OPEN_NO_MUTEX;
        let mut connection =
            Connection::open_with_flags(uri, flags).map_err(|source| Error::Open {
                path: PathBuf::from(uri),
                source,
            })?;
        configure_read_only(&mut connection)?;
        Ok(Self::Memory(Mutex::new(connection)))
    }

    pub(crate) fn read(&self, table: Table, key: &str) -> Option<Data> {
        self.with_connection(|connection| read_one(connection, table, key))
            .flatten()
    }

    pub(crate) fn topics(&self) -> BTreeMap<String, Data> {
        self.with_connection(read_topics).unwrap_or_default()
    }

    /// Drops cached idle connections before writer shutdown so this store does
    /// not hold open handles while the writer truncates the WAL.
    pub(crate) fn clear_idle(&self) {
        if let Self::Disk(pool) = self
            && let Ok(mut idle) = pool.idle.lock()
        {
            idle.clear();
        }
    }

    pub(crate) fn with_connection<T>(&self, op: impl FnOnce(&Connection) -> T) -> Option<T> {
        match self {
            Self::Disk(pool) => {
                let connection = pool.checkout()?;
                let result = op(&connection);
                pool.checkin(connection);
                Some(result)
            },
            Self::Memory(mutex) => {
                let connection = mutex.lock().ok()?;
                Some(op(&connection))
            },
        }
    }
}

impl DiskPool {
    fn checkout(&self) -> Option<Connection> {
        if let Ok(mut idle) = self.idle.lock()
            && let Some(connection) = idle.pop()
        {
            return Some(connection);
        }
        match open_disk_read_only(&self.path) {
            Ok(connection) => Some(connection),
            Err(error) => {
                tracing::warn!("cannot open read-only state connection: {error}");
                None
            },
        }
    }

    fn checkin(&self, connection: Connection) {
        if let Ok(mut idle) = self.idle.lock()
            && idle.len() < MAX_IDLE_READERS
        {
            idle.push(connection);
        }
    }
}

fn open_disk_read_only(path: &Path) -> Result<Connection, Error> {
    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let mut connection =
        Connection::open_with_flags(path, flags).map_err(|source| Error::Open {
            path: path.to_owned(),
            source,
        })?;
    configure_read_only(&mut connection)?;
    Ok(connection)
}

fn configure_read_only(connection: &mut Connection) -> Result<(), Error> {
    connection.set_transaction_behavior(TransactionBehavior::Deferred);
    connection
        .busy_timeout(BUSY_TIMEOUT)
        .map_err(|source| Error::Migration { step: 0, source })?;
    connection
        .pragma_update(None, "query_only", "ON")
        .map_err(|source| Error::Migration { step: 0, source })?;
    Ok(())
}

fn read_one(connection: &Connection, table: Table, key: &str) -> Option<Data> {
    let sql = match table {
        Table::State => "SELECT value FROM state WHERE key = ?1",
        Table::Topics => "SELECT value FROM topics WHERE name = ?1",
    };
    let text = connection
        .prepare_cached(sql)
        .and_then(|mut statement| {
            statement
                .query_row([key], |row| row.get::<_, String>(0))
                .optional()
        })
        .inspect_err(|error| tracing::warn!("cannot read {key}: {error}"))
        .ok()??;
    json::from_text(&text)
}

fn read_topics(connection: &Connection) -> BTreeMap<String, Data> {
    let rows = connection
        .prepare_cached("SELECT name, value FROM topics")
        .and_then(|mut statement| {
            statement
                .query_map([], |row| {
                    Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
                })?
                .collect::<Result<Vec<_>, _>>()
        });
    match rows {
        Ok(rows) => rows
            .into_iter()
            .filter_map(|(name, text)| Some((name, json::from_text(&text)?)))
            .collect(),
        Err(error) => {
            tracing::warn!("cannot read topics: {error}");
            BTreeMap::new()
        },
    }
}
