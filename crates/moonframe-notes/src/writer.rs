//! Single prioritized writer thread for a vault's SQLite [`Index`].
//!
//! Inside a running process, [`IndexWriter`] owns the sole read-write
//! [`Index`] connection so threads never contend on SQLite's write lock.
//! Interactive mutations (saves, creates, renames, deletes) run on the
//! `write_high` lane, which always drains ahead of background `write_low`
//! scan and watcher-refresh batches.
//!
//! Every committed write increments a monotonic [`AtomicU64`] generation and
//! notifies registered commit subscribers. Automatic SQLite checkpointing is
//! disabled (`wal_autocheckpoint = 0`) so interactive commits never stall on
//! an unexpected fsync; instead, the writer runs non-blocking
//! `PRAGMA wal_checkpoint(PASSIVE)` when idle or between `write_low` batches,
//! and runs a zero-wait `PRAGMA wal_checkpoint(TRUNCATE)` on shutdown.

use {
    crate::{Error, Index, WalCheckpoint},
    std::{
        collections::VecDeque,
        path::{Path, PathBuf},
        sync::{
            Arc, Condvar, Mutex, PoisonError,
            atomic::{AtomicU64, Ordering},
            mpsc,
        },
        thread::{self, JoinHandle},
        time::{Duration, Instant},
    },
};

/// Warn if a high-priority interactive write (queue + execution) exceeds this.
const HIGH_WARN_THRESHOLD: Duration = Duration::from_millis(25);
/// Warn if a low-priority background batch execution exceeds this.
const LOW_WARN_THRESHOLD: Duration = Duration::from_millis(50);
/// Wait this long after going idle before running a passive WAL checkpoint.
const IDLE_CHECKPOINT_DELAY: Duration = Duration::from_millis(100);
/// Inspect the WAL file size on every low-lane commit (`stat` ~1 µs) so
/// background scan batches cannot grow the WAL unchecked.
const WAL_STAT_INTERVAL_COMMITS: u64 = 1;
/// Trigger a passive WAL checkpoint once the WAL file reaches 3 MiB, keeping
/// WAL growth bounded without checkpointing on tiny interactive edits.
const WAL_CHECKPOINT_BYTES: u64 = 3 * 1024 * 1024;
/// After a clean wrap, SQLite reuses the preallocated WAL file without
/// shrinking it; wait at least this many commits before checkpointing again
/// unless the WAL file actually grows further.
const MIN_COMMITS_AFTER_WRAP: u64 = 8;
/// Fallback commit threshold when the database has no file path (in-memory).
const CHECKPOINT_EVERY_COMMITS: u64 = 256;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Priority {
    High,
    Low,
}

type TaskFn = Box<dyn FnOnce(&mut Index, &State) -> bool + Send>;

struct Task {
    label: &'static str,
    enqueued: Instant,
    /// Returns true if the operation succeeded, advancing the commit
    /// generation and notifying subscribers before replying to the caller.
    run: TaskFn,
}

struct Queues {
    high: VecDeque<Task>,
    low: VecDeque<Task>,
    stopped: bool,
    finished: bool,
}

type Subscriber = Arc<dyn Fn(u64) + Send + Sync>;

struct State {
    queues: Mutex<Queues>,
    wake: Condvar,
    done: Condvar,
    generation: AtomicU64,
    subscribers: Mutex<Vec<(u64, Subscriber)>>,
    next_subscriber: AtomicU64,
}

/// Owns the single in-process read-write [`Index`] worker thread.
///
/// Dropping [`IndexWriter`] drops queued `write_low` tasks, drains queued
/// `write_high` writes, runs `PRAGMA wal_checkpoint(TRUNCATE)` without
/// waiting on `busy_timeout`, and joins the worker thread.
pub struct IndexWriter {
    state: Arc<State>,
    worker: Option<JoinHandle<()>>,
}

/// Cloneable handle for submitting prioritized writes to [`IndexWriter`].
#[derive(Clone)]
pub struct IndexWriterHandle {
    state: Arc<State>,
}

impl IndexWriter {
    /// Opens `file` (creating/rebuilding the schema synchronously if needed)
    /// and moves the read-write [`Index`] onto the dedicated writer thread.
    pub fn start(file: impl AsRef<Path>) -> Result<Self, Error> {
        let index = Index::open(file.as_ref())?;
        Self::from_index(index)
    }

