//! Dedicated coalescing SQLite writer thread with explicit WAL checkpointing.
//!
//! Disables SQLite's `wal_autocheckpoint` so commits never unexpectedly pay a
//! checkpoint fsync. Instead, the writer runs non-blocking
//! `PRAGMA wal_checkpoint(PASSIVE)` when idle or once the WAL reaches its byte
//! threshold, and executes a zero-wait `PRAGMA wal_checkpoint(TRUNCATE)` (with
//! passive fallback) on clean shutdown.

#[cfg(test)]
use std::sync::atomic::{AtomicU64, Ordering};
use {
    crate::{BUSY_TIMEOUT, Error, Table},
    rusqlite::{Connection, TransactionBehavior, params},
    std::{
        collections::BTreeMap,
        path::{Path, PathBuf},
        sync::{
            Arc, Condvar, Mutex,
            mpsc::{self, Receiver, RecvTimeoutError, Sender},
        },
        thread::{self, JoinHandle},
        time::{Duration, Instant, SystemTime, UNIX_EPOCH},
    },
};

/// Wait this long after going idle before running a passive WAL checkpoint.
pub(crate) const IDLE_CHECKPOINT_DELAY: Duration = Duration::from_millis(100);
/// Stat the WAL file after this many committed batches.
const WAL_STAT_INTERVAL_COMMITS: u64 = 4;
/// Also stat the WAL file immediately after a large payload batch.
const WAL_STAT_INTERVAL_BYTES: usize = 256 * 1024;
/// Trigger a passive WAL checkpoint once the WAL file reaches 3 MiB.
pub(crate) const WAL_CHECKPOINT_BYTES: u64 = 3 * 1024 * 1024;
/// Bounded wait when [`crate::Store`] is dropped so shutdown never hangs.
pub(crate) const DROP_SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(2);

/// Minimum per-commit WAL page overhead used to track growth across reused WAL space.
const WAL_COMMIT_PAGE_BYTES: u64 = 4096;

pub(crate) enum Write {
    // keep-sorted start
    Delete(Table, String),
    /// Answers once everything sent before it is written.
    Flush(Sender<()>),
    #[cfg(test)]
    InspectPragmas(Sender<(i64, i64)>),
    Set(Table, String, String),
    // keep-sorted end
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
struct WalCheckpoint {
    busy: i64,
    log_frames: i64,
    checkpointed_frames: i64,
}

#[derive(Clone, Copy)]
enum CheckpointMode {
    // keep-sorted start
    Passive,
    Truncate,
    // keep-sorted end
}

impl CheckpointMode {
    fn sql(self) -> &'static str {
        match self {
            Self::Passive => "PRAGMA wal_checkpoint(PASSIVE)",
            Self::Truncate => "PRAGMA wal_checkpoint(TRUNCATE)",
        }
    }
}

struct ShutdownState {
    finished: Mutex<bool>,
    done: Condvar,
    #[cfg(test)]
    passive_checkpoints: AtomicU64,
}

pub(crate) struct Writer {
    sender: Option<Sender<Write>>,
    shutdown: Arc<ShutdownState>,
    thread: Option<JoinHandle<()>>,
}

impl Writer {
    pub(crate) fn start(connection: Connection) -> Result<Self, Error> {
        connection
            .busy_timeout(BUSY_TIMEOUT)
            .map_err(|source| Error::Migration { step: 0, source })?;
        connection
            .pragma_update(None, "synchronous", "NORMAL")
            .map_err(|source| Error::Migration { step: 0, source })?;
        let (sender, writes) = mpsc::channel();
        let shutdown = Arc::new(ShutdownState {
            finished: Mutex::new(false),
            done: Condvar::new(),
            #[cfg(test)]
            passive_checkpoints: AtomicU64::new(0),
        });
        let worker_shutdown = Arc::clone(&shutdown);
        let thread = thread::Builder::new()
            .name("state-writer".into())
            .spawn(move || run_writer(connection, &writes, &worker_shutdown))
            .map_err(Error::Thread)?;
        Ok(Self {
            sender: Some(sender),
            shutdown,
            thread: Some(thread),
        })
    }

    pub(crate) fn send(&self, write: Write) {
        if let Some(sender) = &self.sender {
            let _ = sender.send(write);
        }
    }

    pub(crate) fn flush(&self) {
        let Some(sender) = &self.sender else {
            return;
        };
        let (done, wait) = mpsc::channel();
        if sender.send(Write::Flush(done)).is_ok() {
            let _ = wait.recv();
        }
    }

