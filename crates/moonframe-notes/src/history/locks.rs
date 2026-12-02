//! History-derived authorship and locks: walks up to `LOCK_HISTORY_DEPTH`
//! commits of a note to determine who last modified each anchored block (`^id`),
//! frontmatter property, individual relation/tag list entry, and `##` section.
//!
//! No `locked:` flags are ever stored in Markdown; locks are computed purely
//! from commit authors so history and locks can never disagree.

use {
    super::{Authorship, ChangedBy, LinkLocks, Locks, log::log_path, repo::blob_at},
    crate::{Error, parse, text},
    gix::{ObjectId, Repository},
    serde_json::Value,
    std::collections::{BTreeMap, BTreeSet},
};

/// Maximum number of commits inspected when computing per-node locks.
pub const LOCK_HISTORY_DEPTH: usize = 200;

/// Walks `path`'s commit history (following renames by `id:`) and attributes
/// every anchored block, frontmatter key, link-list entry, and `##` section.
pub(super) fn walk_authorship(
    repo: &Repository,
    path: &str,
    depth: usize,
) -> Result<Authorship, Error> {
    let entries = log_path(repo, path, depth.min(LOCK_HISTORY_DEPTH), None)?;
    if entries.is_empty() {
        return Ok(Authorship::default());
    }

    let head_entry = &entries[0];
    let head_oid = ObjectId::from_hex(head_entry.oid.as_bytes())
        .map_err(|e| Error::Invalid(format!("oid: {e}")))?;
    let head_path = head_entry.path.as_deref().unwrap_or(path);
    let Some(head_bytes) = blob_at(repo, head_oid, head_path) else {
        return Ok(Authorship::default());
    };
    let head_text = String::from_utf8_lossy(&head_bytes);
    let current = Snapshot::of(&head_text);

    let mut authorship = Authorship {
        blocks: current.blocks.keys().map(|k| (k.clone(), None)).collect(),
        properties: current.props.keys().map(|k| (k.clone(), None)).collect(),
        entries: BTreeMap::new(),
        lists: current.link_lists.keys().cloned().collect(),
        sections: current.sections.iter().map(|s| (s.clone(), None)).collect(),
    };
    for (key, links) in &current.link_lists {
        let entry_map = authorship.entries.entry(key.clone()).or_default();
        for link in links {
            entry_map.insert(link.clone(), (None, true));
        }
    }

    for (idx, entry) in entries.iter().enumerate() {
        // Pure rename/link-rewrite commits should not steal authorship of blocks.
        if entry.message.starts_with("Rename ") && entry.message.contains(" -> ") {
            continue;
        }
        let oid = ObjectId::from_hex(entry.oid.as_bytes())
            .map_err(|e| Error::Invalid(format!("oid: {e}")))?;
        let commit_path = entry.path.as_deref().unwrap_or(path);
        let after_text =
            blob_at(repo, oid, commit_path).map(|b| String::from_utf8_lossy(&b).into_owned());
        let before_text = match entries.get(idx + 1) {
            Some(prev) => {
                let prev_oid = ObjectId::from_hex(prev.oid.as_bytes()).ok();
                let prev_path = prev.path.as_deref().unwrap_or(commit_path);
                prev_oid
                    .and_then(|p| blob_at(repo, p, prev_path))
                    .map(|b| String::from_utf8_lossy(&b).into_owned())
            },
            None => None,
        };

        let after = after_text.as_deref().map(Snapshot::of).unwrap_or_default();
        let before = before_text.as_deref().map(Snapshot::of).unwrap_or_default();
        let who = ChangedBy {
            actor: entry.actor,
            author_name: entry.author_name.clone(),
            at_ms: entry.at_ms,
        };

        // Blocks: first commit (newest -> oldest) that changed an anchored block owns it.
        for (id, slot) in &mut authorship.blocks {
            if slot.is_some() {
                continue;
            }
            if after.blocks.get(id) != before.blocks.get(id) {
                *slot = Some(who.clone());
            }
        }

        // Frontmatter scalar/whole properties.
        for (key, slot) in &mut authorship.properties {
            if slot.is_some() {
                continue;
            }
            if after.props.get(key) != before.props.get(key) {
                *slot = Some(who.clone());
            }
        }

        // Link-list entries: track both additions (kept) and removals (refused).
        let mut list_keys: BTreeSet<&String> = BTreeSet::new();
        list_keys.extend(after.link_lists.keys());
        list_keys.extend(before.link_lists.keys());
        for key in list_keys {
            let after_set = after.link_lists.get(key);
            let before_set = before.link_lists.get(key);
            let mut all_links: BTreeSet<&String> = BTreeSet::new();
            if let Some(s) = after_set {
                all_links.extend(s.iter());
            }
            if let Some(s) = before_set {
                all_links.extend(s.iter());
            }
            for link in all_links {
                let in_after = after_set.is_some_and(|s| s.contains(link));
                let in_before = before_set.is_some_and(|s| s.contains(link));
                if in_after == in_before {
                    continue;
                }
                let entry_map = authorship.entries.entry(key.clone()).or_default();
                match entry_map.get_mut(link) {
                    Some((slot, _)) if slot.is_none() => {
                        *slot = Some(who.clone());
                    },
                    None => {
                        // Entry was removed in this commit (not present now): record refusal.
                        entry_map.insert(link.clone(), (Some(who.clone()), false));
                    },
                    _ => {},
                }
            }
        }

        // `##` sections: first commit that introduced or renamed the section owns it.
        for (title, slot) in &mut authorship.sections {
            if slot.is_some() {
                continue;
            }
            let in_after = after.sections.contains(title);
            let in_before = before.sections.contains(title);
            if in_after && !in_before {
                *slot = Some(who.clone());
            }
        }
    }

    Ok(authorship)
}

