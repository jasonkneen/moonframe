//! The derived index: one SQLite file in `.commonplace/` holding what the
//! parser found in every note, a full-text index (FTS5) and each link
//! resolved to the note it points at. It is only ever filled from files and
//! can be deleted at any time: a schema it does not know is dropped and
//! rebuilt, never migrated.

// keep-sorted start
mod graph;
mod query;
mod relations;
mod resolve;
// keep-sorted end

pub use {
    graph::{GraphNode, LocalGraph},
    query::{
        Backlink, Hit, Listed, MATCH_END, MATCH_START, Mention, NoteInfo, Order, Outgoing,
        TagCount, TaskRow, Unresolved,
    },
    relations::{
        CitationRow, EmbedRef, GlossaryTerm, KNOWN_RELATIONS, KeptFileRow, RelationGroup,
        RelationLink, RelationWords, TagSuggestion, TypeCount, relation_words,
    },
};

use {
    crate::{Error, parse::Note, text},
    resolve::Resolver,
    rusqlite::{
        Connection, OpenFlags, OptionalExtension, Transaction, TransactionBehavior, params,
    },
    std::{
        collections::HashSet,
        path::{Path, PathBuf},
        time::{Duration, Instant},
    },
};

/// Result of a SQLite `PRAGMA wal_checkpoint(...)` call.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct WalCheckpoint {
    /// Non-zero when a reader prevented all frames from being checkpointed.
    pub busy: i64,
    /// Total frames currently in the WAL file.
    pub log_frames: i64,
    /// Frames successfully moved from the WAL back into the database file.
    pub checkpointed_frames: i64,
}

/// A read-only transaction: one consistent snapshot without acquiring the
/// write lock, even on connections whose default behavior is `IMMEDIATE`.
pub(crate) fn read_transaction(db: &Connection) -> rusqlite::Result<Transaction<'_>> {
    Transaction::new_unchecked(db, TransactionBehavior::Deferred)
}

pub(crate) fn is_busy(error: &rusqlite::Error) -> bool {
    matches!(
        error.sqlite_error_code(),
        Some(rusqlite::ErrorCode::DatabaseBusy | rusqlite::ErrorCode::DatabaseLocked)
    )
}

/// Enable WAL mode without failing on simultaneous first-open races, where
/// SQLite returns `SQLITE_BUSY` immediately instead of waiting `busy_timeout`.
fn enable_wal(db: &Connection) -> rusqlite::Result<()> {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        match db.pragma_query_value::<String, _>(None, "journal_mode", |row| row.get(0)) {
            Ok(mode) if mode.eq_ignore_ascii_case("wal") => return Ok(()),
            Ok(_) => {},
            Err(error) if is_busy(&error) && Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(10));
                continue;
            },
            Err(error) => return Err(error),
        }
        match db.pragma_update(None, "journal_mode", "WAL") {
            Ok(()) => return Ok(()),
            Err(error) if is_busy(&error) && Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(10));
            },
            Err(error) => return Err(error),
        }
    }
}

/// Bump when the tables change: an index of another version is rebuilt.
const SCHEMA: i64 = 4;

