//! Background vault scanning and file-watcher indexing off `Provider::tick`.
//!
//! Walking the vault, reading files, parsing markdown across cores, and
//! computing link resolution diffs all run on this worker thread (using a
//! read-only [`Index`]) so neither `Provider::tick` nor the SQLite writer
//! thread stalls during heavy scans. SQLite mutations are then fed into
//! [`IndexWriterHandle`] in bounded `write_low` chunks (with optimistic
//! expected-hash checks and generation-guarded link updates) so interactive
//! `write_high` user edits preempt within milliseconds and are never
//! overwritten by stale background reads.

use {
    crate::{Error, Index, IndexWriterHandle, scan},
    std::{
        collections::{BTreeSet, HashMap},
        path::{Path, PathBuf},
        sync::{
            Arc, Condvar, Mutex, PoisonError,
            atomic::{AtomicBool, Ordering},
        },
        thread::{self, JoinHandle},
        time::{Duration, Instant},
    },
};

/// Maximum changed or removed notes committed in one `write_low` scan batch.
const SCAN_CHUNK_SIZE: usize = 48;
/// Maximum metadata-only stamp updates committed in one `write_low` scan batch.
const TOUCHED_CHUNK_SIZE: usize = 256;
/// Maximum changed or removed notes committed in one `write_low` watcher batch.
const REFRESH_CHUNK_SIZE: usize = 24;
/// Maximum link `dst` updates committed in one `write_low` transaction.
const LINK_CHUNK_SIZE: usize = 2_000;

/// Completion notifications drained by `Provider::tick`.
#[derive(Debug)]
pub(super) enum BackgroundEvent {
    ScanFinished {
        initial: bool,
        changed: bool,
        error: Option<String>,
    },
    RefreshFinished {
        changed: bool,
    },
}

#[derive(Default)]
struct Pending {
    scan_requested: bool,
    scan_initial: bool,
    refresh_paths: BTreeSet<String>,
    stopped: bool,
    finished: bool,
}

struct Shared {
    pending: Mutex<Pending>,
    wake: Condvar,
    done: Condvar,
    events: Mutex<Vec<BackgroundEvent>>,
    cancel: AtomicBool,
    links_ready: Arc<AtomicBool>,
}

pub(super) struct BackgroundScanner {
    shared: Arc<Shared>,
    worker: Option<JoinHandle<()>>,
}

impl BackgroundScanner {
    pub(super) fn start(
        root: PathBuf,
        index_path: PathBuf,
        writer: IndexWriterHandle,
        links_ready: Arc<AtomicBool>,
    ) -> Result<Self, Error> {
        let reader = Index::open_read_only(&index_path)?;
        let shared = Arc::new(Shared {
            pending: Mutex::new(Pending::default()),
            wake: Condvar::new(),
            done: Condvar::new(),
            events: Mutex::new(Vec::new()),
            cancel: AtomicBool::new(false),
            links_ready,
        });
        let worker_shared = Arc::clone(&shared);
        let worker = thread::Builder::new()
            .name("moonframe-notes-scanner".into())
            .spawn(move || run_scanner(root, reader, writer, &worker_shared))?;
        Ok(Self {
            shared,
            worker: Some(worker),
        })
    }

    /// Requests a full background vault scan (coalesced if already pending).
    pub(super) fn request_scan(&self, initial: bool) {
        {
            let mut pending = self
                .shared
                .pending
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            if pending.stopped {
                return;
            }
            pending.scan_requested = true;
            pending.scan_initial |= initial;
            // A full scan supersedes any queued per-file watcher refreshes.
            pending.refresh_paths.clear();
        }
        self.shared.wake.notify_one();
    }

    /// Queues changed paths observed by the file watcher for background
    /// parsing and low-priority index refresh.
    pub(super) fn request_refresh(&self, paths: BTreeSet<String>) {
        if paths.is_empty() {
            return;
        }
        {
            let mut pending = self
                .shared
                .pending
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            if pending.stopped {
                return;
            }
            if !pending.scan_requested {
                pending.refresh_paths.extend(paths);
            }
        }
        self.shared.wake.notify_one();
    }

    /// Drains completion events produced by the background thread.
    pub(super) fn drain_events(&self) -> Vec<BackgroundEvent> {
        let mut events = self
            .shared
            .events
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        std::mem::take(&mut *events)
    }

