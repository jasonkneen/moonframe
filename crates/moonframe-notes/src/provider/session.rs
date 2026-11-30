//! Concurrent vault session for the `notes` provider.
//!
//! Owns the dedicated [`IndexWriter`] (sole read-write SQLite connection),
//! a read-only [`Index`] for live view queries and summary counts, a
//! [`BackgroundScanner`] for scans and watcher refreshes on `write_low`, and a
//! [`SearchWorker`] for latest-query-wins live FTS5 search.
//!
//! Drop order is explicit: stop background scanner and search worker first,
//! drop the read-only [`Index`], then shut down [`IndexWriter`] with a
//! bounded zero-wait `wal_checkpoint(TRUNCATE)` so no reader blocks clean WAL
//! truncation and app quit never hangs.

use {
    super::{
        background::{BackgroundEvent, BackgroundScanner},
        search::{SearchWorker, ViewKey},
    },
    crate::{
        Error, Index, IndexWriter, Renamed, Saved, create_note_file, prepare_vault_root, read_note,
        rename, scan, trash_note_file, vault_file,
        write::{self, Journal},
    },
    moonframe_providers::{Handle, Origin},
    serde_json::Value,
    std::{
        collections::BTreeSet,
        path::{Path, PathBuf},
        sync::{
            Arc,
            atomic::{AtomicBool, Ordering},
        },
        time::Duration,
    },
};

/// Bounded wait for worker and writer shutdown when closing a vault.
const SHUTDOWN_TIMEOUT: Duration = Duration::from_millis(250);
const WRITER_SHUTDOWN_TIMEOUT: Duration = Duration::from_millis(500);

pub(super) struct VaultSession {
    root: PathBuf,
    journal: Journal,
    links_ready: Arc<AtomicBool>,
    scanner: Option<BackgroundScanner>,
    search: Option<SearchWorker>,
    reader: Option<Index>,
    writer: Option<IndexWriter>,
}

impl VaultSession {
    pub(super) fn open(root: &Path, index_file: &Path) -> Result<Self, Error> {
        let (root, journal) = prepare_vault_root(root, index_file)?;
        // Opens/initializes the SQLite schema synchronously before spawning
        // read-only connections so `open_read_only` always sees `SCHEMA`.
        let writer = IndexWriter::start(index_file)?;
        let reader = Index::open_read_only(index_file)?;
        // Renames wait until the initial scan finishes resolving links.
        let links_ready = Arc::new(AtomicBool::new(false));
        let scanner = BackgroundScanner::start(
            root.clone(),
            index_file.to_path_buf(),
            writer.handle(),
            Arc::clone(&links_ready),
        )?;
        let search = SearchWorker::start(index_file)?;
        Ok(Self {
            root,
            journal,
            links_ready,
            scanner: Some(scanner),
            search: Some(search),
            reader: Some(reader),
            writer: Some(writer),
        })
    }

    pub(super) fn root(&self) -> &Path {
        &self.root
    }

    pub(super) fn reader(&self) -> Option<&Index> {
        self.reader.as_ref()
    }

    pub(super) fn read(&self, path: &str) -> Result<String, Error> {
        read_note(&self.root, path)
    }

    /// Saves `text` to disk (journaled + merged) without touching the index
    /// yet, returning the [`Saved`] outcome and the dirty paths to refresh.
    pub(super) fn write_file_only(
        &self,
        path: &str,
        text: &str,
        base: Option<&str>,
        stamp: &str,
    ) -> Result<(Saved, Vec<String>), Error> {
        vault_file(&self.root, path)?;
        let saved = write::save(&self.root, &self.journal, path, text, base, stamp)?;
        let mut dirty = vec![path.to_string()];
        if let Saved::Conflict { copy, .. } = &saved {
            dirty.push(copy.clone());
        }
        Ok((saved, dirty))
    }

    /// Saves `text` to disk (journaled + merged) and refreshes the index on
    /// the strict `write_high` lane.
    pub(super) fn write(
        &self,
        path: &str,
        text: &str,
        base: Option<&str>,
        stamp: &str,
    ) -> Result<Saved, Error> {
        let (saved, dirty) = self.write_file_only(path, text, base, stamp)?;
        self.refresh_paths_high("save_refresh", &dirty)?;
        Ok(saved)
    }