const TABLES: &str = "
CREATE TABLE notes (
    id INTEGER PRIMARY KEY,
    path TEXT NOT NULL UNIQUE,
    path_key TEXT NOT NULL,
    title TEXT NOT NULL,
    title_key TEXT NOT NULL,
    note_id TEXT,
    kind TEXT,
    owner TEXT NOT NULL,
    mtime INTEGER NOT NULL,
    -- When the note last changed: its `updated` property, else the file's time.
    sort_time INTEGER NOT NULL,
    size INTEGER NOT NULL,
    hash TEXT NOT NULL,
    words INTEGER NOT NULL,
    excerpt TEXT NOT NULL,
    props TEXT NOT NULL
);
CREATE INDEX notes_path_key ON notes(path_key);
CREATE INDEX notes_title_key ON notes(title_key);
CREATE INDEX notes_mtime ON notes(mtime);
CREATE INDEX notes_sort_time ON notes(sort_time);
CREATE TABLE aliases (note INTEGER NOT NULL REFERENCES notes(id) ON DELETE CASCADE, alias TEXT NOT NULL, key TEXT NOT NULL);
CREATE INDEX aliases_key ON aliases(key);
CREATE INDEX aliases_note ON aliases(note);
CREATE TABLE links (
    note INTEGER NOT NULL REFERENCES notes(id) ON DELETE CASCADE,
    target TEXT NOT NULL,
    target_key TEXT NOT NULL,
    -- The key's last segment, to find `[[folder/name]]` links by name.
    target_name TEXT NOT NULL,
    anchor TEXT,
    display TEXT,
    kind TEXT NOT NULL,
    property TEXT,
    embed_mode TEXT,
    line INTEGER NOT NULL,
    context TEXT NOT NULL,
    dst INTEGER REFERENCES notes(id) ON DELETE SET NULL
);
CREATE INDEX links_note ON links(note);
CREATE INDEX links_dst ON links(dst);
CREATE INDEX links_target_key ON links(target_key);
CREATE INDEX links_target_name ON links(target_name);
CREATE INDEX links_property ON links(property);
CREATE TABLE kept_files (
    note INTEGER NOT NULL REFERENCES notes(id) ON DELETE CASCADE,
    label TEXT NOT NULL,
    path TEXT NOT NULL,
    kind TEXT NOT NULL,
    line INTEGER NOT NULL
);
CREATE INDEX kept_files_note ON kept_files(note);
CREATE INDEX kept_files_path ON kept_files(path);
CREATE TABLE citations (
    note INTEGER NOT NULL REFERENCES notes(id) ON DELETE CASCADE,
    label TEXT NOT NULL,
    raw TEXT NOT NULL,
    author TEXT,
    target TEXT,
    url TEXT,
    line INTEGER NOT NULL
);
CREATE INDEX citations_note ON citations(note);
CREATE TABLE tags (note INTEGER NOT NULL REFERENCES notes(id) ON DELETE CASCADE, tag TEXT NOT NULL, key TEXT NOT NULL);
CREATE INDEX tags_key ON tags(key);
CREATE INDEX tags_note ON tags(note);
CREATE TABLE props (note INTEGER NOT NULL REFERENCES notes(id) ON DELETE CASCADE, key TEXT NOT NULL, value TEXT NOT NULL);
CREATE INDEX props_key ON props(key);
CREATE INDEX props_note ON props(note);
CREATE TABLE headings (note INTEGER NOT NULL REFERENCES notes(id) ON DELETE CASCADE, level INTEGER NOT NULL, text TEXT NOT NULL, line INTEGER NOT NULL);
CREATE INDEX headings_note ON headings(note);
CREATE TABLE blocks (note INTEGER NOT NULL REFERENCES notes(id) ON DELETE CASCADE, anchor TEXT NOT NULL, text TEXT NOT NULL, line INTEGER NOT NULL);
CREATE INDEX blocks_note ON blocks(note);
CREATE TABLE tasks (note INTEGER NOT NULL REFERENCES notes(id) ON DELETE CASCADE, done INTEGER NOT NULL, text TEXT NOT NULL, line INTEGER NOT NULL);
CREATE INDEX tasks_note ON tasks(note);
CREATE INDEX tasks_done ON tasks(done);
CREATE VIRTUAL TABLE fts USING fts5(title, aliases, body, tokenize = 'unicode61 remove_diacritics 2', prefix = '2 3');
";

/// Past this many notes and names in one batch, links are resolved all
/// at once rather than by name.
const LARGE_BATCH: usize = 256;

/// What the index knows of a file on disk, to tell whether to read it again.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Stamp {
    pub mtime: i64,
    pub size: i64,
    pub hash: String,
}

pub struct Index {
    db: Connection,
}

impl Index {
    /// Opens the index at `file`, creating it, or rebuilding it empty when it
    /// was made by another schema or cannot be read.
    pub fn open(file: &Path) -> Result<Self, Error> {
        match Self::try_open(file) {
            Ok(index) => Ok(index),
            Err(Error::Index(error)) if is_busy(&error) => Err(Error::Index(error)),
            Err(_) => {
                // A derived file: start it over rather than fail the vault.
                for suffix in ["", "-wal", "-shm"] {
                    let mut name = file.as_os_str().to_owned();
                    name.push(suffix);
                    let _ = std::fs::remove_file(name);
                }
                Self::try_open(file)
            },
        }
    }