    /// Moves an already-opened read-write [`Index`] onto a dedicated writer
    /// thread.
    pub fn from_index(index: Index) -> Result<Self, Error> {
        let state = Arc::new(State {
            queues: Mutex::new(Queues {
                high: VecDeque::new(),
                low: VecDeque::new(),
                stopped: false,
                finished: false,
            }),
            wake: Condvar::new(),
            done: Condvar::new(),
            generation: AtomicU64::new(0),
            subscribers: Mutex::new(Vec::new()),
            next_subscriber: AtomicU64::new(1),
        });
        let worker_state = Arc::clone(&state);
        let worker = thread::Builder::new()
            .name("moonframe-notes-index-writer".into())
            .spawn(move || run_writer(index, &worker_state))?;
        Ok(Self {
            state,
            worker: Some(worker),
        })
    }

    /// Clones a handle that can submit high- or low-priority writes from any
    /// thread.
    pub fn handle(&self) -> IndexWriterHandle {
        IndexWriterHandle {
            state: Arc::clone(&self.state),
        }
    }

    /// Monotonic commit generation incremented after every successful write.
    pub fn generation(&self) -> u64 {
        self.state.generation.load(Ordering::Acquire)
    }

    /// Number of queued `(high, low)` writes waiting to run.
    #[doc(hidden)]
    pub fn pending(&self) -> (usize, usize) {
        let queues = self
            .state
            .queues
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        (queues.high.len(), queues.low.len())
    }

    /// Drains queued high-priority writes, checkpoints the WAL, and stops the
    /// worker thread.
    pub fn shutdown(mut self) {
        self.stop_and_join();
    }

