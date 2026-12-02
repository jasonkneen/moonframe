//! Pure-Rust `gitoxide` (`gix`) plumbing: repository auto-init, cross-process
//! write locking, canonical Git tree construction, atomic commits, index sync,
//! tree diffs, and worktree external-edit detection.

use {
    super::{Actor, ChangeKind, ChangedPath, now_secs},
    crate::{Error, scan},
    gix::{
        ObjectId, Repository,
        actor::SignatureRef,
        bstr::{BString, ByteSlice},
        date::Time,
        objs::{Tree, tree},
    },
    std::{
        collections::BTreeMap,
        fs::{self, OpenOptions},
        io::Write as _,
        path::{Path, PathBuf},
        thread,
        time::{Duration, SystemTime, UNIX_EPOCH},
    },
    walkdir::WalkDir,
};

const LOCK_FILE: &str = "moonbase-write.lock";
const LOCK_STALE_SECS: u64 = 30;
const LOCK_ATTEMPTS: usize = 40;
const LOCK_BACKOFF: Duration = Duration::from_millis(50);

const DEFAULT_GITIGNORE: &str = "\
.*.tmp
.DS_Store
.commonplace/
.obsidian/
.trash/
attachments/
raw/assets/
";

/// Cross-process `O_EXCL` write lock under `.git/moonbase-write.lock`.
pub(super) struct WriteLock {
    path: PathBuf,
}

impl WriteLock {
    pub(super) fn acquire(git_dir: &Path) -> Result<Self, Error> {
        let path = git_dir.join(LOCK_FILE);
        for _ in 0..LOCK_ATTEMPTS {
            match OpenOptions::new().write(true).create_new(true).open(&path) {
                Ok(mut file) => {
                    let _ = writeln!(file, "{} {}", std::process::id(), now_secs());
                    return Ok(Self { path });
                },
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                    if is_stale_lock(&path) {
                        let _ = fs::remove_file(&path);
                        continue;
                    }
                    thread::sleep(LOCK_BACKOFF);
                },
                Err(error) => return Err(error.into()),
            }
        }
        Err(Error::Invalid("vault git write lock busy".to_string()))
    }
}