    /// Opens an existing index strictly read-only (`SQLITE_OPEN_READ_ONLY |
    /// SQLITE_OPEN_NO_MUTEX`, `TransactionBehavior::Deferred`, and
    /// `PRAGMA query_only = ON`). Checks `user_version` without acquiring any
    /// write lock and fails if the schema version does not match.
    pub fn open_read_only(file: &Path) -> Result<Self, Error> {
        let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
        let mut db = Connection::open_with_flags(file, flags)?;
        db.set_transaction_behavior(TransactionBehavior::Deferred);
        db.busy_timeout(Duration::from_secs(10))?;
        let version: i64 = db.pragma_query_value(None, "user_version", |row| row.get(0))?;
        if version != SCHEMA {
            return Err(Error::Invalid(format!(
                "index schema version {version}, expected {SCHEMA}"
            )));
        }
        db.pragma_update(None, "query_only", "ON")?;
        Ok(Self { db })
    }

    /// An index in memory, for tests and one-off commands.
    pub(crate) fn in_memory() -> Result<Self, Error> {
        let mut db = Connection::open_in_memory()?;
        db.set_transaction_behavior(TransactionBehavior::Immediate);
        Self::prepare(db)
    }

    fn try_open(file: &Path) -> Result<Self, Error> {
        let mut db = Connection::open(file)?;
        db.set_transaction_behavior(TransactionBehavior::Immediate);
        db.busy_timeout(Duration::from_secs(10))?;
        enable_wal(&db)?;
        db.pragma_update(None, "synchronous", "NORMAL")?;
        Self::prepare(db)
    }

    fn prepare(mut db: Connection) -> Result<Self, Error> {
        db.pragma_update(None, "foreign_keys", "ON")?;
        let version: i64 = db.pragma_query_value(None, "user_version", |row| row.get(0))?;
        if version != SCHEMA {
            let tx = db.transaction()?;
            // Re-check inside the immediate transaction so simultaneous cold
            // openers never rebuild a schema another thread just initialized.
            let current: i64 = tx.pragma_query_value(None, "user_version", |row| row.get(0))?;
            if current != SCHEMA {
                let tables: Vec<String> = tx
                    .prepare("SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%' AND name NOT LIKE 'fts_%'")?
                    .query_map([], |row| row.get(0))?
                    .collect::<Result<_, _>>()?;
                for table in tables {
                    tx.execute_batch(&format!("DROP TABLE IF EXISTS \"{table}\";"))?;
                }
                tx.execute_batch(TABLES)?;
                tx.pragma_update(None, "user_version", SCHEMA)?;
            }
            tx.commit()?;
        }
        Ok(Self { db })
    }

    /// Run a non-blocking `PRAGMA wal_checkpoint(PASSIVE)` on this connection.
    pub fn wal_checkpoint_passive(&self) -> Result<WalCheckpoint, Error> {
        self.wal_checkpoint("PASSIVE")
    }

    /// Run `PRAGMA wal_checkpoint(TRUNCATE)` on this connection (clean shutdown).
    pub fn wal_checkpoint_truncate(&self) -> Result<WalCheckpoint, Error> {
        self.wal_checkpoint("TRUNCATE")
    }

    /// Run `PRAGMA wal_checkpoint(TRUNCATE)` without waiting on `busy_timeout`.
    ///
    /// If another reader is mid-query during shutdown, returns immediately and
    /// falls back to a non-blocking `PASSIVE` checkpoint so shutdown never
    /// stalls for `busy_timeout`.
    pub fn wal_checkpoint_truncate_nowait(&self) -> Result<WalCheckpoint, Error> {
        let _ = self.db.busy_timeout(Duration::ZERO);
        let result = self.wal_checkpoint("TRUNCATE");
        let _ = self.db.busy_timeout(Duration::from_secs(10));
        match result {
            Ok(cp) if cp.busy == 0 => Ok(cp),
            Ok(_) | Err(_) => self.wal_checkpoint_passive(),
        }
    }

    fn wal_checkpoint(&self, mode: &str) -> Result<WalCheckpoint, Error> {
        let sql = format!("PRAGMA wal_checkpoint({mode})");
        let checkpoint = self.db.query_row(&sql, [], |row| {
            Ok(WalCheckpoint {
                busy: row.get(0)?,
                log_frames: row.get(1)?,
                checkpointed_frames: row.get(2)?,
            })
        })?;
        Ok(checkpoint)
    }

    pub(crate) fn disable_wal_autocheckpoint(&self) -> Result<(), Error> {
        self.db.pragma_update(None, "wal_autocheckpoint", 0i64)?;
        Ok(())
    }

    pub(crate) fn set_journal_size_limit(&self, bytes: i64) -> Result<(), Error> {
        self.db.pragma_update(None, "journal_size_limit", bytes)?;
        Ok(())
    }