    /// Cancels in-flight directory walks, file reads, and chunk submissions,
    /// waiting up to `timeout` for the worker to exit before detaching so
    /// switching vaults or quitting never blocks on slow I/O.
    pub(super) fn stop_fast(&mut self, timeout: Duration) {
        self.shared.cancel.store(true, Ordering::Release);
        let mut pending = self
            .shared
            .pending
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        pending.stopped = true;
        pending.scan_requested = false;
        pending.refresh_paths.clear();
        self.shared.wake.notify_all();
        let deadline = Instant::now() + timeout;
        while !pending.finished {
            let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
                break;
            };
            let (guard, wait) = self
                .shared
                .done
                .wait_timeout(pending, remaining)
                .unwrap_or_else(PoisonError::into_inner);
            pending = guard;
            if wait.timed_out() {
                break;
            }
        }
        let finished = pending.finished;
        drop(pending);
        if let Some(worker) = self.worker.take()
            && finished
        {
            let _ = worker.join();
        }
    }
}

impl Drop for BackgroundScanner {
    fn drop(&mut self) {
        self.stop_fast(Duration::from_millis(250));
    }
}

enum Job {
    Scan { initial: bool },
    Refresh(Vec<String>),
}

fn run_scanner(root: PathBuf, reader: Index, writer: IndexWriterHandle, shared: &Shared) {
    loop {
        let job = {
            let mut pending = shared
                .pending
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            loop {
                if pending.stopped {
                    break None;
                }
                if pending.scan_requested {
                    pending.scan_requested = false;
                    let initial = pending.scan_initial;
                    pending.scan_initial = false;
                    pending.refresh_paths.clear();
                    break Some(Job::Scan { initial });
                }
                if !pending.refresh_paths.is_empty() {
                    let paths = std::mem::take(&mut pending.refresh_paths)
                        .into_iter()
                        .collect();
                    break Some(Job::Refresh(paths));
                }
                pending = shared
                    .wake
                    .wait(pending)
                    .unwrap_or_else(PoisonError::into_inner);
            }
        };

        let Some(job) = job else {
            break;
        };

        match job {
            Job::Scan { initial } => {
                let event = match execute_scan(
                    &root,
                    &reader,
                    &writer,
                    &shared.cancel,
                    &shared.links_ready,
                ) {
                    Ok(changed) => BackgroundEvent::ScanFinished {
                        initial,
                        changed,
                        error: None,
                    },
                    Err(error) => BackgroundEvent::ScanFinished {
                        initial,
                        changed: false,
                        error: Some(error.to_string()),
                    },
                };
                if !shared.cancel.load(Ordering::Acquire) {
                    push_event(shared, event);
                }
            },
            Job::Refresh(paths) => {
                let changed = execute_refresh(
                    &root,
                    &reader,
                    &writer,
                    &paths,
                    &shared.cancel,
                    &shared.links_ready,
                )
                .unwrap_or(false);
                if !shared.cancel.load(Ordering::Acquire) {
                    push_event(shared, BackgroundEvent::RefreshFinished { changed });
                }
            },
        }
    }

    drop(reader);
    {
        let mut pending = shared
            .pending
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        pending.finished = true;
    }
    shared.done.notify_all();
}

fn push_event(shared: &Shared, event: BackgroundEvent) {
    let mut events = shared.events.lock().unwrap_or_else(PoisonError::into_inner);
    events.push(event);
}

