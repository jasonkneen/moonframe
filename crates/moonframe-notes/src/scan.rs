//! Bringing the index in step with the folder: every markdown file is
//! looked at by size and time, read again only when those changed, and
//! parsed again only when its text did. Files are parsed on every core;
//! the index is written in one transaction.

use {
    crate::{
        Error,
        index::{Index, Stamp},
        parse::{self, Note},
    },
    std::{
        collections::HashMap,
        fs,
        path::{Path, PathBuf},
        sync::atomic::{AtomicBool, Ordering},
        thread,
        time::UNIX_EPOCH,
    },
    walkdir::WalkDir,
};

/// Largest file indexed; bigger ones are left out (and reported).
pub const MAX_FILE: u64 = 4 * 1024 * 1024;

/// What a scan did.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize)]
pub struct Report {
    pub files: usize,
    pub parsed: usize,
    pub removed: usize,
    /// Files skipped: too large, or not UTF-8.
    pub skipped: Vec<String>,
}

/// Whether `relative` (a vault path) is a note the vault indexes: a `.md`
/// file outside hidden folders (`.git`, `.obsidian`, `.commonplace`).
pub fn is_note(relative: &str) -> bool {
    let is_markdown = Path::new(relative)
        .extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("md"));
    is_markdown
        && !relative
            .split('/')
            .any(|part| part.starts_with('.') || part.is_empty())
}

/// The vault path of `file` under `root`, `/`-separated.
pub fn relative(root: &Path, file: &Path) -> Option<String> {
    let relative = file.strip_prefix(root).ok()?;
    let parts: Vec<String> = relative
        .components()
        .map(|part| part.as_os_str().to_string_lossy().into_owned())
        .collect();
    Some(parts.join("/"))
}

pub(crate) fn stamp_of(file: &Path) -> Option<(i64, i64)> {
    let meta = fs::metadata(file).ok()?;
    let mtime = meta
        .modified()
        .ok()?
        .duration_since(UNIX_EPOCH)
        .ok()?
        .as_millis();
    Some((
        i64::try_from(mtime).unwrap_or(i64::MAX),
        i64::try_from(meta.len()).unwrap_or(i64::MAX),
    ))
}

/// Every note file under `root`, with its size and time, stopping early if
/// `cancel` becomes true.
fn walk(root: &Path, cancel: Option<&AtomicBool>) -> Vec<(String, PathBuf, i64, i64)> {
    let mut out = Vec::new();
    let walker = WalkDir::new(root)
        .follow_links(false)
        .into_iter()
        .filter_entry(|entry| {
            entry.depth() == 0 || !entry.file_name().to_string_lossy().starts_with('.')
        });
    for entry in walker.flatten() {
        if cancel.is_some_and(|flag| flag.load(Ordering::Relaxed)) {
            break;
        }
        if !entry.file_type().is_file() {
            continue;
        }
        let Some(relative) = relative(root, entry.path()) else {
            continue;
        };
        if !is_note(&relative) {
            continue;
        }
        if let Some((mtime, size)) = stamp_of(entry.path()) {
            out.push((relative, entry.path().to_path_buf(), mtime, size));
        }
    }
    out
}

/// Parsed diff between a vault on disk and a previous stamp snapshot.
pub(crate) struct ScanBatch {
    pub report: Report,
    pub changed: Vec<(Note, Stamp)>,
    pub removed: Vec<String>,
    pub touched: Vec<(String, Stamp)>,
    #[cfg(feature = "provider")]
    pub expected_hashes: HashMap<String, Option<String>>,
}

/// Walks `root` and parses changed files on every core without holding any
/// SQLite connection or lock.
pub(crate) fn prepare_scan(root: &Path, known: HashMap<String, Stamp>) -> ScanBatch {
    prepare_scan_inner(root, known, None)
}

/// Cancellable variant of [`prepare_scan`] for background vault scans.
#[cfg(feature = "provider")]
pub(crate) fn prepare_scan_cancellable(
    root: &Path,
    known: HashMap<String, Stamp>,
    cancel: &AtomicBool,
) -> ScanBatch {
    prepare_scan_inner(root, known, Some(cancel))
}