    pub(crate) fn path(&self) -> Option<PathBuf> {
        self.db
            .path()
            .filter(|path| !path.is_empty())
            .map(PathBuf::from)
    }

    #[cfg(feature = "provider")]
    pub(crate) fn interrupt_handle(&self) -> rusqlite::InterruptHandle {
        self.db.get_interrupt_handle()
    }

    /// Re-reads and indexes one note file at `relative` under `root` (or
    /// removes it from the index if missing or unreadable).
    pub fn refresh_file(&mut self, root: &Path, relative: &str) -> Result<(), Error> {
        crate::scan::refresh(root, self, relative)
    }

    /// Every indexed path with its stamp.
    pub(crate) fn stamps(&self) -> Result<Vec<(String, Stamp)>, Error> {
        let mut statement = self
            .db
            .prepare("SELECT path, mtime, size, hash FROM notes")?;
        let rows = statement.query_map([], |row| {
            Ok((row.get::<_, String>(0)?, Stamp {
                mtime: row.get(1)?,
                size: row.get(2)?,
                hash: row.get(3)?,
            }))
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Applies a batch: notes read again, files gone, and stamps of files
    /// whose time changed but not their text. Links are resolved again where
    /// the batch could change what they point at.
    pub(crate) fn apply(
        &mut self,
        changed: &[(Note, Stamp)],
        removed: &[String],
        touched: &[(String, Stamp)],
    ) -> Result<(), Error> {
        if changed.is_empty() && removed.is_empty() && touched.is_empty() {
            return Ok(());
        }
        let tx = self.db.transaction()?;
        // Names whose resolution may change: those of notes leaving and coming.
        let mut keys: HashSet<String> = HashSet::new();
        for path in removed {
            names_of(&tx, path, &mut keys)?;
            delete(&tx, path)?;
        }
        let mut fresh = Vec::with_capacity(changed.len());
        for (note, stamp) in changed {
            names_of(&tx, &note.path, &mut keys)?;
            delete(&tx, &note.path)?;
            keys.insert(text::key(&note.path));
            keys.insert(text::key(&note.title));
            keys.extend(note.aliases.iter().map(|alias| text::key(alias)));
            fresh.push(insert(&tx, note, stamp)?);
        }
        for (path, stamp) in touched {
            tx.execute(
                "UPDATE notes SET mtime = ?2, size = ?3 WHERE path = ?1",
                params![path, stamp.mtime, stamp.size],
            )?;
        }
        let resolver = Resolver::load(&tx)?;
        if fresh.len() + keys.len() > LARGE_BATCH {
            // One pass over every link beats a query per name.
            resolver.resolve_all(&tx)?;
        } else {
            resolver.resolve_notes(&tx, &fresh)?;
            resolver.resolve_keys(&tx, &keys)?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Applies a bounded background chunk with optimistic concurrency checks
    /// against `expected_hashes` (the hash each path held when the scan started,
    /// or `None` if absent). Any path whose DB hash changed meanwhile (e.g. via
    /// an interactive `write_high` save) is skipped so a background scan never
    /// clobbers a newer edit.
    #[cfg(feature = "provider")]
    pub(crate) fn apply_chunk_guarded(
        &mut self,
        changed: &[(Note, Stamp)],
        removed: &[String],
        touched: &[(String, Stamp)],
        expected_hashes: &std::collections::HashMap<String, Option<String>>,
        resolve_links: bool,
    ) -> Result<usize, Error> {
        if changed.is_empty() && removed.is_empty() && touched.is_empty() {
            return Ok(0);
        }
        let tx = self.db.transaction()?;
        let mut keys: HashSet<String> = HashSet::new();
        let mut applied = 0usize;
        for path in removed {
            if !hash_matches(&tx, path, expected_hashes.get(path))? {
                continue;
            }
            if resolve_links {
                names_of(&tx, path, &mut keys)?;
            }
            delete(&tx, path)?;
            applied += 1;
        }
        let mut fresh = Vec::with_capacity(changed.len());
        for (note, stamp) in changed {
            if !hash_matches(&tx, &note.path, expected_hashes.get(&note.path))? {
                continue;
            }
            if resolve_links {
                names_of(&tx, &note.path, &mut keys)?;
                keys.insert(text::key(&note.path));
                keys.insert(text::key(&note.title));
                keys.extend(note.aliases.iter().map(|alias| text::key(alias)));
            }
            delete(&tx, &note.path)?;
            fresh.push(insert(&tx, note, stamp)?);
            applied += 1;
        }
        for (path, stamp) in touched {
            if !hash_matches(&tx, path, expected_hashes.get(path))? {
                continue;
            }
            tx.execute(
                "UPDATE notes SET mtime = ?2, size = ?3 WHERE path = ?1",
                params![path, stamp.mtime, stamp.size],
            )?;
        }
        if resolve_links && (!fresh.is_empty() || !keys.is_empty()) {
            let resolver = Resolver::load(&tx)?;
            if fresh.len() + keys.len() > LARGE_BATCH {
                resolver.resolve_all(&tx)?;
            } else {
                resolver.resolve_notes(&tx, &fresh)?;
                resolver.resolve_keys(&tx, &keys)?;
            }
        }
        tx.commit()?;
        Ok(applied)
    }

    /// Computes every `(link_rowid, new_dst)` update needed across the index
    /// using a read-only `Deferred` snapshot (never takes a write lock).
    #[cfg(feature = "provider")]
    pub(crate) fn compute_link_updates(&self) -> Result<Vec<(i64, Option<i64>)>, Error> {
        let tx = read_transaction(&self.db)?;
        let resolver = Resolver::load(&tx)?;
        let updates = resolver.compute_all_updates(&tx)?;
        tx.finish()?;
        Ok(updates)
    }

    /// Applies a bounded slice of precomputed `(link_rowid, dst)` updates.
    #[cfg(feature = "provider")]
    pub(crate) fn apply_link_updates(
        &mut self,
        updates: &[(i64, Option<i64>)],
    ) -> Result<(), Error> {
        if updates.is_empty() {
            return Ok(());
        }
        let tx = self.db.transaction()?;
        {
            let mut statement = tx.prepare_cached("UPDATE links SET dst = ?2 WHERE rowid = ?1")?;
            for &(rowid, dst) in updates {
                statement.execute(params![rowid, dst])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// The note at `path`, by its row.
    pub(crate) fn row_of(&self, path: &str) -> Result<Option<i64>, Error> {
        Ok(self
            .db
            .query_row("SELECT id FROM notes WHERE path = ?1", [path], |row| {
                row.get(0)
            })
            .optional()?)
    }

    /// The stored content hash of `path`, when indexed.
    #[cfg(feature = "provider")]
    pub(crate) fn hash_of(&self, path: &str) -> Result<Option<String>, Error> {
        Ok(self
            .db
            .query_row("SELECT hash FROM notes WHERE path = ?1", [path], |row| {
                row.get(0)
            })
            .optional()?)
    }

    pub(crate) fn db(&self) -> &Connection {
        &self.db
    }
}

/// Whether the current DB hash for `path` still matches `expected` (the hash
/// observed when the background scan started, or `None` if not tracked).
#[cfg(feature = "provider")]
fn hash_matches(
    tx: &Transaction,
    path: &str,
    expected: Option<&Option<String>>,
) -> Result<bool, Error> {
    let Some(expected) = expected else {
        return Ok(true);
    };
    let current: Option<String> = tx
        .query_row("SELECT hash FROM notes WHERE path = ?1", [path], |row| {
            row.get(0)
        })
        .optional()?;
    Ok(current.as_deref() == expected.as_deref())
}

/// The keys `path`'s indexed note answers to now (before it changes).
fn names_of(tx: &Transaction, path: &str, keys: &mut HashSet<String>) -> Result<(), Error> {
    let found: Option<(i64, String, String)> = tx
        .query_row(
            "SELECT id, path_key, title_key FROM notes WHERE path = ?1",
            [path],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()?;
    let Some((id, path_key, title_key)) = found else {
        return Ok(());
    };
    keys.insert(path_key);
    keys.insert(title_key);
    let mut statement = tx.prepare_cached("SELECT key FROM aliases WHERE note = ?1")?;
    for alias in statement.query_map([id], |row| row.get::<_, String>(0))? {
        keys.insert(alias?);
    }
    Ok(())
}

fn delete(tx: &Transaction, path: &str) -> Result<(), Error> {
    let id: Option<i64> = tx
        .query_row("SELECT id FROM notes WHERE path = ?1", [path], |row| {
            row.get(0)
        })
        .optional()?;
    if let Some(id) = id {
        tx.execute("DELETE FROM fts WHERE rowid = ?1", [id])?;
        tx.execute("DELETE FROM notes WHERE id = ?1", [id])?;
    }
    Ok(())
}

/// When `note` last changed, in milliseconds: its `updated` (or `modified`)
/// property when it has one (an import keeps the source's dates there),
/// else `mtime`, the file's.
fn sort_time(note: &Note, mtime: i64) -> i64 {
    ["updated", "modified"]
        .iter()
        .filter_map(|key| note.props.get(*key).and_then(serde_json::Value::as_str))
        .find_map(text::parse_time)
        .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
        .and_then(|since| i64::try_from(since.as_millis()).ok())
        .unwrap_or(mtime)
}

fn insert(tx: &Transaction, note: &Note, stamp: &Stamp) -> Result<i64, Error> {
    let props = serde_json::to_string(&note.props).unwrap_or_else(|_| "{}".to_string());
    tx.prepare_cached(
        "INSERT INTO notes (path, path_key, title, title_key, note_id, kind, owner, mtime, sort_time, size, hash, words, excerpt, props)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)",
    )?
    .execute(params![
        note.path,
        text::key(&note.path),
        note.title,
        text::key(&note.title),
        note.id,
        note.kind,
        note.owner.as_str(),
        stamp.mtime,
        sort_time(note, stamp.mtime),
        stamp.size,
        stamp.hash,
        note.words,
        note.excerpt,
        props,
    ])?;
    let id = tx.last_insert_rowid();
    {
        let mut statement =
            tx.prepare_cached("INSERT INTO aliases (note, alias, key) VALUES (?1, ?2, ?3)")?;
        for alias in &note.aliases {
            statement.execute(params![id, alias, text::key(alias)])?;
        }
    }
    {
        let mut statement = tx.prepare_cached(
            "INSERT INTO links (note, target, target_key, target_name, anchor, display, kind, property, embed_mode, line, context) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
        )?;
        for link in &note.links {
            let key = text::key(&link.target);
            let name = key.rsplit('/').next().unwrap_or(&key).to_string();
            statement.execute(params![
                id,
                link.target,
                key,
                name,
                link.anchor,
                link.display,
                link.kind.as_str(),
                link.property,
                link.embed_mode.map(|mode| mode.as_str()),
                link.line,
                link.context,
            ])?;
        }
    }
    {
        let mut statement = tx.prepare_cached(
            "INSERT INTO kept_files (note, label, path, kind, line) VALUES (?1, ?2, ?3, ?4, ?5)",
        )?;
        for file in &note.kept_files {
            statement.execute(params![
                id,
                file.label,
                file.path,
                file.kind.as_str(),
                file.line
            ])?;
        }
    }
    {
        let mut statement = tx.prepare_cached(
            "INSERT INTO citations (note, label, raw, author, target, url, line) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        )?;
        for citation in &note.citations {
            statement.execute(params![
                id,
                citation.label,
                citation.raw,
                citation.author,
                citation.target,
                citation.url,
                citation.line,
            ])?;
        }
    }
    {
        let mut statement =
            tx.prepare_cached("INSERT INTO tags (note, tag, key) VALUES (?1, ?2, ?3)")?;
        for tag in &note.tags {
            statement.execute(params![id, tag, tag.to_lowercase()])?;
        }
    }
    {
        let mut statement =
            tx.prepare_cached("INSERT INTO props (note, key, value) VALUES (?1, ?2, ?3)")?;
        for (key, value) in &note.props {
            statement.execute(params![id, key.to_lowercase(), value.to_string()])?;
        }
    }
    {
        let mut statement = tx.prepare_cached(
            "INSERT INTO headings (note, level, text, line) VALUES (?1, ?2, ?3, ?4)",
        )?;
        for heading in &note.headings {
            statement.execute(params![id, heading.level, heading.text, heading.line])?;
        }
    }
    {
        let mut statement = tx.prepare_cached(
            "INSERT INTO blocks (note, anchor, text, line) VALUES (?1, ?2, ?3, ?4)",
        )?;
        for block in &note.blocks {
            statement.execute(params![id, block.anchor, block.text, block.line])?;
        }
    }
    {
        let mut statement = tx
            .prepare_cached("INSERT INTO tasks (note, done, text, line) VALUES (?1, ?2, ?3, ?4)")?;
        for task in &note.tasks {
            statement.execute(params![id, task.done, task.text, task.line])?;
        }
    }
    tx.prepare_cached("INSERT INTO fts (rowid, title, aliases, body) VALUES (?1, ?2, ?3, ?4)")?
        .execute(params![id, note.title, note.aliases.join(" "), note.body])?;
    Ok(id)
}