    /// Closes the write channel, waits up to `timeout` for queued writes and
    /// the shutdown WAL truncate checkpoint to finish, and joins the thread if
    /// it completed in time (detaching otherwise so callers never hang).
    pub(crate) fn shutdown(&mut self, timeout: Duration) -> bool {
        self.sender.take();
        let deadline = Instant::now() + timeout;
        let mut finished = self
            .shutdown
            .finished
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        while !*finished {
            let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
                break;
            };
            let (guard, wait) = self
                .shutdown
                .done
                .wait_timeout(finished, remaining)
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            finished = guard;
            if wait.timed_out() {
                break;
            }
        }
        let completed = *finished;
        drop(finished);
        if let Some(handle) = self.thread.take() {
            if completed {
                let _ = handle.join();
            } else {
                tracing::warn!(
                    timeout_ms = timeout.as_millis(),
                    "state writer did not finish within shutdown timeout; detaching"
                );
            }
        }
        completed
    }

    #[cfg(test)]
    pub(crate) fn passive_checkpoint_count(&self) -> u64 {
        self.shutdown.passive_checkpoints.load(Ordering::Acquire)
    }
}

/// The writer thread: takes every write waiting, keeps the last of each key,
/// and writes them in one transaction.
fn run_writer(mut connection: Connection, writes: &Receiver<Write>, shutdown: &ShutdownState) {
    if let Err(error) = connection.pragma_update(None, "wal_autocheckpoint", 0i64) {
        tracing::warn!("could not disable wal_autocheckpoint on state writer: {error}");
    }
    let wal_path = connection
        .path()
        .filter(|path| !path.is_empty())
        .map(|path| PathBuf::from(format!("{path}-wal")));

    let mut dirty_commits = 0u64;
    let mut commits_since_stat = 0u64;
    let mut bytes_since_stat = 0usize;
    let mut bytes_since_checkpoint = 0u64;
    let mut last_checkpoint_wal_len = 0u64;
    let mut pending_wrap = false;

    loop {
        let first = if dirty_commits > 0
            && let Some(path) = &wal_path
        {
            match writes.recv_timeout(IDLE_CHECKPOINT_DELAY) {
                Ok(write) => write,
                Err(RecvTimeoutError::Timeout) => {
                    if let Some(cp) = run_passive_checkpoint(&connection, shutdown) {
                        if cp.checkpointed_frames >= cp.log_frames {
                            pending_wrap = false;
                            bytes_since_checkpoint = 0;
                            commits_since_stat = 0;
                            bytes_since_stat = 0;
                            last_checkpoint_wal_len = wal_file_len(path);
                        } else {
                            pending_wrap = true;
                        }
                    }
                    // Sleep fully until the next write rather than polling while idle.
                    dirty_commits = 0;
                    continue;
                },
                Err(RecvTimeoutError::Disconnected) => break,
            }
        } else {
            match writes.recv() {
                Ok(write) => write,
                Err(_) => break,
            }
        };

        let mut latest: BTreeMap<(Table, String), Option<String>> = BTreeMap::new();
        let mut done = Vec::new();
        #[cfg(test)]
        let mut pragma_queries = Vec::new();
        for write in std::iter::once(first).chain(writes.try_iter()) {
            match write {
                Write::Set(table, key, value) => {
                    latest.insert((table, key), Some(value));
                },
                Write::Delete(table, key) => {
                    latest.insert((table, key), None);
                },
                Write::Flush(answer) => done.push(answer),
                #[cfg(test)]
                Write::InspectPragmas(answer) => pragma_queries.push(answer),
            }
        }

        let batch_bytes: usize = latest
            .iter()
            .map(|((_, key), value)| key.len() + value.as_ref().map_or(0, String::len))
            .sum();

        let committed = if latest.is_empty() {
            false
        } else {
            match commit(&mut connection, &latest) {
                Ok(()) => true,
                Err(error) => {
                    tracing::warn!("cannot save state: {error}");
                    false
                },
            }
        };

        for answer in done {
            let _ = answer.send(());
        }
        #[cfg(test)]
        for answer in pragma_queries {
            let sync: i64 = connection
                .pragma_query_value(None, "synchronous", |row| row.get(0))
                .unwrap_or(-1);
            let auto_cp: i64 = connection
                .pragma_query_value(None, "wal_autocheckpoint", |row| row.get(0))
                .unwrap_or(-1);
            let _ = answer.send((sync, auto_cp));
        }

        if committed {
            dirty_commits += 1;
            commits_since_stat += 1;
            bytes_since_stat = bytes_since_stat.saturating_add(batch_bytes);
            let estimated_wal = u64::try_from(batch_bytes)
                .unwrap_or(u64::MAX)
                .saturating_add(WAL_COMMIT_PAGE_BYTES);
            bytes_since_checkpoint = bytes_since_checkpoint.saturating_add(estimated_wal);
        }

        if let Some(path) = &wal_path {
            let should_checkpoint = if pending_wrap {
                if commits_since_stat >= WAL_STAT_INTERVAL_COMMITS {
                    commits_since_stat = 0;
                    bytes_since_stat = 0;
                    true
                } else {
                    false
                }
            } else if bytes_since_checkpoint >= WAL_CHECKPOINT_BYTES {
                commits_since_stat = 0;
                bytes_since_stat = 0;
                true
            } else if commits_since_stat >= WAL_STAT_INTERVAL_COMMITS
                || bytes_since_stat >= WAL_STAT_INTERVAL_BYTES
            {
                commits_since_stat = 0;
                bytes_since_stat = 0;
                let wal_len = wal_file_len(path);
                if wal_len < last_checkpoint_wal_len {
                    last_checkpoint_wal_len = wal_len;
                }
                // PASSIVE leaves the WAL file allocated for reuse, so only
                // trigger on physical size when the file actually grew past
                // the size left by the last completed checkpoint.
                wal_len >= WAL_CHECKPOINT_BYTES && wal_len > last_checkpoint_wal_len
            } else {
                false
            };

            if should_checkpoint && let Some(cp) = run_passive_checkpoint(&connection, shutdown) {
                if cp.checkpointed_frames >= cp.log_frames {
                    dirty_commits = 0;
                    pending_wrap = false;
                    bytes_since_checkpoint = 0;
                    last_checkpoint_wal_len = wal_file_len(path);
                } else {
                    pending_wrap = true;
                }
            }
        }
    }

    if wal_path.is_some()
        && let Err(error) = wal_checkpoint_truncate_nowait(&connection)
    {
        tracing::warn!("state writer shutdown WAL truncate checkpoint failed: {error}");
    }

    // Drop the SQLite connection before signaling completion so the file
    // handle is fully released by the time shutdown returns.
    drop(connection);

    let mut finished = shutdown
        .finished
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    *finished = true;
    drop(finished);
    shutdown.done.notify_all();
}