impl Authorship {
    /// Distills authorship into effective locks for automated actors (`Assistant`, `Seed`).
    pub fn locks(&self) -> Locks {
        let locked = |who: &Option<ChangedBy>| match who {
            None => true,
            Some(by) => by.locks_automated(),
        };

        let blocks: Vec<String> = self
            .blocks
            .iter()
            .filter(|(_, by)| locked(by))
            .map(|(id, _)| id.clone())
            .collect();

        let list_set: BTreeSet<&str> = self
            .lists
            .iter()
            .map(String::as_str)
            .chain(self.entries.keys().map(String::as_str))
            .collect();

        let properties: Vec<String> = self
            .properties
            .iter()
            .filter(|(key, by)| !list_set.contains(key.as_str()) && locked(by))
            .map(|(key, _)| key.clone())
            .collect();

        let mut entries: BTreeMap<String, LinkLocks> = BTreeMap::new();
        for (key, links) in &self.entries {
            let mut lock = LinkLocks::default();
            for (link, (by, present)) in links {
                if !locked(by) {
                    continue;
                }
                if *present {
                    lock.kept.push(link.clone());
                } else {
                    lock.refused.push(link.clone());
                }
            }
            if !lock.kept.is_empty() || !lock.refused.is_empty() {
                entries.insert(key.clone(), lock);
            }
        }

        let sections: Vec<String> = self
            .sections
            .iter()
            .filter(|(_, by)| locked(by))
            .map(|(title, _)| title.clone())
            .collect();

        Locks {
            blocks,
            properties,
            entries,
            sections,
        }
    }
}

#[derive(Default)]
struct Snapshot {
    blocks: BTreeMap<String, String>,
    props: BTreeMap<String, String>,
    link_lists: BTreeMap<String, BTreeSet<String>>,
    sections: BTreeSet<String>,
}

impl Snapshot {
    fn of(source: &str) -> Self {
        let parsed = parse("note.md", source);
        let mut blocks = BTreeMap::new();
        for block in parse::split_blocks(source) {
            if let Some(anchor) = block.anchor {
                blocks.entry(anchor).or_insert(block.text);
            }
        }
        let mut props = BTreeMap::new();
        let mut link_lists = BTreeMap::new();
        for (key, value) in &parsed.props {
            props.insert(key.clone(), value.to_string());
            if let Value::Array(_) = value {
                let targets: BTreeSet<String> = parse::property_link_targets(value)
                    .into_iter()
                    .map(|t| text::key(&t))
                    .collect();
                if !targets.is_empty() || key == "tagged" {
                    link_lists.insert(key.clone(), targets);
                }
            }
        }
        let sections = parse::sections(source)
            .into_iter()
            .map(|s| s.title)
            .collect();
        Self {
            blocks,
            props,
            link_lists,
            sections,
        }
    }
}