fn execute_scan(
    root: &Path,
    reader: &Index,
    writer: &IndexWriterHandle,
    cancel: &AtomicBool,
    links_ready: &Arc<AtomicBool>,
) -> Result<bool, Error> {
    let known: HashMap<String, crate::index::Stamp> = reader.stamps()?.into_iter().collect();
    if cancel.load(Ordering::Acquire) {
        return Ok(false);
    }
    let batch = scan::prepare_scan_cancellable(root, known, cancel);
    if cancel.load(Ordering::Acquire) {
        return Ok(false);
    }
    let total_mutations = batch.changed.len() + batch.removed.len();
    if total_mutations == 0 && batch.touched.is_empty() {
        links_ready.store(true, Ordering::Release);
        return Ok(false);
    }

    let expected = Arc::new(batch.expected_hashes);
    if total_mutations <= SCAN_CHUNK_SIZE && batch.touched.len() <= TOUCHED_CHUNK_SIZE {
        let changed = batch.changed;
        let removed = batch.removed;
        let touched = batch.touched;
        let ready = Arc::clone(links_ready);
        let applied = writer.write_low_labeled("scan_small", move |index| {
            let applied =
                index.apply_chunk_guarded(&changed, &removed, &touched, &expected, true)?;
            ready.store(true, Ordering::Release);
            Ok(applied)
        })?;
        return Ok(applied > 0);
    }

    let mut applied_total = 0usize;
    let mut unresolved_written = false;

    let mut removed_iter = batch.removed.into_iter().peekable();
    while removed_iter.peek().is_some() {
        if cancel.load(Ordering::Acquire) {
            return Ok(applied_total > 0);
        }
        let chunk: Vec<_> = removed_iter.by_ref().take(SCAN_CHUNK_SIZE).collect();
        let expected_ref = Arc::clone(&expected);
        let ready = Arc::clone(links_ready);
        let applied = writer.write_low_labeled("scan_removed", move |index| {
            let applied = index.apply_chunk_guarded(&[], &chunk, &[], &expected_ref, false)?;
            if applied > 0 {
                ready.store(false, Ordering::Release);
            }
            Ok(applied)
        })?;
        unresolved_written |= applied > 0;
        applied_total += applied;
    }

    let mut touched_iter = batch.touched.into_iter().peekable();
    while touched_iter.peek().is_some() {
        if cancel.load(Ordering::Acquire) {
            return Ok(applied_total > 0);
        }
        let chunk: Vec<_> = touched_iter.by_ref().take(TOUCHED_CHUNK_SIZE).collect();
        let expected_ref = Arc::clone(&expected);
        writer.write_low_labeled("scan_touched", move |index| {
            index
                .apply_chunk_guarded(&[], &[], &chunk, &expected_ref, false)
                .map(|_| ())
        })?;
    }

    let mut changed_iter = batch.changed.into_iter().peekable();
    while changed_iter.peek().is_some() {
        if cancel.load(Ordering::Acquire) {
            return Ok(applied_total > 0);
        }
        let chunk: Vec<_> = changed_iter.by_ref().take(SCAN_CHUNK_SIZE).collect();
        let expected_ref = Arc::clone(&expected);
        let ready = Arc::clone(links_ready);
        let applied = writer.write_low_labeled("scan_chunk", move |index| {
            let applied = index.apply_chunk_guarded(&chunk, &[], &[], &expected_ref, false)?;
            if applied > 0 {
                ready.store(false, Ordering::Release);
            }
            Ok(applied)
        })?;
        unresolved_written |= applied > 0;
        applied_total += applied;
    }

    if cancel.load(Ordering::Acquire) {
        return Ok(applied_total > 0);
    }
    if unresolved_written || !links_ready.load(Ordering::Acquire) {
        resolve_links_chunked(reader, writer, cancel, links_ready)?;
    }
    Ok(applied_total > 0)
}