fn commit(
    connection: &mut Connection,
    latest: &BTreeMap<(Table, String), Option<String>>,
) -> rusqlite::Result<()> {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| {
            i64::try_from(since.as_secs()).unwrap_or(i64::MAX)
        });
    let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
    for ((table, key), value) in latest {
        match (table, value) {
            (Table::State, Some(value)) => {
                let mut stmt = transaction.prepare_cached(
                    "INSERT INTO state (key, value, updated_at) VALUES (?1, ?2, ?3)
                     ON CONFLICT(key) DO UPDATE SET value = ?2, updated_at = ?3",
                )?;
                stmt.execute(params![key, value, now])?;
            },
            (Table::State, None) => {
                let mut stmt = transaction.prepare_cached("DELETE FROM state WHERE key = ?1")?;
                stmt.execute([key])?;
            },
            (Table::Topics, Some(value)) => {
                let mut stmt = transaction.prepare_cached(
                    "INSERT INTO topics (name, value, updated_at) VALUES (?1, ?2, ?3)
                     ON CONFLICT(name) DO UPDATE SET value = ?2, updated_at = ?3",
                )?;
                stmt.execute(params![key, value, now])?;
            },
            (Table::Topics, None) => {
                let mut stmt = transaction.prepare_cached("DELETE FROM topics WHERE name = ?1")?;
                stmt.execute([key])?;
            },
        }
    }
    transaction.commit()
}

fn wal_checkpoint(
    connection: &Connection,
    mode: CheckpointMode,
) -> rusqlite::Result<WalCheckpoint> {
    connection.query_row(mode.sql(), [], |row| {
        Ok(WalCheckpoint {
            busy: row.get(0)?,
            log_frames: row.get(1)?,
            checkpointed_frames: row.get(2)?,
        })
    })
}

fn wal_file_len(path: &Path) -> u64 {
    #[cfg(windows)]
    {
        // On Windows NTFS, `std::fs::metadata` reads cached directory metadata
        // that can lag behind writes on an open SQLite handle; opening a handle
        // queries the live file size via `GetFileInformationByHandle`.
        std::fs::File::open(path)
            .and_then(|file| file.metadata())
            .map_or(0, |meta| meta.len())
    }
    #[cfg(not(windows))]
    {
        std::fs::metadata(path).map_or(0, |meta| meta.len())
    }
}

fn run_passive_checkpoint(
    connection: &Connection,
    #[cfg_attr(not(test), allow(unused_variables))] shutdown: &ShutdownState,
) -> Option<WalCheckpoint> {
    match wal_checkpoint(connection, CheckpointMode::Passive) {
        Ok(checkpoint) => {
            #[cfg(test)]
            shutdown.passive_checkpoints.fetch_add(1, Ordering::Release);
            Some(checkpoint)
        },
        Err(error) => {
            tracing::warn!("state writer passive WAL checkpoint failed: {error}");
            None
        },
    }
}

/// Runs `PRAGMA wal_checkpoint(TRUNCATE)` with zero `busy_timeout` so shutdown
/// never stalls on active readers, falling back to non-blocking `PASSIVE`.
fn wal_checkpoint_truncate_nowait(connection: &Connection) -> rusqlite::Result<WalCheckpoint> {
    let _ = connection.busy_timeout(Duration::ZERO);
    let result = wal_checkpoint(connection, CheckpointMode::Truncate);
    let _ = connection.busy_timeout(BUSY_TIMEOUT);
    match result {
        Ok(cp) if cp.busy == 0 => Ok(cp),
        Ok(_) | Err(_) => wal_checkpoint(connection, CheckpointMode::Passive),
    }
}