impl Drop for WriteLock {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

fn is_stale_lock(path: &Path) -> bool {
    let Ok(meta) = fs::metadata(path) else {
        return false;
    };
    let Ok(modified) = meta.modified() else {
        return false;
    };
    SystemTime::now()
        .duration_since(modified)
        .is_ok_and(|age| age.as_secs() >= LOCK_STALE_SECS)
}

/// Opens an existing `.git` repo in `root`, or auto-initializes one on `main`
/// with a safe `.gitignore` and an initial commit of existing tracked files.
pub(super) fn open_or_init_repo(root: &Path) -> Result<PathBuf, Error> {
    if let Ok(repo) = gix::open(root) {
        return Ok(repo.git_dir().to_path_buf());
    }
    let repo = gix::init(root).map_err(|e| Error::Invalid(format!("git init: {e}")))?;
    let git_dir = repo.git_dir().to_path_buf();
    // Ensure unborn HEAD points at `refs/heads/main`.
    let head_file = git_dir.join("HEAD");
    if head_file
        .is_file()
        .then(|| fs::read_to_string(&head_file).ok())
        .flatten()
        .is_none_or(|h| h.trim() != "ref: refs/heads/main")
        && head_commit_id(&repo).is_none()
    {
        let _ = fs::write(&head_file, "ref: refs/heads/main\n");
    }
    let ignore_path = root.join(".gitignore");
    if !ignore_path.exists() {
        fs::write(&ignore_path, DEFAULT_GITIGNORE)?;
    }
    // Commit existing non-ignored vault files (and `.gitignore`) as the initial snapshot.
    let _lock = WriteLock::acquire(&git_dir)?;
    let initial_paths = collect_trackable_paths(root);
    let path_refs: Vec<&str> = initial_paths.iter().map(String::as_str).collect();
    if !path_refs.is_empty() {
        let _ = commit_disk_paths(
            &repo,
            root,
            &path_refs,
            Actor::Seed,
            "Initialize vault history",
            now_secs(),
        )?;
    }
    Ok(git_dir)
}

pub(super) fn head_commit_id(repo: &Repository) -> Option<ObjectId> {
    repo.head_id().ok().map(|id| id.detach())
}

/// Looks up `rel_path` inside `commit_id`'s tree and returns its blob bytes.
pub(super) fn blob_at(repo: &Repository, commit_id: ObjectId, rel_path: &str) -> Option<Vec<u8>> {
    let commit = repo.find_commit(commit_id).ok()?;
    let tree = commit.tree().ok()?;
    let entry = tree.lookup_entry_by_path(rel_path).ok()??;
    if !entry.mode().is_blob() {
        return None;
    }
    let blob = repo.find_blob(entry.object_id()).ok()?;
    Some(blob.data.to_vec())
}

/// Every file path in `commit_id`'s tree.
pub(super) fn paths_at(repo: &Repository, commit_id: ObjectId) -> Result<Vec<String>, Error> {
    let tree = repo
        .find_commit(commit_id)
        .map_err(|e| Error::Invalid(format!("git commit: {e}")))?
        .tree_id()
        .map_err(|e| Error::Invalid(format!("git tree: {e}")))?
        .detach();
    Ok(flatten_tree(repo, tree)?.into_keys().collect())
}

/// Returns the `(blob_oid, mode)` of `rel_path` inside `commit_id`'s tree.
pub(super) fn entry_oid_at(
    repo: &Repository,
    commit_id: ObjectId,
    rel_path: &str,
) -> Option<ObjectId> {
    let commit = repo.find_commit(commit_id).ok()?;
    let tree = commit.tree().ok()?;
    let entry = tree.lookup_entry_by_path(rel_path).ok()??;
    entry.mode().is_blob().then(|| entry.object_id())
}

/// Commits the current on-disk state of `paths` (or deletions when absent on disk).
pub(super) fn commit_disk_paths(
    repo: &Repository,
    root: &Path,
    paths: &[&str],
    actor: Actor,
    message: &str,
    at_secs: i64,
) -> Result<Option<String>, Error> {
    let mut updates: BTreeMap<String, Option<ObjectId>> = BTreeMap::new();
    let ignore = IgnoreRules::load(root);
    let head = head_commit_id(repo);
    for raw in paths {
        let rel = raw.trim().trim_start_matches('/');
        if rel.is_empty() || !is_trackable_path(rel) {
            continue;
        }
        // Ignored files stay out of history, unless history already tracks them.
        if ignore.is_ignored(rel) && head.and_then(|h| entry_oid_at(repo, h, rel)).is_none() {
            continue;
        }
        let disk = root.join(rel);
        // A symlink (or a path through one) may lead outside the vault: never
        // read through it, record the path as absent instead.
        if is_vault_file(root, &disk) {
            let bytes = fs::read(&disk)?;
            let blob_id = repo
                .write_blob(&bytes)
                .map_err(|e| Error::Invalid(format!("git write_blob: {e}")))?
                .detach();
            updates.insert(rel.to_string(), Some(blob_id));
        } else {
            updates.insert(rel.to_string(), None);
        }
    }
    if updates.is_empty() {
        return Ok(None);
    }

    let staged = staged_entries(repo, &updates);
    let parent = head_commit_id(repo);
    let base_tree = parent
        .and_then(|oid| repo.find_commit(oid).ok())
        .and_then(|c| c.tree_id().ok())
        .map(|id| id.detach());

    let new_tree = apply_tree_changes(repo, base_tree, &updates)?;
    if base_tree == Some(new_tree) {
        return Ok(None);
    }

    let email = actor.email();
    let time = Time::new(at_secs, 0);
    let time_str = time
        .format(gix::date::time::Format::Raw)
        .unwrap_or_else(|_| format!("{at_secs} +0000"));
    let sig = SignatureRef {
        name: actor.name().as_bytes().as_bstr(),
        email: email.as_bytes().as_bstr(),
        time: time_str.as_str(),
    };
    let parents: Vec<ObjectId> = parent.into_iter().collect();
    let commit_id = repo
        .commit_as(sig, sig, "HEAD", message, new_tree, parents)
        .map_err(|e| Error::Invalid(format!("git commit: {e}")))?
        .detach();

    sync_index(repo, new_tree, &staged)?;
    Ok(Some(commit_id.to_string()))
}

/// Detects external edits/additions/deletions in the worktree against `HEAD`
/// and commits them as [`Actor::External`].
pub(super) fn absorb_external(
    repo: &Repository,
    root: &Path,
    at_secs: i64,
) -> Result<Option<(String, Vec<ChangedPath>)>, Error> {
    let head = head_commit_id(repo);
    let head_blobs = match head {
        Some(oid) => {
            let tree = repo
                .find_commit(oid)
                .map_err(|e| Error::Invalid(format!("git commit: {e}")))?
                .tree_id()
                .map_err(|e| Error::Invalid(format!("git tree: {e}")))?
                .detach();
            flatten_tree(repo, tree)?
        },
        None => BTreeMap::new(),
    };

    let disk_paths = collect_trackable_paths(root);
    let mut dirty: Vec<String> = Vec::new();
    let mut seen: BTreeMap<String, ()> = BTreeMap::new();

    for rel in disk_paths {
        seen.insert(rel.clone(), ());
        let disk = root.join(&rel);
        let Ok(bytes) = fs::read(&disk) else {
            continue;
        };
        let blob_id = hash_blob_id(&bytes);
        if head_blobs.get(&rel) != Some(&blob_id) {
            dirty.push(rel);
        }
    }
    for rel in head_blobs.keys() {
        if !seen.contains_key(rel) && is_trackable_path(rel) {
            dirty.push(rel.clone());
        }
    }
    if dirty.is_empty() {
        return Ok(None);
    }

    let refs: Vec<&str> = dirty.iter().map(String::as_str).collect();
    let Some(oid) = commit_disk_paths(
        repo,
        root,
        &refs,
        Actor::External,
        "Edited outside Moonbase",
        at_secs,
    )?
    else {
        return Ok(None);
    };
    let commit_id = ObjectId::from_hex(oid.as_bytes())
        .map_err(|e| Error::Invalid(format!("oid {oid}: {e}")))?;
    let changes = commit_changes(repo, commit_id)?;
    Ok(Some((oid, changes)))
}

/// Computes the paths changed by `commit_id` relative to its first parent.
pub(super) fn commit_changes(
    repo: &Repository,
    commit_id: ObjectId,
) -> Result<Vec<ChangedPath>, Error> {
    let commit = repo
        .find_commit(commit_id)
        .map_err(|e| Error::Invalid(format!("git commit: {e}")))?;
    let new_tree = commit
        .tree_id()
        .map_err(|e| Error::Invalid(format!("git tree: {e}")))?
        .detach();
    let old_tree = commit
        .parent_ids()
        .next()
        .and_then(|parent| repo.find_commit(parent.detach()).ok())
        .and_then(|c| c.tree_id().ok())
        .map(|id| id.detach());
    tree_diff(repo, old_tree, new_tree)
}

/// Diffs two Git trees recursively, skipping identical subtree OIDs in O(1).
pub(super) fn tree_diff(
    repo: &Repository,
    old_tree: Option<ObjectId>,
    new_tree: ObjectId,
) -> Result<Vec<ChangedPath>, Error> {
    let mut out = Vec::new();
    diff_trees_rec(repo, "", old_tree, Some(new_tree), &mut out)?;
    out.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(out)
}

fn diff_trees_rec(
    repo: &Repository,
    prefix: &str,
    old_id: Option<ObjectId>,
    new_id: Option<ObjectId>,
    out: &mut Vec<ChangedPath>,
) -> Result<(), Error> {
    if old_id == new_id {
        return Ok(());
    }
    let old_entries = load_tree_map(repo, old_id)?;
    let new_entries = load_tree_map(repo, new_id)?;
    let mut names: BTreeMap<String, ()> = BTreeMap::new();
    for k in old_entries.keys().chain(new_entries.keys()) {
        names.insert(k.clone(), ());
    }
    for name in names.keys() {
        let full = if prefix.is_empty() {
            name.clone()
        } else {
            format!("{prefix}/{name}")
        };
        match (old_entries.get(name), new_entries.get(name)) {
            (None, Some((mode, oid))) => {
                if mode.is_tree() {
                    diff_trees_rec(repo, &full, None, Some(*oid), out)?;
                } else {
                    out.push(ChangedPath {
                        path: full,
                        change: ChangeKind::Added,
                    });
                }
            },
            (Some((mode, oid)), None) => {
                if mode.is_tree() {
                    diff_trees_rec(repo, &full, Some(*oid), None, out)?;
                } else {
                    out.push(ChangedPath {
                        path: full,
                        change: ChangeKind::Deleted,
                    });
                }
            },
            (Some((old_mode, old_oid)), Some((new_mode, new_oid))) => {
                if old_mode == new_mode && old_oid == new_oid {
                    continue;
                }
                match (old_mode.is_tree(), new_mode.is_tree()) {
                    (true, true) => {
                        diff_trees_rec(repo, &full, Some(*old_oid), Some(*new_oid), out)?;
                    },
                    (false, false) => {
                        out.push(ChangedPath {
                            path: full,
                            change: ChangeKind::Modified,
                        });
                    },
                    (true, false) => {
                        diff_trees_rec(repo, &full, Some(*old_oid), None, out)?;
                        out.push(ChangedPath {
                            path: full,
                            change: ChangeKind::Added,
                        });
                    },
                    (false, true) => {
                        out.push(ChangedPath {
                            path: full.clone(),
                            change: ChangeKind::Deleted,
                        });
                        diff_trees_rec(repo, &full, None, Some(*new_oid), out)?;
                    },
                }
            },
            (None, None) => {},
        }
    }
    Ok(())
}

/// Applies a map of `rel_path -> Option<blob_oid>` onto `base_tree` recursively
/// and writes every modified Git tree object in canonical sorted order.
fn apply_tree_changes(
    repo: &Repository,
    base_tree: Option<ObjectId>,
    updates: &BTreeMap<String, Option<ObjectId>>,
) -> Result<ObjectId, Error> {
    let mut direct: BTreeMap<String, Option<ObjectId>> = BTreeMap::new();
    let mut nested: BTreeMap<String, BTreeMap<String, Option<ObjectId>>> = BTreeMap::new();
    for (path, oid) in updates {
        match path.split_once('/') {
            Some((dir, rest)) => {
                nested
                    .entry(dir.to_string())
                    .or_default()
                    .insert(rest.to_string(), *oid);
            },
            None => {
                direct.insert(path.clone(), *oid);
            },
        }
    }

    let mut entries = load_tree_map(repo, base_tree)?;

    for (name, maybe_blob) in direct {
        match maybe_blob {
            Some(blob_id) => {
                entries.insert(name, (tree::EntryKind::Blob.into(), blob_id));
            },
            None => {
                entries.remove(&name);
            },
        }
    }

    for (dir, sub_updates) in nested {
        let existing_sub = entries
            .get(&dir)
            .and_then(|(mode, oid)| mode.is_tree().then_some(*oid));
        let new_sub = apply_tree_changes(repo, existing_sub, &sub_updates)?;
        let is_empty = load_tree_map(repo, Some(new_sub))?.is_empty();
        if is_empty {
            entries.remove(&dir);
        } else {
            entries.insert(dir, (tree::EntryKind::Tree.into(), new_sub));
        }
    }

    let mut tree_entries: Vec<tree::Entry> = entries
        .into_iter()
        .map(|(filename, (mode, oid))| tree::Entry {
            mode,
            filename: BString::from(filename),
            oid,
        })
        .collect();
    // `gix_object::tree::Entry::cmp` implements exact Git canonical tree sorting.
    tree_entries.sort();

    let tree_obj = Tree {
        entries: tree_entries,
    };
    let id = repo
        .write_object(&tree_obj)
        .map_err(|e| Error::Invalid(format!("git write tree: {e}")))?
        .detach();
    Ok(id)
}

fn load_tree_map(
    repo: &Repository,
    tree_id: Option<ObjectId>,
) -> Result<BTreeMap<String, (tree::EntryMode, ObjectId)>, Error> {
    let mut map = BTreeMap::new();
    let Some(id) = tree_id else {
        return Ok(map);
    };
    let tree = repo
        .find_tree(id)
        .map_err(|e| Error::Invalid(format!("git find_tree: {e}")))?;
    for entry in tree.iter() {
        let entry = entry.map_err(|e| Error::Invalid(format!("git tree entry: {e}")))?;
        let name = entry.filename().to_str_lossy().into_owned();
        map.insert(name, (entry.mode(), entry.oid().to_owned()));
    }
    Ok(map)
}

fn flatten_tree(repo: &Repository, tree_id: ObjectId) -> Result<BTreeMap<String, ObjectId>, Error> {
    let mut out = BTreeMap::new();
    flatten_rec(repo, "", tree_id, &mut out)?;
    Ok(out)
}

fn flatten_rec(
    repo: &Repository,
    prefix: &str,
    tree_id: ObjectId,
    out: &mut BTreeMap<String, ObjectId>,
) -> Result<(), Error> {
    for (name, (mode, oid)) in load_tree_map(repo, Some(tree_id))? {
        let full = if prefix.is_empty() {
            name
        } else {
            format!("{prefix}/{name}")
        };
        if mode.is_tree() {
            flatten_rec(repo, &full, oid, out)?;
        } else {
            out.insert(full, oid);
        }
    }
    Ok(())
}

type StagedEntry = (
    gix::index::entry::Stat,
    ObjectId,
    gix::index::entry::Flags,
    gix::index::entry::Mode,
);

/// Stage-0 index entries of paths this commit does not touch, so their staged
/// state survives the index rewrite.
fn staged_entries(
    repo: &Repository,
    updates: &BTreeMap<String, Option<ObjectId>>,
) -> BTreeMap<String, StagedEntry> {
    let mut out = BTreeMap::new();
    let Ok(index) = repo.open_index() else {
        return out;
    };
    for entry in index.entries() {
        if entry.stage_raw() != 0 {
            continue;
        }
        let path = entry.path(&index).to_str_lossy().into_owned();
        if !updates.contains_key(&path) {
            out.insert(path, (entry.stat, entry.id, entry.flags, entry.mode));
        }
    }
    out
}

/// Syncs `.git/index` to match `tree_id` so external `git status` sees a clean
/// worktree, keeping entries a user staged for paths this commit left alone.
fn sync_index(
    repo: &Repository,
    tree_id: ObjectId,
    staged: &BTreeMap<String, StagedEntry>,
) -> Result<(), Error> {
    let mut index = repo
        .index_from_tree(&tree_id)
        .map_err(|e| Error::Invalid(format!("git index_from_tree: {e}")))?;
    let mut pushed = false;
    for (path, (stat, id, flags, mode)) in staged {
        let key = path.as_bytes().as_bstr();
        match index.entry_index_by_path_and_stage(key, gix::index::entry::Stage::Unconflicted) {
            Some(i) => {
                let entry = &mut index.entries_mut()[i];
                if entry.id != *id {
                    entry.id = *id;
                    entry.stat = *stat;
                    entry.flags = *flags;
                    entry.mode = *mode;
                }
            },
            None => {
                index.dangerously_push_entry(*stat, *id, *flags, *mode, key);
                pushed = true;
            },
        }
    }
    if pushed {
        index.sort_entries();
    }
    index
        .write(gix::index::write::Options::default(), Default::default())
        .map_err(|e| Error::Invalid(format!("git index write: {e}")))?;
    Ok(())
}

/// Computes the Git SHA-1 blob OID of `bytes` without writing to the ODB.
fn hash_blob_id(bytes: &[u8]) -> ObjectId {
    gix::objs::compute_hash(gix::hash::Kind::Sha1, gix::objs::Kind::Blob, bytes)
        .unwrap_or_else(|_| ObjectId::null(gix::hash::Kind::Sha1))
}

/// Whether `rel` should be tracked in vault git history (excludes hidden folders,
/// `.commonplace/`, `.obsidian/`, `.trash/`, `attachments/`, `raw/assets/`, temp files).
pub(super) fn is_trackable_path(rel: &str) -> bool {
    if rel == ".gitignore" {
        return true;
    }
    if rel
        .split('/')
        .any(|part| part.is_empty() || part == ".." || part.starts_with('.'))
    {
        return false;
    }
    let lower = rel.to_ascii_lowercase();
    if lower.starts_with("attachments/") || lower.starts_with("raw/assets/") {
        return false;
    }
    true
}

/// Whether `disk` is a regular file that really lives inside `root`, with no symlink on the way.
fn is_vault_file(root: &Path, disk: &Path) -> bool {
    let plain = fs::symlink_metadata(disk).is_ok_and(|meta| meta.is_file());
    plain
        && match (fs::canonicalize(root), fs::canonicalize(disk)) {
            (Ok(root), Ok(disk)) => disk.starts_with(root),
            _ => false,
        }
}

/// The vault's `.gitignore` and `.git/info/exclude`, plus nested `.gitignore` files.
struct IgnoreRules {
    root: PathBuf,
    root_rules: ignore::gitignore::Gitignore,
}

impl IgnoreRules {
    fn load(root: &Path) -> Self {
        let mut builder = ignore::gitignore::GitignoreBuilder::new(root);
        let _ = builder.add(root.join(".git").join("info").join("exclude"));
        let _ = builder.add(root.join(".gitignore"));
        Self {
            root: root.to_path_buf(),
            root_rules: builder
                .build()
                .unwrap_or_else(|_| ignore::gitignore::Gitignore::empty()),
        }
    }