fn prepare_scan_inner(
    root: &Path,
    known: HashMap<String, Stamp>,
    cancel: Option<&AtomicBool>,
) -> ScanBatch {
    let files = walk(root, cancel);
    if cancel.is_some_and(|flag| flag.load(Ordering::Relaxed)) {
        return ScanBatch {
            report: Report::default(),
            changed: Vec::new(),
            removed: Vec::new(),
            touched: Vec::new(),
            #[cfg(feature = "provider")]
            expected_hashes: HashMap::new(),
        };
    }
    let mut report = Report {
        files: files.len(),
        ..Report::default()
    };
    let mut seen = std::collections::HashSet::with_capacity(files.len());
    let mut to_read = Vec::new();
    for (relative, file, mtime, size) in files {
        seen.insert(relative.clone());
        match known.get(&relative) {
            Some(stamp) if stamp.mtime == mtime && stamp.size == size => {},
            _ => to_read.push((relative, file, mtime, size)),
        }
    }
    let mut removed: Vec<String> = known
        .keys()
        .filter(|path| !seen.contains(*path))
        .cloned()
        .collect();

    let results = read_all(to_read, cancel);
    if cancel.is_some_and(|flag| flag.load(Ordering::Relaxed)) {
        return ScanBatch {
            report: Report::default(),
            changed: Vec::new(),
            removed: Vec::new(),
            touched: Vec::new(),
            #[cfg(feature = "provider")]
            expected_hashes: HashMap::new(),
        };
    }
    let mut changed: Vec<(Note, Stamp)> = Vec::new();
    let mut touched = Vec::new();
    for result in results {
        match result {
            Read::Note(note, stamp) => {
                if known
                    .get(&note.path)
                    .is_some_and(|old| old.hash == stamp.hash)
                {
                    touched.push((note.path.clone(), stamp));
                } else {
                    changed.push((*note, stamp));
                }
            },
            Read::Skipped(path) => {
                // Indexed before, too large or not UTF-8 now: its old text goes.
                if known.contains_key(&path) {
                    removed.push(path.clone());
                }
                report.skipped.push(path);
            },
        }
    }
    report.parsed = changed.len();
    report.removed = removed.len();
    report.skipped.sort();
    #[cfg(feature = "provider")]
    let expected_hashes = {
        let mut expected_hashes =
            HashMap::with_capacity(changed.len() + removed.len() + touched.len());
        for (note, _) in &changed {
            expected_hashes.insert(
                note.path.clone(),
                known.get(&note.path).map(|stamp| stamp.hash.clone()),
            );
        }
        for path in &removed {
            expected_hashes.insert(
                path.clone(),
                known.get(path).map(|stamp| stamp.hash.clone()),
            );
        }
        for (path, _) in &touched {
            expected_hashes.insert(
                path.clone(),
                known.get(path).map(|stamp| stamp.hash.clone()),
            );
        }
        expected_hashes
    };
    ScanBatch {
        report,
        changed,
        removed,
        touched,
        #[cfg(feature = "provider")]
        expected_hashes,
    }
}

/// Brings `index` in step with every file under `root`.
pub(crate) fn scan(root: &Path, index: &mut Index) -> Result<Report, Error> {
    let known: HashMap<String, Stamp> = index.stamps()?.into_iter().collect();
    let batch = prepare_scan(root, known);
    index.apply(&batch.changed, &batch.removed, &batch.touched)?;
    Ok(batch.report)
}

/// Reads and parses a set of vault paths in parallel without holding SQLite.
pub(crate) fn prepare_refresh_batch(
    root: &Path,
    paths: &[String],
) -> (Vec<(Note, Stamp)>, Vec<String>) {
    prepare_refresh_batch_inner(root, paths, None)
}

/// Cancellable variant of [`prepare_refresh_batch`] for background refreshes.
#[cfg(feature = "provider")]
pub(crate) fn prepare_refresh_batch_cancellable(
    root: &Path,
    paths: &[String],
    cancel: &AtomicBool,
) -> (Vec<(Note, Stamp)>, Vec<String>) {
    prepare_refresh_batch_inner(root, paths, Some(cancel))
}