    /// Creates a new note on disk and indexes it on `write_high`.
    pub(super) fn create(&self, path: &str, text: &str) -> Result<String, Error> {
        let written = create_note_file(&self.root, &self.journal, path, text)?;
        self.refresh_paths_high("create_refresh", &[path.to_string()])?;
        Ok(written)
    }

    /// Moves a note to `.commonplace/trash/` and updates the index on
    /// `write_high`.
    pub(super) fn trash(&self, path: &str) -> Result<(), Error> {
        trash_note_file(&self.root, path)?;
        self.refresh_paths_high("trash_refresh", &[path.to_string()])
    }

    /// Renames a note and rewrites links atomically on the `write_high` lane,
    /// requiring a complete link graph and preventing concurrent background
    /// writes from interleaving with the rename's index reads or updates.
    pub(super) fn rename(&self, from: &str, to: &str) -> Result<Renamed, Error> {
        let writer = self
            .writer
            .as_ref()
            .ok_or_else(|| Error::Invalid("vault session closed".to_string()))?;
        let root = self.root.clone();
        let journal = self.journal.clone();
        let links_ready = Arc::clone(&self.links_ready);
        let from = from.to_string();
        let to = to.to_string();
        writer.handle().write_high_labeled("rename", move |index| {
            if !links_ready.load(Ordering::Acquire) {
                return Err(Error::Invalid(
                    "vault is still indexing; try renaming once indexing finishes".to_string(),
                ));
            }
            let (renamed, dirty) = rename::rename_files(&root, &journal, index, &from, &to)?;
            let (changed, removed) = scan::prepare_refresh_batch(&root, &dirty);
            index.apply(&changed, &removed, &[])?;
            Ok(renamed)
        })
    }

    /// Refreshes one path on `write_high` (used by tests and interactive ops).
    #[cfg(test)]
    pub(super) fn refresh_high(&self, path: &str) -> Result<(), Error> {
        self.refresh_paths_high("test_refresh", &[path.to_string()])
    }

    pub(super) fn refresh_paths_high(
        &self,
        label: &'static str,
        paths: &[String],
    ) -> Result<(), Error> {
        let writer = self
            .writer
            .as_ref()
            .ok_or_else(|| Error::Invalid("vault session closed".to_string()))?;
        let (changed, removed) = scan::prepare_refresh_batch(&self.root, paths);
        writer
            .handle()
            .write_high_labeled(label, move |index| index.apply(&changed, &removed, &[]))
    }

    pub(super) fn request_scan(&self, initial: bool) {
        if let Some(scanner) = &self.scanner {
            scanner.request_scan(initial);
        }
    }

    pub(super) fn request_refresh(&self, paths: BTreeSet<String>) {
        if let Some(scanner) = &self.scanner {
            scanner.request_refresh(paths);
        }
    }

    pub(super) fn drain_background(&self) -> Vec<BackgroundEvent> {
        self.scanner
            .as_ref()
            .map(BackgroundScanner::drain_events)
            .unwrap_or_default()
    }

    pub(super) fn submit_search(
        &self,
        owner: String,
        view_id: String,
        query: &Value,
        host: Handle,
        origin: Origin,
        force_send: bool,
    ) {
        if let Some(search) = &self.search {
            search.submit(owner, view_id, query, host, origin, force_send);
        }
    }

    pub(super) fn cancel_search(&self, key: &ViewKey) {
        if let Some(search) = &self.search {
            search.cancel(key);
        }
    }
}

impl Drop for VaultSession {
    fn drop(&mut self) {
        // Stop background readers with bounded waits before shutting down the
        // writer so switching vaults or quitting never blocks on slow I/O and
        // no lingering read transaction blocks `wal_checkpoint(TRUNCATE)`.
        if let Some(mut scanner) = self.scanner.take() {
            scanner.stop_fast(SHUTDOWN_TIMEOUT);
        }
        if let Some(mut search) = self.search.take() {
            search.stop_fast(SHUTDOWN_TIMEOUT);
        }
        self.reader = None;
        if let Some(mut writer) = self.writer.take() {
            writer.shutdown_fast(WRITER_SHUTDOWN_TIMEOUT);
        }
    }
}