    /// Whether `rel` is excluded. As in Git, each path level is judged by the
    /// ignore files above it (a deeper `.gitignore` and a later rule win), and a
    /// file inside an excluded folder stays excluded whatever a deeper file says.
    fn is_ignored(&self, rel: &str) -> bool {
        let parts: Vec<&str> = rel.split('/').collect();
        let mut rules: Vec<ignore::gitignore::Gitignore> = vec![self.root_rules.clone()];
        let mut dir = self.root.clone();
        for (at, part) in parts.iter().enumerate() {
            let path = dir.join(part);
            let is_dir = at + 1 < parts.len();
            let mut verdict = false;
            for set in &rules {
                match set.matched(&path, is_dir) {
                    ignore::Match::Ignore(_) => verdict = true,
                    ignore::Match::Whitelist(_) => verdict = false,
                    ignore::Match::None => {},
                }
            }
            if verdict {
                return true;
            }
            if is_dir {
                dir = path;
                let nested = dir.join(".gitignore");
                if nested.is_file() {
                    let mut builder = ignore::gitignore::GitignoreBuilder::new(&dir);
                    if builder.add(&nested).is_none()
                        && let Ok(built) = builder.build()
                    {
                        rules.push(built);
                    }
                }
            }
        }
        false
    }
}

fn collect_trackable_paths(root: &Path) -> Vec<String> {
    let ignore = IgnoreRules::load(root);
    let mut out = Vec::new();
    if root.join(".gitignore").is_file() {
        out.push(".gitignore".to_string());
    }
    let walker = WalkDir::new(root)
        .follow_links(false)
        .into_iter()
        .filter_entry(|entry| {
            if entry.depth() == 0 {
                return true;
            }
            let name = entry.file_name().to_string_lossy();
            if name.starts_with('.') {
                return false;
            }
            if entry.depth() == 1 && name.eq_ignore_ascii_case("attachments") {
                return false;
            }
            true
        });
    for entry in walker.flatten() {
        if !entry.file_type().is_file() {
            continue;
        }
        let Some(rel) = scan::relative(root, entry.path()) else {
            continue;
        };
        if is_trackable_path(&rel) && !ignore.is_ignored(&rel) {
            out.push(rel);
        }
    }
    out.sort();
    out
}

pub(super) fn commit_timestamp_ms(commit: &gix::Commit<'_>) -> i64 {
    commit
        .author()
        .ok()
        .and_then(|sig| sig.time().ok())
        .map(|time| time.seconds * 1000)
        .unwrap_or_else(|| {
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .ok()
                .and_then(|d| i64::try_from(d.as_millis()).ok())
                .unwrap_or(0)
        })
}