    /// Bounded non-blocking shutdown for interactive app quit.
    ///
    /// Drops any queued `write_low` background work immediately, lets queued
    /// `write_high` user mutations and a zero-wait WAL checkpoint finish up to
    /// `timeout`, and then detaches so quitting never hangs on slow I/O.
    pub fn shutdown_fast(&mut self, timeout: Duration) {
        let mut queues = self
            .state
            .queues
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        queues.stopped = true;
        queues.low.clear();
        self.state.wake.notify_all();
        let deadline = Instant::now() + timeout;
        while !queues.finished {
            let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
                break;
            };
            let (guard, wait) = self
                .state
                .done
                .wait_timeout(queues, remaining)
                .unwrap_or_else(PoisonError::into_inner);
            queues = guard;
            if wait.timed_out() {
                break;
            }
        }
        let finished = queues.finished;
        drop(queues);
        if let Some(worker) = self.worker.take()
            && finished
        {
            let _ = worker.join();
        }
    }

    fn stop_and_join(&mut self) {
        {
            let mut queues = self
                .state
                .queues
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            queues.stopped = true;
            queues.low.clear();
        }
        self.state.wake.notify_all();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

impl Drop for IndexWriter {
    fn drop(&mut self) {
        self.stop_and_join();
    }
}

impl IndexWriterHandle {
    /// Submits an interactive user mutation on the strict high-priority lane.
    ///
    /// Always drained ahead of queued `write_low` tasks.
    pub fn write_high<T, F>(&self, op: F) -> Result<T, Error>
    where
        T: Send + 'static,
        F: FnOnce(&mut Index) -> Result<T, Error> + Send + 'static,
    {
        self.write_high_labeled("write_high", op)
    }

    /// Submits a labeled interactive mutation on the strict high-priority lane.
    pub fn write_high_labeled<T, F>(&self, label: &'static str, op: F) -> Result<T, Error>
    where
        T: Send + 'static,
        F: FnOnce(&mut Index) -> Result<T, Error> + Send + 'static,
    {
        self.submit(Priority::High, label, op)
    }

    /// Submits a bounded background write batch on the low-priority lane.
    pub fn write_low<T, F>(&self, op: F) -> Result<T, Error>
    where
        T: Send + 'static,
        F: FnOnce(&mut Index) -> Result<T, Error> + Send + 'static,
    {
        self.write_low_labeled("write_low", op)
    }

    /// Submits a labeled bounded background write batch on the low-priority lane.
    pub fn write_low_labeled<T, F>(&self, label: &'static str, op: F) -> Result<T, Error>
    where
        T: Send + 'static,
        F: FnOnce(&mut Index) -> Result<T, Error> + Send + 'static,
    {
        self.submit(Priority::Low, label, op)
    }

    /// Submits a low-priority write that runs only if the writer's commit
    /// generation still equals `expected_gen`. Returns `Ok(Some(new_gen))`
    /// when applied or `Ok(None)` when skipped due to intervening writes
    /// (without advancing the generation or notifying subscribers).
    #[cfg(feature = "provider")]
    pub(crate) fn write_low_if_generation<F>(
        &self,
        label: &'static str,
        expected_gen: u64,
        op: F,
    ) -> Result<Option<u64>, Error>
    where
        F: FnOnce(&mut Index) -> Result<(), Error> + Send + 'static,
    {
        let (reply_tx, reply_rx) = mpsc::sync_channel(1);
        let task = Task {
            label,
            enqueued: Instant::now(),
            run: Box::new(move |index: &mut Index, state: &State| {
                if state.generation.load(Ordering::Acquire) != expected_gen {
                    let _ = reply_tx.send(Ok(None));
                    return false;
                }
                match op(index) {
                    Ok(()) => {
                        let generation = state.generation.fetch_add(1, Ordering::AcqRel) + 1;
                        notify_subscribers(state, generation);
                        let _ = reply_tx.send(Ok(Some(generation)));
                        true
                    },
                    Err(error) => {
                        let _ = reply_tx.send(Err(error));
                        false
                    },
                }
            }),
        };
        {
            let mut queues = self
                .state
                .queues
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            if queues.stopped {
                return Err(Error::Invalid("index writer has stopped".to_string()));
            }
            queues.low.push_back(task);
        }
        self.state.wake.notify_one();
        reply_rx.recv().map_err(|_| {
            Error::Invalid("index writer stopped before completing write".to_string())
        })?
    }

    /// Requests a non-blocking passive WAL checkpoint on the low-priority lane.
    pub fn wal_checkpoint_passive(&self) -> Result<WalCheckpoint, Error> {
        self.write_low_labeled("wal_checkpoint_passive", |index| {
            index.wal_checkpoint_passive()
        })
    }

    /// Current monotonic commit generation.
    pub fn generation(&self) -> u64 {
        self.state.generation.load(Ordering::Acquire)
    }

    /// Registers a wake callback invoked with the new generation after each
    /// successful commit. Returns a token for [`Self::unsubscribe`].
    pub fn subscribe(&self, callback: impl Fn(u64) + Send + Sync + 'static) -> u64 {
        let id = self.state.next_subscriber.fetch_add(1, Ordering::Relaxed);
        let mut subscribers = self
            .state
            .subscribers
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        subscribers.push((id, Arc::new(callback)));
        id
    }

    /// Removes a previously registered commit subscriber.
    pub fn unsubscribe(&self, id: u64) {
        let mut subscribers = self
            .state
            .subscribers
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        subscribers.retain(|(entry_id, _)| *entry_id != id);
    }

    fn submit<T, F>(&self, priority: Priority, label: &'static str, op: F) -> Result<T, Error>
    where
        T: Send + 'static,
        F: FnOnce(&mut Index) -> Result<T, Error> + Send + 'static,
    {
        let (reply_tx, reply_rx) = mpsc::sync_channel(1);
        let task = Task {
            label,
            enqueued: Instant::now(),
            run: Box::new(move |index: &mut Index, state: &State| {
                let result = op(index);
                let ok = result.is_ok();
                if ok {
                    let generation = state.generation.fetch_add(1, Ordering::AcqRel) + 1;
                    notify_subscribers(state, generation);
                }
                let _ = reply_tx.send(result);
                ok
            }),
        };
        {
            let mut queues = self
                .state
                .queues
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            if queues.stopped {
                return Err(Error::Invalid("index writer has stopped".to_string()));
            }
            match priority {
                Priority::High => queues.high.push_back(task),
                Priority::Low => queues.low.push_back(task),
            }
        }
        self.state.wake.notify_one();
        reply_rx.recv().map_err(|_| {
            Error::Invalid("index writer stopped before completing write".to_string())
        })?
    }
}

fn run_writer(mut index: Index, state: &State) {
    // IndexWriter owns WAL checkpointing so an interactive `write_high` commit
    // never unexpectedly triggers SQLite's automatic checkpoint fsync.
    if let Err(error) = index.disable_wal_autocheckpoint() {
        tracing::warn!(%error, "could not disable wal_autocheckpoint on notes index writer");
    }
    if let Err(error) = index.set_journal_size_limit(6 * 1024 * 1024) {
        tracing::warn!(%error, "could not set journal_size_limit on notes index writer");
    }
    let wal_path = index
        .path()
        .map(|path| PathBuf::from(format!("{}-wal", path.display())));
    let mut dirty_commits = 0u64;
    let mut commits_since_stat = 0u64;
    let mut pending_wrap = false;
    let mut wrapped_wal_bytes = 0u64;

    loop {
        let next = {
            let mut queues = state.queues.lock().unwrap_or_else(PoisonError::into_inner);
            loop {
                if let Some(task) = queues.high.pop_front() {
                    break Some((Priority::High, task));
                }
                if queues.stopped {
                    queues.low.clear();
                    break None;
                }
                if let Some(task) = queues.low.pop_front() {
                    break Some((Priority::Low, task));
                }
                if dirty_commits > 0 {
                    let (guard, timeout) = state
                        .wake
                        .wait_timeout(queues, IDLE_CHECKPOINT_DELAY)
                        .unwrap_or_else(PoisonError::into_inner);
                    queues = guard;
                    if timeout.timed_out() && queues.high.is_empty() && queues.low.is_empty() {
                        drop(queues);
                        run_passive_checkpoint(&index);
                        dirty_commits = 0;
                        pending_wrap = false;
                        wrapped_wal_bytes = wal_path
                            .as_ref()
                            .and_then(|path| std::fs::metadata(path).ok())
                            .map_or(0, |meta| meta.len());
                        queues = state.queues.lock().unwrap_or_else(PoisonError::into_inner);
                    }
                } else {
                    queues = state
                        .wake
                        .wait(queues)
                        .unwrap_or_else(PoisonError::into_inner);
                }
            }
        };

        let Some((priority, task)) = next else {
            break;
        };

        let queue_wait = task.enqueued.elapsed();
        let exec_start = Instant::now();
        let committed = (task.run)(&mut index, state);
        let exec_elapsed = exec_start.elapsed();
        let total_elapsed = task.enqueued.elapsed();

        match priority {
            Priority::High if total_elapsed > HIGH_WARN_THRESHOLD => {
                tracing::warn!(
                    target: "commonplace",
                    label = task.label,
                    total_ms = total_elapsed.as_secs_f64() * 1000.0,
                    queue_ms = queue_wait.as_secs_f64() * 1000.0,
                    exec_ms = exec_elapsed.as_secs_f64() * 1000.0,
                    "slow high-priority notes index write"
                );
            },
            Priority::Low if exec_elapsed > LOW_WARN_THRESHOLD => {
                tracing::warn!(
                    target: "commonplace",
                    label = task.label,
                    exec_ms = exec_elapsed.as_secs_f64() * 1000.0,
                    "slow low-priority notes index write batch"
                );
            },
            _ => {},
        }

        if committed {
            dirty_commits += 1;
            commits_since_stat += 1;
        }

        let should_checkpoint = if let Some(path) = &wal_path {
            if pending_wrap && commits_since_stat >= 1 {
                commits_since_stat = 0;
                true
            } else if commits_since_stat >= WAL_STAT_INTERVAL_COMMITS {
                commits_since_stat = 0;
                let len = std::fs::metadata(path).map_or(0, |meta| meta.len());
                len >= WAL_CHECKPOINT_BYTES
                    && (dirty_commits >= MIN_COMMITS_AFTER_WRAP || len > wrapped_wal_bytes)
            } else {
                false
            }
        } else {
            dirty_commits >= CHECKPOINT_EVERY_COMMITS
        };

        if should_checkpoint && priority == Priority::Low {
            let high_waiting = {
                let queues = state.queues.lock().unwrap_or_else(PoisonError::into_inner);
                !queues.high.is_empty()
            };
            if !high_waiting && let Some(cp) = run_passive_checkpoint(&index) {
                if cp.checkpointed_frames >= cp.log_frames {
                    dirty_commits = 0;
                    pending_wrap = false;
                    wrapped_wal_bytes = wal_path
                        .as_ref()
                        .and_then(|path| std::fs::metadata(path).ok())
                        .map_or(0, |meta| meta.len());
                } else {
                    // A short-lived reader held an earlier snapshot; retry soon
                    // so the WAL wraps back to frame 0 instead of growing.
                    pending_wrap = true;
                }
            }
        }
    }

    if let Err(error) = index.wal_checkpoint_truncate_nowait() {
        tracing::warn!(%error, "notes index writer shutdown WAL truncate checkpoint failed");
    }
    {
        let mut queues = state.queues.lock().unwrap_or_else(PoisonError::into_inner);
        queues.finished = true;
    }
    state.done.notify_all();
}

fn run_passive_checkpoint(index: &Index) -> Option<WalCheckpoint> {
    match index.wal_checkpoint_passive() {
        Ok(checkpoint) => Some(checkpoint),
        Err(error) => {
            tracing::warn!(%error, "notes index writer passive WAL checkpoint failed");
            None
        },
    }
}

fn notify_subscribers(state: &State, generation: u64) {
    let callbacks: Vec<Subscriber> = {
        let subscribers = state
            .subscribers
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        subscribers.iter().map(|(_, cb)| Arc::clone(cb)).collect()
    };
    for callback in callbacks {
        callback(generation);
    }
}
