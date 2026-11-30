//! Background vault scanning and file-watcher indexing off `Provider::tick`.
//!
//! Walking the vault, reading files, parsing markdown across cores, and
//! computing link resolution diffs all run on this worker thread (using a
//! read-only [`Index`]) so neither `Provider::tick` nor the SQLite writer
//! thread stalls during heavy scans. SQLite mutations are then fed into
//! [`IndexWriterHandle`] in bounded `write_low` chunks so interactive
//! `write_high` user edits preempt within milliseconds.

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
    },
};

/// Maximum notes committed in one `write_low` background scan transaction.
const SCAN_CHUNK_SIZE: usize = 48;
/// Maximum notes committed in one `write_low` watcher-refresh transaction.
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
}

struct Shared {
    pending: Mutex<Pending>,
    wake: Condvar,
    events: Mutex<Vec<BackgroundEvent>>,
    cancel: AtomicBool,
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
    ) -> Result<Self, Error> {
        let reader = Index::open_read_only(&index_path)?;
        let shared = Arc::new(Shared {
            pending: Mutex::new(Pending::default()),
            wake: Condvar::new(),
            events: Mutex::new(Vec::new()),
            cancel: AtomicBool::new(false),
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

    pub(super) fn stop(&mut self) {
        self.shared.cancel.store(true, Ordering::Release);
        {
            let mut pending = self
                .shared
                .pending
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            pending.stopped = true;
            pending.scan_requested = false;
            pending.refresh_paths.clear();
        }
        self.shared.wake.notify_all();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

impl Drop for BackgroundScanner {
    fn drop(&mut self) {
        self.stop();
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
                let event = match execute_scan(&root, &reader, &writer, &shared.cancel) {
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
                let changed = execute_refresh(&root, &reader, &writer, &paths, &shared.cancel)
                    .unwrap_or(false);
                if !shared.cancel.load(Ordering::Acquire) {
                    push_event(shared, BackgroundEvent::RefreshFinished { changed });
                }
            },
        }
    }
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
) -> Result<bool, Error> {
    let known: HashMap<String, crate::index::Stamp> = reader.stamps()?.into_iter().collect();
    if cancel.load(Ordering::Acquire) {
        return Ok(false);
    }
    let batch = scan::prepare_scan(root, known);
    if cancel.load(Ordering::Acquire) {
        return Ok(false);
    }
    let total_mutations = batch.changed.len() + batch.removed.len();
    if total_mutations == 0 && batch.touched.is_empty() {
        return Ok(false);
    }

    let expected = Arc::new(batch.expected_hashes);
    if total_mutations <= SCAN_CHUNK_SIZE {
        let changed = batch.changed;
        let removed = batch.removed;
        let touched = batch.touched;
        let applied = writer.write_low_labeled("scan_small", move |index| {
            index.apply_chunk_guarded(&changed, &removed, &touched, &expected, true)
        })?;
        return Ok(applied > 0);
    }

    let mut applied_total = 0usize;
    if !batch.removed.is_empty() || !batch.touched.is_empty() {
        let removed = batch.removed;
        let touched = batch.touched;
        let expected_ref = Arc::clone(&expected);
        applied_total += writer.write_low_labeled("scan_removed", move |index| {
            index.apply_chunk_guarded(&[], &removed, &touched, &expected_ref, false)
        })?;
    }

    let mut changed_iter = batch.changed.into_iter().peekable();
    while changed_iter.peek().is_some() {
        if cancel.load(Ordering::Acquire) {
            return Ok(applied_total > 0);
        }
        let chunk: Vec<_> = changed_iter.by_ref().take(SCAN_CHUNK_SIZE).collect();
        let expected_ref = Arc::clone(&expected);
        applied_total += writer.write_low_labeled("scan_chunk", move |index| {
            index.apply_chunk_guarded(&chunk, &[], &[], &expected_ref, false)
        })?;
    }

    if cancel.load(Ordering::Acquire) {
        return Ok(applied_total > 0);
    }
    resolve_links_chunked(reader, writer, cancel)?;
    Ok(applied_total > 0)
}

fn execute_refresh(
    root: &Path,
    reader: &Index,
    writer: &IndexWriterHandle,
    paths: &[String],
    cancel: &AtomicBool,
) -> Result<bool, Error> {
    let (parsed, missing) = scan::prepare_refresh_batch(root, paths);
    if cancel.load(Ordering::Acquire) {
        return Ok(false);
    }
    // Skip watcher echoes of our own writes (already indexed on `write_high`)
    // and removals for paths that were never indexed, avoiding redundant FTS5
    // rewrites and spurious view refreshes.
    let mut changed = Vec::with_capacity(parsed.len());
    for (note, stamp) in parsed {
        if reader.hash_of(&note.path)?.as_deref() != Some(stamp.hash.as_str()) {
            changed.push((note, stamp));
        }
    }
    let mut removed = Vec::with_capacity(missing.len());
    for path in missing {
        if reader.row_of(&path)?.is_some() {
            removed.push(path);
        }
    }
    let total = changed.len() + removed.len();
    if total == 0 {
        return Ok(false);
    }
    if total <= REFRESH_CHUNK_SIZE {
        writer.write_low_labeled("watch_refresh", move |index| {
            index.apply(&changed, &removed, &[])
        })?;
        return Ok(true);
    }

    let empty_expected = Arc::new(HashMap::new());
    if !removed.is_empty() {
        let expected_ref = Arc::clone(&empty_expected);
        writer.write_low_labeled("watch_refresh_removed", move |index| {
            index
                .apply_chunk_guarded(&[], &removed, &[], &expected_ref, false)
                .map(|_| ())
        })?;
    }
    let mut iter = changed.into_iter().peekable();
    while iter.peek().is_some() {
        if cancel.load(Ordering::Acquire) {
            return Ok(true);
        }
        let chunk: Vec<_> = iter.by_ref().take(REFRESH_CHUNK_SIZE).collect();
        let expected_ref = Arc::clone(&empty_expected);
        writer.write_low_labeled("watch_refresh_chunk", move |index| {
            index
                .apply_chunk_guarded(&chunk, &[], &[], &expected_ref, false)
                .map(|_| ())
        })?;
    }
    if cancel.load(Ordering::Acquire) {
        return Ok(true);
    }
    resolve_links_chunked(reader, writer, cancel)?;
    Ok(true)
}

fn resolve_links_chunked(
    reader: &Index,
    writer: &IndexWriterHandle,
    cancel: &AtomicBool,
) -> Result<(), Error> {
    let updates = reader.compute_link_updates()?;
    let mut iter = updates.into_iter().peekable();
    while iter.peek().is_some() {
        if cancel.load(Ordering::Acquire) {
            return Ok(());
        }
        let chunk: Vec<_> = iter.by_ref().take(LINK_CHUNK_SIZE).collect();
        writer.write_low_labeled("resolve_links", move |index| {
            index.apply_link_updates(&chunk)
        })?;
    }
    Ok(())
}