fn execute_refresh(
    root: &Path,
    reader: &Index,
    writer: &IndexWriterHandle,
    paths: &[String],
    cancel: &AtomicBool,
    links_ready: &Arc<AtomicBool>,
) -> Result<bool, Error> {
    // Capture expected DB hashes BEFORE reading files from disk so any
    // interactive `write_high` save that lands while we read or queue chunks
    // is never overwritten by stale watcher contents.
    let mut expected_hashes = HashMap::with_capacity(paths.len());
    for path in paths {
        if cancel.load(Ordering::Acquire) {
            return Ok(false);
        }
        expected_hashes.insert(path.clone(), reader.hash_of(path)?);
    }

    let (parsed, missing) = scan::prepare_refresh_batch_cancellable(root, paths, cancel);
    if cancel.load(Ordering::Acquire) {
        return Ok(false);
    }

    // Skip watcher echoes of our own writes (already indexed on `write_high`)
    // and removals for paths that were never indexed, avoiding redundant FTS5
    // rewrites and spurious view refreshes.
    let mut changed = Vec::with_capacity(parsed.len());
    for (note, stamp) in parsed {
        let existing = expected_hashes
            .get(&note.path)
            .and_then(|hash| hash.as_deref());
        if existing != Some(stamp.hash.as_str()) {
            changed.push((note, stamp));
        }
    }
    let mut removed = Vec::with_capacity(missing.len());
    for path in missing {
        if expected_hashes.get(&path).is_some_and(Option::is_some) {
            removed.push(path);
        }
    }
    let total = changed.len() + removed.len();
    if total == 0 {
        return Ok(false);
    }

    let expected = Arc::new(expected_hashes);
    if total <= REFRESH_CHUNK_SIZE {
        let applied = writer.write_low_labeled("watch_refresh", move |index| {
            index.apply_chunk_guarded(&changed, &removed, &[], &expected, true)
        })?;
        return Ok(applied > 0);
    }

    let mut applied_total = 0usize;
    let mut removed_iter = removed.into_iter().peekable();
    while removed_iter.peek().is_some() {
        if cancel.load(Ordering::Acquire) {
            return Ok(applied_total > 0);
        }
        let chunk: Vec<_> = removed_iter.by_ref().take(REFRESH_CHUNK_SIZE).collect();
        let expected_ref = Arc::clone(&expected);
        let ready = Arc::clone(links_ready);
        applied_total += writer.write_low_labeled("watch_refresh_removed", move |index| {
            let applied = index.apply_chunk_guarded(&[], &chunk, &[], &expected_ref, false)?;
            if applied > 0 {
                ready.store(false, Ordering::Release);
            }
            Ok(applied)
        })?;
    }
    let mut iter = changed.into_iter().peekable();
    while iter.peek().is_some() {
        if cancel.load(Ordering::Acquire) {
            return Ok(applied_total > 0);
        }
        let chunk: Vec<_> = iter.by_ref().take(REFRESH_CHUNK_SIZE).collect();
        let expected_ref = Arc::clone(&expected);
        let ready = Arc::clone(links_ready);
        applied_total += writer.write_low_labeled("watch_refresh_chunk", move |index| {
            let applied = index.apply_chunk_guarded(&chunk, &[], &[], &expected_ref, false)?;
            if applied > 0 {
                ready.store(false, Ordering::Release);
            }
            Ok(applied)
        })?;
    }
    if cancel.load(Ordering::Acquire) {
        return Ok(applied_total > 0);
    }
    if applied_total > 0 {
        resolve_links_chunked(reader, writer, cancel, links_ready)?;
    }
    Ok(applied_total > 0)
}

/// Computes link resolution updates off the writer thread and applies them in
/// bounded generation-guarded `write_low` chunks. If any intervening write
/// advances the writer's commit generation, the stale rowid/dst plan is
/// discarded and recomputed against the latest snapshot.
fn resolve_links_chunked(
    reader: &Index,
    writer: &IndexWriterHandle,
    cancel: &AtomicBool,
    links_ready: &Arc<AtomicBool>,
) -> Result<(), Error> {
    loop {
        if cancel.load(Ordering::Acquire) {
            return Ok(());
        }
        let mut plan_gen = writer.generation();
        let updates = reader.compute_link_updates()?;
        if cancel.load(Ordering::Acquire) {
            return Ok(());
        }
        if writer.generation() != plan_gen {
            continue;
        }
        if updates.is_empty() {
            // Confirm on the writer thread that no write arrived after we read
            // before marking the link graph ready for renames.
            let ready = Arc::clone(links_ready);
            if writer
                .write_low_if_generation("mark_links_ready", plan_gen, move |_| {
                    ready.store(true, Ordering::Release);
                    Ok(())
                })?
                .is_some()
            {
                return Ok(());
            }
            continue;
        }

        let total_chunks = updates.len().div_ceil(LINK_CHUNK_SIZE);
        let mut iter = updates.into_iter().peekable();
        let mut chunk_idx = 0usize;
        let mut stale = false;
        while iter.peek().is_some() {
            if cancel.load(Ordering::Acquire) {
                return Ok(());
            }
            let chunk: Vec<_> = iter.by_ref().take(LINK_CHUNK_SIZE).collect();
            chunk_idx += 1;
            let is_last = chunk_idx == total_chunks;
            let ready = Arc::clone(links_ready);
            match writer.write_low_if_generation("resolve_links", plan_gen, move |index| {
                index.apply_link_updates(&chunk)?;
                if is_last {
                    ready.store(true, Ordering::Release);
                }
                Ok(())
            })? {
                Some(new_gen) => plan_gen = new_gen,
                None => {
                    stale = true;
                    break;
                },
            }
        }
        if !stale {
            return Ok(());
        }
    }
}
