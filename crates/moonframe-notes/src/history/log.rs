//! Per-node commit log (following renames by frontmatter `id:`), vault-wide
//! commit log, and line-level version diffs via `similar`.

use {
    super::{
        Actor, ChangeKind, DiffLine, HistoryEntry, NodeDiff,
        repo::{blob_at, commit_changes, commit_timestamp_ms, entry_oid_at, head_commit_id},
    },
    crate::Error,
    gix::{ObjectId, Repository, bstr::ByteSlice},
    similar::{ChangeTag, TextDiff},
};

/// Vault-wide commit log walking first-parent chain from `before_oid` (or `HEAD`).
pub(super) fn log_all(
    repo: &Repository,
    limit: usize,
    before_oid: Option<&str>,
) -> Result<Vec<HistoryEntry>, Error> {
    let start = resolve_start(repo, before_oid)?;
    let Some(mut current) = start else {
        return Ok(Vec::new());
    };
    let cap = limit.clamp(1, 500);
    let mut out = Vec::new();
    while out.len() < cap {
        let commit = repo
            .find_commit(current)
            .map_err(|e| Error::Invalid(format!("git commit: {e}")))?;
        let parent = commit.parent_ids().next().map(|id| id.detach());
        out.push(entry_of(&commit, parent, None));
        match parent {
            Some(next) => current = next,
            None => break,
        }
    }
    Ok(out)
}

/// Per-node commit log for `path`: returns commits where the note's blob changed,
/// automatically following renames/moves by matching frontmatter `id:` ULID.
pub(super) fn log_path(
    repo: &Repository,
    path: &str,
    limit: usize,
    before_oid: Option<&str>,
) -> Result<Vec<HistoryEntry>, Error> {
    let start = resolve_start(repo, before_oid)?;
    let Some(mut current) = start else {
        return Ok(Vec::new());
    };
    let cap = limit.clamp(1, 500);
    let mut active_path = path.to_string();
    let mut tracked_id: Option<String> =
        blob_at(repo, current, &active_path).and_then(|bytes| frontmatter_id(&bytes));
    let mut out = Vec::new();

    // Walk up to 2,000 commits max to keep pathological histories bounded.
    for _ in 0..2_000 {
        if out.len() >= cap {
            break;
        }
        let commit = repo
            .find_commit(current)
            .map_err(|e| Error::Invalid(format!("git commit: {e}")))?;
        let parent = commit.parent_ids().next().map(|id| id.detach());
        let cur_blob = entry_oid_at(repo, current, &active_path);
        let par_blob = parent.and_then(|p| entry_oid_at(repo, p, &active_path));

        if cur_blob != par_blob {
            if cur_blob.is_some() && tracked_id.is_none() {
                tracked_id =
                    blob_at(repo, current, &active_path).and_then(|bytes| frontmatter_id(&bytes));
            }
            out.push(entry_of(&commit, parent, Some(active_path.clone())));

            // If the file did not exist at `active_path` in the parent, check if
            // this commit renamed/moved it from another path with the same `id:`.
            if cur_blob.is_some()
                && par_blob.is_none()
                && let (Some(parent_oid), Some(wanted_id)) = (parent, tracked_id.as_deref())
                && let Some(old_path) = find_renamed_source(repo, current, parent_oid, wanted_id)?
            {
                active_path = old_path;
            }
        }

        match parent {
            Some(next) => current = next,
            None => break,
        }
    }

    Ok(out)
}

/// Finds a path deleted in `commit_id` whose blob in `parent_id` carries `wanted_id`.
fn find_renamed_source(
    repo: &Repository,
    commit_id: ObjectId,
    parent_id: ObjectId,
    wanted_id: &str,
) -> Result<Option<String>, Error> {
    let changes = commit_changes(repo, commit_id)?;
    for changed in changes {
        if changed.change != ChangeKind::Deleted {
            continue;
        }
        if let Some(bytes) = blob_at(repo, parent_id, &changed.path)
            && frontmatter_id(&bytes).as_deref() == Some(wanted_id)
        {
            return Ok(Some(changed.path));
        }
    }
    Ok(None)
}

fn frontmatter_id(bytes: &[u8]) -> Option<String> {
    let text = std::str::from_utf8(bytes).ok()?;
    crate::parse("note.md", text).id
}

fn resolve_start(repo: &Repository, before_oid: Option<&str>) -> Result<Option<ObjectId>, Error> {
    match before_oid {
        Some(hex) => {
            let oid = ObjectId::from_hex(hex.as_bytes())
                .map_err(|e| Error::Invalid(format!("invalid oid {hex}: {e}")))?;
            let commit = repo
                .find_commit(oid)
                .map_err(|e| Error::Invalid(format!("git commit {hex}: {e}")))?;
            Ok(commit.parent_ids().next().map(|id| id.detach()))
        },
        None => Ok(head_commit_id(repo)),
    }
}

pub(super) fn entry_of(
    commit: &gix::Commit<'_>,
    parent: Option<ObjectId>,
    path: Option<String>,
) -> HistoryEntry {
    let (author_name, actor) = match commit.author() {
        Ok(sig) => {
            let name = sig.name.to_str_lossy().into_owned();
            let email = sig.email.to_str_lossy();
            (name, Actor::from_email(&email))
        },
        Err(_) => (String::new(), None),
    };
    let message = commit
        .message_raw_sloppy()
        .to_str_lossy()
        .trim_end()
        .to_string();
    HistoryEntry {
        oid: commit.id().to_string(),
        actor,
        author_name,
        at_ms: commit_timestamp_ms(commit),
        message,
        parent: parent.map(|id| id.to_string()),
        path,
    }
}

/// Line diff between two versions of a note.
pub(super) fn diff_texts(
    path: &str,
    from_oid: &str,
    to_oid: &str,
    old_text: &str,
    new_text: &str,
) -> NodeDiff {
    let diff = TextDiff::from_lines(old_text, new_text);
    let lines = diff
        .iter_all_changes()
        .map(|change| DiffLine {
            tag: match change.tag() {
                ChangeTag::Equal => "equal",
                ChangeTag::Insert => "insert",
                ChangeTag::Delete => "delete",
            },
            line: change.value().trim_end_matches('\n').to_string(),
        })
        .collect();
    NodeDiff {
        path: path.to_string(),
        from_oid: from_oid.to_string(),
        to_oid: to_oid.to_string(),
        lines,
    }
}
