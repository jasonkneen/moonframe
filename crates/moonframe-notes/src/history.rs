//! Pure-Rust git history per note over `gitoxide` (`gix`): auto-init, atomic
//! actor-attributed commits, external-edit absorption, rename-following per-node
//! logs, diffs, restore (as a new commit), and history-derived authorship locks.

// keep-sorted start
mod locks;
mod log;
mod repo;
// keep-sorted end

use {
    crate::Error,
    serde::Serialize,
    std::{
        collections::BTreeMap,
        path::{Path, PathBuf},
        time::{SystemTime, UNIX_EPOCH},
    },
};

pub use locks::LOCK_HISTORY_DEPTH;

/// Default author email domain when a host app does not override it.
pub const AUTHOR_DOMAIN: &str = "moonbase.local";

/// Who made a change: stored as the git commit author and used to derive locks.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Actor {
    // keep-sorted start
    Assistant,
    Capture,
    External,
    Import,
    Seed,
    You,
    // keep-sorted end
}

impl Actor {
    pub const ALL: [Actor; 6] = [
        Actor::You,
        Actor::External,
        Actor::Assistant,
        Actor::Capture,
        Actor::Import,
        Actor::Seed,
    ];

    pub fn key(self) -> &'static str {
        match self {
            Self::You => "you",
            Self::External => "external",
            Self::Assistant => "assistant",
            Self::Capture => "capture",
            Self::Import => "import",
            Self::Seed => "seed",
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::You => "You",
            Self::External => "You (external editor)",
            Self::Assistant => "Assistant",
            Self::Capture => "Capture",
            Self::Import => "Import",
            Self::Seed => "Seed",
        }
    }

    pub fn email(self) -> String {
        format!("{}@{AUTHOR_DOMAIN}", self.key())
    }

    /// Whether this actor is human (and therefore locks what it touches against automated actors).
    pub fn is_human(self) -> bool {
        matches!(self, Self::You | Self::External)
    }

    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|actor| actor.key() == key)
    }

    /// Parses a commit author email into an [`Actor`] when it matches `<key>@<domain>`
    /// (supports `moonbase.local` as well as imported MS-HUB `knowledge.ms-hub.invalid`).
    pub fn from_email(email: &str) -> Option<Self> {
        let (local, domain) = email.split_once('@')?;
        if domain == AUTHOR_DOMAIN || domain == "knowledge.ms-hub.invalid" {
            return Self::from_key(local);
        }
        None
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct HistoryEntry {
    pub oid: String,
    pub actor: Option<Actor>,
    pub author_name: String,
    /// Commit timestamp in epoch milliseconds.
    pub at_ms: i64,
    pub message: String,
    pub parent: Option<String>,
    /// The file's path at this commit (may differ from current path across renames).
    pub path: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum ChangeKind {
    Added,
    Modified,
    Deleted,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ChangedPath {
    pub path: String,
    pub change: ChangeKind,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct DiffLine {
    /// `"equal"`, `"insert"`, or `"delete"`.
    pub tag: &'static str,
    pub line: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct NodeDiff {
    pub path: String,
    pub from_oid: String,
    pub to_oid: String,
    pub lines: Vec<DiffLine>,
}

/// Who last changed a block, property, link entry, or section.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ChangedBy {
    pub actor: Option<Actor>,
    pub author_name: String,
    pub at_ms: i64,
}

impl ChangedBy {
    /// Human actors (and unknown external committers) lock against automated writers.
    pub fn locks_automated(&self) -> bool {
        self.actor.is_none_or(Actor::is_human)
    }
}

/// Protection for a frontmatter link list: links a human added (`kept`) and links
/// a human explicitly removed (`refused`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct LinkLocks {
    pub kept: Vec<String>,
    pub refused: Vec<String>,
}

/// Per-node authorship derived from walking git history.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Authorship {
    pub blocks: BTreeMap<String, Option<ChangedBy>>,
    pub properties: BTreeMap<String, Option<ChangedBy>>,
    pub entries: BTreeMap<String, BTreeMap<String, (Option<ChangedBy>, bool)>>,
    pub lists: Vec<String>,
    pub sections: BTreeMap<String, Option<ChangedBy>>,
}

/// Effective locks derived from [`Authorship`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Locks {
    pub blocks: Vec<String>,
    pub properties: Vec<String>,
    pub entries: BTreeMap<String, LinkLocks>,
    pub sections: Vec<String>,
}

impl Locks {
    pub fn is_block_locked(&self, anchor: &str) -> bool {
        self.blocks.iter().any(|b| b == anchor)
    }

    pub fn is_property_locked(&self, key: &str) -> bool {
        self.properties.iter().any(|k| k == key)
    }

    pub fn is_link_kept(&self, key: &str, target: &str) -> bool {
        let wanted = crate::text::key(target);
        self.entries
            .get(key)
            .is_some_and(|l| l.kept.iter().any(|k| crate::text::key(k) == wanted))
    }

    pub fn is_link_refused(&self, key: &str, target: &str) -> bool {
        let wanted = crate::text::key(target);
        self.entries
            .get(key)
            .is_some_and(|l| l.refused.iter().any(|r| crate::text::key(r) == wanted))
    }

    pub fn is_section_locked(&self, title: &str) -> bool {
        let wanted = crate::parse::section_key(title);
        self.sections
            .iter()
            .any(|s| crate::parse::section_key(s) == wanted)
    }
}

/// Handle to a vault's gitoxide repository.
pub struct History {
    root: PathBuf,
    git_dir: PathBuf,
}

impl History {
    /// Opens the vault's `.git` repository, or initializes one on `main` (with a
    /// safe `.gitignore` and an initial commit of existing notes) when absent.
    pub fn open_or_init(root: &Path) -> Result<Self, Error> {
        let git_dir = repo::open_or_init_repo(root)?;
        Ok(Self {
            root: root.to_path_buf(),
            git_dir,
        })
    }

    /// Opens an existing `.git` repository without initializing one.
    pub fn open_existing(root: &Path) -> Option<Self> {
        let repo = gix::open(root).ok()?;
        Some(Self {
            root: root.to_path_buf(),
            git_dir: repo.git_dir().to_path_buf(),
        })
    }

    fn open_repo(&self) -> Result<gix::Repository, Error> {
        gix::open(&self.root).map_err(|error| Error::Invalid(format!("git open: {error}")))
    }

    /// Current `HEAD` commit hash, or `None` if the repository has no commits yet.
    pub fn head_oid(&self) -> Result<Option<String>, Error> {
        let repo = self.open_repo()?;
        Ok(repo::head_commit_id(&repo).map(|id| id.to_string()))
    }

    /// Commits the listed vault-relative paths (reading current bytes from disk,
    /// or recording deletions for missing files). Returns `Ok(None)` when nothing
    /// changed relative to `HEAD`.
    pub fn commit_paths(
        &self,
        paths: &[&str],
        actor: Actor,
        message: &str,
    ) -> Result<Option<String>, Error> {
        self.commit_paths_at(paths, actor, message, now_secs())
    }

    /// Like [`History::commit_paths`] with an explicit UTC epoch timestamp (seconds).
    pub fn commit_paths_at(
        &self,
        paths: &[&str],
        actor: Actor,
        message: &str,
        at_secs: i64,
    ) -> Result<Option<String>, Error> {
        let _lock = repo::WriteLock::acquire(&self.git_dir)?;
        let repo = self.open_repo()?;
        repo::commit_disk_paths(&repo, &self.root, paths, actor, message, at_secs)
    }

    /// Scans the worktree for files edited, created, or deleted outside Moonbase
    /// (respecting `.gitignore` / hidden folders / `attachments/`) and commits
    /// them as [`Actor::External`]. Returns `(oid, changed_paths)` if anything changed.
    pub fn absorb_external(&self) -> Result<Option<(String, Vec<ChangedPath>)>, Error> {
        let _lock = repo::WriteLock::acquire(&self.git_dir)?;
        let repo = self.open_repo()?;
        repo::absorb_external(&repo, &self.root, now_secs())
    }

    /// Per-node commit log, following renames across commits by frontmatter `id:`.
    pub fn log_path(
        &self,
        path: &str,
        limit: usize,
        before_oid: Option<&str>,
    ) -> Result<Vec<HistoryEntry>, Error> {
        let repo = self.open_repo()?;
        log::log_path(&repo, path, limit, before_oid)
    }

    /// Vault-wide commit log, newest first.
    pub fn log_all(
        &self,
        limit: usize,
        before_oid: Option<&str>,
    ) -> Result<Vec<HistoryEntry>, Error> {
        let repo = self.open_repo()?;
        log::log_all(&repo, limit, before_oid)
    }

    /// Reads `path` as UTF-8 text at commit `oid`.
    pub fn read(&self, oid: &str, path: &str) -> Result<Option<String>, Error> {
        let repo = self.open_repo()?;
        let id = gix::ObjectId::from_hex(oid.as_bytes())
            .map_err(|error| Error::Invalid(format!("invalid oid {oid}: {error}")))?;
        Ok(
            repo::blob_at(&repo, id, path)
                .map(|bytes| String::from_utf8_lossy(&bytes).into_owned()),
        )
    }

    /// Paths added, modified, or deleted by commit `oid` relative to its first parent.
    pub fn changes(&self, oid: &str) -> Result<Vec<ChangedPath>, Error> {
        let repo = self.open_repo()?;
        let id = gix::ObjectId::from_hex(oid.as_bytes())
            .map_err(|error| Error::Invalid(format!("invalid oid {oid}: {error}")))?;
        repo::commit_changes(&repo, id)
    }

    /// Paths changed between two commits `from_oid..to_oid`.
    pub fn diff_commits(&self, from_oid: &str, to_oid: &str) -> Result<Vec<ChangedPath>, Error> {
        let repo = self.open_repo()?;
        let from = gix::ObjectId::from_hex(from_oid.as_bytes())
            .map_err(|error| Error::Invalid(format!("invalid oid {from_oid}: {error}")))?;
        let to = gix::ObjectId::from_hex(to_oid.as_bytes())
            .map_err(|error| Error::Invalid(format!("invalid oid {to_oid}: {error}")))?;
        let from_tree = repo
            .find_commit(from)
            .ok()
            .and_then(|c| c.tree_id().ok())
            .map(|id| id.detach());
        let to_tree = repo
            .find_commit(to)
            .map_err(|e| Error::Invalid(format!("commit {to_oid}: {e}")))?
            .tree_id()
            .map_err(|e| Error::Invalid(format!("tree {to_oid}: {e}")))?
            .detach();
        repo::tree_diff(&repo, from_tree, to_tree)
    }

    /// Line diff of `path` between `from_oid` and `to_oid` (or current working tree when `to_oid` is `None`).
    pub fn diff_node(
        &self,
        path: &str,
        from_oid: &str,
        to_oid: Option<&str>,
    ) -> Result<NodeDiff, Error> {
        let file = crate::vault_file(&self.root, path)?;
        // Content a person removed stays out of reach of the views that show diffs.
        if !repo_has_file(&file) {
            return Err(Error::NotFound(path.to_string()));
        }
        let repo = self.open_repo()?;
        let working = || std::fs::read_to_string(&file).unwrap_or_default();
        let mut from_text = self.read(from_oid, path)?;
        let (to_label, mut to_text) = match to_oid {
            Some(oid) => (oid.to_string(), self.read(oid, path)?),
            None => ("working".to_string(), Some(working())),
        };
        // A renamed note has no blob at its current path in older commits:
        // follow it by its frontmatter `id:`.
        let id = to_text
            .iter()
            .chain(from_text.iter())
            .find_map(|text| crate::parse(path, text).id);
        if let Some(id) = id {
            if from_text.is_none() {
                from_text = self.read_by_id(&repo, from_oid, &id)?;
            }
            if to_text.is_none()
                && let Some(oid) = to_oid
            {
                to_text = self.read_by_id(&repo, oid, &id)?;
            }
        }
        let (from_text, to_text) = (from_text.unwrap_or_default(), to_text.unwrap_or_default());
        Ok(log::diff_texts(
            path, from_oid, &to_label, &from_text, &to_text,
        ))
    }

    /// The text of the note carrying frontmatter `id` at commit `oid`, wherever it lived then.
    fn read_by_id(
        &self,
        repo: &gix::Repository,
        oid: &str,
        id: &str,
    ) -> Result<Option<String>, Error> {
        let commit = gix::ObjectId::from_hex(oid.as_bytes())
            .map_err(|error| Error::Invalid(format!("invalid oid {oid}: {error}")))?;
        for path in repo::paths_at(repo, commit)? {
            if !crate::is_note(&path) {
                continue;
            }
            if let Some(bytes) = repo::blob_at(repo, commit, &path) {
                let text = String::from_utf8_lossy(&bytes).into_owned();
                if crate::parse(&path, &text).id.as_deref() == Some(id) {
                    return Ok(Some(text));
                }
            }
        }
        Ok(None)
    }

    /// Walks up to `depth` commits of `path` to attribute blocks, properties,
    /// link-list entries, and `##` sections to their last author.
    pub fn authorship(&self, path: &str, depth: usize) -> Result<Authorship, Error> {
        let repo = self.open_repo()?;
        locks::walk_authorship(&repo, path, depth)
    }

    /// Effective locks derived from `path`'s commit history.
    pub fn locks(&self, path: &str) -> Result<Locks, Error> {
        Ok(self.authorship(path, LOCK_HISTORY_DEPTH)?.locks())
    }
}

/// Whether `file` is a regular, non-symlink file.
fn repo_has_file(file: &Path) -> bool {
    std::fs::symlink_metadata(file).is_ok_and(|meta| meta.is_file())
}

pub(crate) fn now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|d| i64::try_from(d.as_secs()).ok())
        .unwrap_or(0)
}