fn prepare_refresh_batch_inner(
    root: &Path,
    paths: &[String],
    cancel: Option<&AtomicBool>,
) -> (Vec<(Note, Stamp)>, Vec<String>) {
    let mut to_read = Vec::new();
    let mut removed = Vec::new();
    for relative in paths {
        if cancel.is_some_and(|flag| flag.load(Ordering::Relaxed)) {
            return (Vec::new(), Vec::new());
        }
        let file = root.join(relative);
        if !is_note(relative) || !file.is_file() {
            removed.push(relative.clone());
        } else if let Some((mtime, size)) = stamp_of(&file) {
            to_read.push((relative.clone(), file, mtime, size));
        } else {
            removed.push(relative.clone());
        }
    }
    let mut changed = Vec::new();
    for result in read_all(to_read, cancel) {
        match result {
            Read::Note(note, stamp) => changed.push((*note, stamp)),
            Read::Skipped(path) => removed.push(path),
        }
    }
    if cancel.is_some_and(|flag| flag.load(Ordering::Relaxed)) {
        return (Vec::new(), Vec::new());
    }
    (changed, removed)
}

/// Reads and indexes one file again (after a write or a watcher's event).
/// A file gone, too large or not a note is removed from the index.
pub(crate) fn refresh(root: &Path, index: &mut Index, relative: &str) -> Result<(), Error> {
    let (changed, removed) = prepare_refresh_batch(root, &[relative.to_string()]);
    index.apply(&changed, &removed, &[])
}

enum Read {
    Note(Box<Note>, Stamp),
    Skipped(String),
}

fn read_one(relative: String, file: &Path) -> Read {
    let Some((mtime, size)) = stamp_of(file) else {
        return Read::Skipped(relative);
    };
    if size as u64 > MAX_FILE {
        return Read::Skipped(relative);
    }
    match fs::read_to_string(file) {
        Ok(source) => {
            let note = parse::parse(&relative, &source);
            let stamp = Stamp {
                mtime,
                size,
                hash: note.hash.clone(),
            };
            Read::Note(Box::new(note), stamp)
        },
        Err(_) => Read::Skipped(relative),
    }
}

/// Reads and parses files on every core, stopping early if `cancel` is set.
fn read_all(files: Vec<(String, PathBuf, i64, i64)>, cancel: Option<&AtomicBool>) -> Vec<Read> {
    if files.len() < 64 {
        let mut out = Vec::with_capacity(files.len());
        for (relative, file, ..) in files {
            if cancel.is_some_and(|flag| flag.load(Ordering::Relaxed)) {
                break;
            }
            out.push(read_one(relative, &file));
        }
        return out;
    }
    let workers = thread::available_parallelism()
        .map_or(4, |count| count.get())
        .min(16);
    let chunk = files.len().div_ceil(workers);
    let mut chunks: Vec<Vec<(String, PathBuf, i64, i64)>> = Vec::new();
    let mut files = files.into_iter().peekable();
    while files.peek().is_some() {
        chunks.push(files.by_ref().take(chunk).collect());
    }
    thread::scope(|scope| {
        let handles: Vec<_> = chunks
            .into_iter()
            .map(|chunk| {
                scope.spawn(move || {
                    let mut out = Vec::with_capacity(chunk.len());
                    for (relative, file, ..) in chunk {
                        if cancel.is_some_and(|flag| flag.load(Ordering::Relaxed)) {
                            break;
                        }
                        out.push(read_one(relative, &file));
                    }
                    out
                })
            })
            .collect();
        handles
            .into_iter()
            .flat_map(|handle| handle.join().unwrap_or_default())
            .collect()
    })
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn a_full_scan_drops_notes_that_became_unreadable() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        fs::write(root.join("a.md"), "# A\nkeep me\n").unwrap();
        fs::write(root.join("b.md"), "# B\nbinary soon\n").unwrap();
        let mut index = Index::in_memory().unwrap();
        scan(root, &mut index).unwrap();
        assert_eq!(index.stamps().unwrap().len(), 2);
        // Not UTF-8 any more, and a different size so the scan reads it.
        fs::write(root.join("b.md"), b"\xff\xfe not text at all").unwrap();
        let report = scan(root, &mut index).unwrap();
        assert_eq!(report.skipped, vec!["b.md"]);
        assert_eq!(report.removed, 1);
        let paths: Vec<String> = index
            .stamps()
            .unwrap()
            .into_iter()
            .map(|(path, _)| path)
            .collect();
        assert_eq!(paths, vec!["a.md"]);
        assert!(index.search("binary", 0, 10).unwrap().is_empty());
    }

    #[test]
    fn notes_are_markdown_outside_hidden_folders() {
        assert!(is_note("notes/A.md"));
        assert!(is_note("B.MD"));
        assert!(!is_note(".obsidian/x.md"));
        assert!(!is_note("notes/.hidden.md"));
        assert!(!is_note("raw/paper.pdf"));
    }
}
