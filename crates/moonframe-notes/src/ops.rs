//! High-level structured mutations on a vault: lossless frontmatter property
//! edits, typed relation linking/unlinking, block-level operations, one-click
//! unlinked-mention linking, and section renaming with cross-vault link updates.

use {
    crate::{Error, Index, Saved, Vault, parse, read_note, scan, text, write},
    rusqlite::params,
    serde::Serialize,
    serde_json::Value,
    std::{fs, path::Path},
};

/// Result of renaming a `##` section heading and updating `[[Note#Old]]` links.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct SectionRenamed {
    pub path: String,
    pub from: String,
    pub to: String,
    pub rewritten: Vec<String>,
    pub links: usize,
}

impl Vault {
    /// Sets frontmatter `key` to `value` losslessly, preserving comments and formatting.
    pub fn set_property(
        &mut self,
        path: &str,
        key: &str,
        value: &Value,
        stamp: &str,
    ) -> Result<Saved, Error> {
        let current = self.read(path)?;
        let updated = parse::set_property(&current, key, value)?;
        self.write(path, &updated, Some(&current), stamp)
    }

    /// Removes frontmatter `key` losslessly.
    pub fn remove_property(&mut self, path: &str, key: &str, stamp: &str) -> Result<Saved, Error> {
        let current = self.read(path)?;
        let updated = parse::remove_property(&current, key)?;
        self.write(path, &updated, Some(&current), stamp)
    }

    /// Adds a typed frontmatter relation (`property: "[[target]]"` or list entry).
    pub fn link(
        &mut self,
        path: &str,
        property: &str,
        target: &str,
        stamp: &str,
    ) -> Result<Saved, Error> {
        let current = self.read(path)?;
        let updated = parse::add_link_entry(&current, property, target)?;
        self.write(path, &updated, Some(&current), stamp)
    }

    /// Removes `target` from frontmatter relation `property`.
    pub fn unlink(
        &mut self,
        path: &str,
        property: &str,
        target: &str,
        stamp: &str,
    ) -> Result<Saved, Error> {
        let current = self.read(path)?;
        let updated = parse::remove_link_entry(&current, property, target)?;
        self.write(path, &updated, Some(&current), stamp)
    }

    /// Lazily ensures the block covering 1-based `line` has a `^id` anchor and
    /// saves the file if one was minted. Returns the anchor id.
    pub fn ensure_block_anchor(
        &mut self,
        path: &str,
        line: u32,
        stamp: &str,
    ) -> Result<String, Error> {
        let current = self.read(path)?;
        let (updated, id) = parse::ensure_block_anchor(&current, line)?;
        if updated != current {
            self.write(path, &updated, Some(&current), stamp)?;
        }
        Ok(id)
    }

    /// Appends a Markdown block to `section` (or end of note) with an optional
    /// newly minted `^id` anchor when `with_anchor` is true. Returns the anchor if minted.
    pub fn append_block(
        &mut self,
        path: &str,
        section: Option<&str>,
        markdown: &str,
        with_anchor: bool,
        stamp: &str,
    ) -> Result<(Saved, Option<String>), Error> {
        let current = self.read(path)?;
        let anchor = with_anchor.then(|| {
            let taken: Vec<String> = parse::split_blocks(&current)
                .into_iter()
                .filter_map(|b| b.anchor)
                .collect();
            parse::new_block_id(&taken)
        });
        let updated = parse::append_block(&current, section, markdown, anchor.as_deref());
        let saved = self.write(path, &updated, Some(&current), stamp)?;
        Ok((saved, anchor))
    }

    /// Replaces the body of `## <heading>` (or creates the section if absent).
    pub fn replace_section(
        &mut self,
        path: &str,
        heading: &str,
        body: &str,
        stamp: &str,
    ) -> Result<Saved, Error> {
        let current = self.read(path)?;
        let updated = parse::replace_section(&current, heading, body);
        self.write(path, &updated, Some(&current), stamp)
    }

    /// Locks for `path` after committing any edit made outside Moonbase, so a
    /// person's fresh change (Obsidian, Vim) is already protected when checked.
    #[cfg(feature = "history")]
    fn fresh_locks(&mut self, path: &str) -> Result<crate::history::Locks, Error> {
        self.absorb_external()?;
        self.node_locks(path)
    }

    /// Lock-aware property update for a specific actor: refuses to overwrite a
    /// human-locked property when `!actor.is_human()`.
    #[cfg(feature = "history")]
    pub fn set_property_as(
        &mut self,
        path: &str,
        key: &str,
        value: &Value,
        stamp: &str,
        actor: crate::history::Actor,
    ) -> Result<Saved, Error> {
        let current = if actor.is_human() {
            self.read(path)?
        } else {
            let locks = self.fresh_locks(path)?;
            if locks.is_property_locked(key) {
                return Err(Error::Locked(format!("property {key:?} in {path}")));
            }
            let current = self.read(path)?;
            // Link lists lock entry by entry: a whole-value write may neither drop
            // a link a human kept nor bring back one they refused.
            let before = parse(path, &current)
                .props
                .get(key)
                .map(parse::property_link_targets)
                .unwrap_or_default();
            let after = parse::property_link_targets(value);
            let wanted =
                |list: &[String], t: &str| list.iter().any(|x| text::key(x) == text::key(t));
            let dropped = before
                .iter()
                .find(|t| !wanted(&after, t) && locks.is_link_kept(key, t));
            let revived = after
                .iter()
                .find(|t| !wanted(&before, t) && locks.is_link_refused(key, t));
            if let Some(target) = dropped.or(revived) {
                return Err(Error::Locked(format!(
                    "relation {key:?} -> {target:?} in {path}"
                )));
            }
            current
        };
        let updated = parse::set_property(&current, key, value)?;
        let message = format!("Update {key} in {}", text::stem(path));
        self.write_as(path, &updated, Some(&current), stamp, actor, &message)
    }

    /// Lock-aware typed relation add for a specific actor: refuses to re-add a
    /// link a human explicitly removed when `!actor.is_human()`.
    #[cfg(feature = "history")]
    pub fn link_as(
        &mut self,
        path: &str,
        property: &str,
        target: &str,
        stamp: &str,
        actor: crate::history::Actor,
    ) -> Result<Saved, Error> {
        if !actor.is_human() {
            let locks = self.fresh_locks(path)?;
            if locks.is_property_locked(property) || locks.is_link_refused(property, target) {
                return Err(Error::Locked(format!(
                    "relation {property:?} -> {target:?} in {path}"
                )));
            }
        }
        let current = self.read(path)?;
        let updated = parse::add_link_entry(&current, property, target)?;
        let message = format!("Link {property} -> {target} in {}", text::stem(path));
        self.write_as(path, &updated, Some(&current), stamp, actor, &message)
    }

    /// Lock-aware typed relation removal for a specific actor: refuses to remove
    /// a link a human added when `!actor.is_human()`.
    #[cfg(feature = "history")]
    pub fn unlink_as(
        &mut self,
        path: &str,
        property: &str,
        target: &str,
        stamp: &str,
        actor: crate::history::Actor,
    ) -> Result<Saved, Error> {
        if !actor.is_human() {
            let locks = self.fresh_locks(path)?;
            if locks.is_property_locked(property) || locks.is_link_kept(property, target) {
                return Err(Error::Locked(format!(
                    "relation {property:?} -> {target:?} in {path}"
                )));
            }
        }
        let current = self.read(path)?;
        let updated = parse::remove_link_entry(&current, property, target)?;
        let message = format!("Unlink {property} -> {target} in {}", text::stem(path));
        self.write_as(path, &updated, Some(&current), stamp, actor, &message)
    }

    /// Lock-aware block replacement for a specific actor: refuses to modify a
    /// human-locked block when `!actor.is_human()`.
    #[cfg(feature = "history")]
    pub fn replace_block_as(
        &mut self,
        path: &str,
        anchor: &str,
        markdown: &str,
        stamp: &str,
        actor: crate::history::Actor,
    ) -> Result<Saved, Error> {
        if !actor.is_human() && self.fresh_locks(path)?.is_block_locked(anchor) {
            return Err(Error::Locked(format!("block ^{anchor} in {path}")));
        }
        let current = self.read(path)?;
        let updated = parse::replace_block(&current, anchor, markdown)?;
        let message = format!("Update block ^{anchor} in {}", text::stem(path));
        self.write_as(path, &updated, Some(&current), stamp, actor, &message)
    }

    /// Lock-aware block removal for a specific actor: refuses to delete a
    /// human-locked block when `!actor.is_human()`.
    #[cfg(feature = "history")]
    pub fn remove_block_as(
        &mut self,
        path: &str,
        anchor: &str,
        stamp: &str,
        actor: crate::history::Actor,
    ) -> Result<Saved, Error> {
        if !actor.is_human() && self.fresh_locks(path)?.is_block_locked(anchor) {
            return Err(Error::Locked(format!("block ^{anchor} in {path}")));
        }
        let current = self.read(path)?;
        let updated = parse::remove_block(&current, anchor)?;
        let message = format!("Remove block ^{anchor} in {}", text::stem(path));
        self.write_as(path, &updated, Some(&current), stamp, actor, &message)
    }

    /// Appends a Markdown block as a specific actor (always allowed — automated
    /// actors append proposals instead of overwriting human-locked blocks).
    #[cfg(feature = "history")]
    pub fn append_block_as(
        &mut self,
        path: &str,
        section: Option<&str>,
        markdown: &str,
        with_anchor: bool,
        stamp: &str,
        actor: crate::history::Actor,
    ) -> Result<(Saved, Option<String>), Error> {
        let current = self.read(path)?;
        let anchor = with_anchor.then(|| {
            let taken: Vec<String> = parse::split_blocks(&current)
                .into_iter()
                .filter_map(|b| b.anchor)
                .collect();
            parse::new_block_id(&taken)
        });
        let updated = parse::append_block(&current, section, markdown, anchor.as_deref());
        let message = format!("Append to {}", text::stem(path));
        let saved = self.write_as(path, &updated, Some(&current), stamp, actor, &message)?;
        Ok((saved, anchor))
    }

    /// Turns the first unlinked whole-word mention of `target_path`'s title or
    /// alias inside `src_path`'s body into `[[Title]]` (or `[[Title|matched]]`).
    /// Returns `Ok(None)` when no unlinked mention is found.
    pub fn link_mention(
        &mut self,
        src_path: &str,
        target_path: &str,
        stamp: &str,
    ) -> Result<Option<Saved>, Error> {
        let current = self.read(src_path)?;
        let Some(updated) = link_mention_text(&self.index, src_path, &current, target_path)? else {
            return Ok(None);
        };
        let saved = self.write(src_path, &updated, Some(&current), stamp)?;
        Ok(Some(saved))
    }

    /// Renames `## <old_heading>` in `path` to `## <new_heading>` and rewrites
    /// every `[[Note#old_heading]]` and `![[Note#old_heading]]` across the vault
    /// in one journaled batch.
    pub fn rename_section(
        &mut self,
        path: &str,
        old_heading: &str,
        new_heading: &str,
    ) -> Result<SectionRenamed, Error> {
        let (result, dirty) = rename_section_files(
            &self.root,
            &self.journal,
            &self.index,
            path,
            old_heading,
            new_heading,
        )?;
        let (changed, removed) = scan::prepare_refresh_batch(&self.root, &dirty);
        self.index.apply(&changed, &removed, &[])?;
        #[cfg(feature = "history")]
        if let Some(history) = &self.history {
            let touched: Vec<&str> = dirty.iter().map(String::as_str).collect();
            let message =
                format!("Rename section \"{old_heading}\" to \"{new_heading}\" in {path}");
            let _ = history.commit_paths(&touched, crate::history::Actor::You, &message)?;
        }
        Ok(result)
    }
}

pub(crate) fn link_mention_text(
    index: &Index,
    src_path: &str,
    current: &str,
    target_path: &str,
) -> Result<Option<String>, Error> {
    let Some(info) = index.info(target_path)? else {
        return Err(Error::NotFound(target_path.to_string()));
    };
    // `[[Title]]` is only right when it resolves to the target from here; when a
    // nearer note shares the title, link by the target's path instead.
    let name = if index.resolve_path(&info.title, src_path)?.as_deref() == Some(target_path) {
        info.title.clone()
    } else {
        target_path
            .strip_suffix(".md")
            .unwrap_or(target_path)
            .to_string()
    };
    let mut candidates = vec![info.title.clone()];
    candidates.extend(info.aliases);
    // Longest names first so a longer title wins over a shorter prefix alias.
    candidates.sort_by_key(|name| std::cmp::Reverse(name.chars().count()));

    let body_start = parse::body_start(current);
    let body = &current[body_start..];
    let masked = mask_links_and_code(body);

    for candidate in &candidates {
        if candidate.chars().count() < 2 {
            continue;
        }
        if let Some((rel_start, rel_end)) = find_whole_word(&masked, candidate) {
            let abs_start = body_start + rel_start;
            let abs_end = body_start + rel_end;
            let matched = &current[abs_start..abs_end];
            let replacement = if name == matched {
                format!("[[{name}]]")
            } else {
                format!("[[{name}|{matched}]]")
            };
            let mut updated = String::with_capacity(current.len() + replacement.len());
            updated.push_str(&current[..abs_start]);
            updated.push_str(&replacement);
            updated.push_str(&current[abs_end..]);
            return Ok(Some(updated));
        }
    }
    Ok(None)
}

pub(crate) fn rename_section_files(
    root: &Path,
    journal: &write::Journal,
    index: &Index,
    path: &str,
    old_heading: &str,
    new_heading: &str,
) -> Result<(SectionRenamed, Vec<String>), Error> {
    let new_heading = new_heading.trim();
    if new_heading.is_empty()
        || new_heading
            .chars()
            .any(|c| matches!(c, '#' | '^' | '|' | '[' | ']' | '\n' | '\r'))
    {
        return Err(Error::Invalid(format!(
            "invalid section heading {new_heading:?}"
        )));
    }
    let Some(note_id) = index.row_of(path)? else {
        return Err(Error::NotFound(path.to_string()));
    };
    let current = read_note(root, path)?;
    let Some(renamed_self) = parse::rename_section_heading(&current, old_heading, new_heading)
    else {
        return Err(Error::NotFound(format!("section ## {old_heading}")));
    };

    let mut sources: Vec<String> = {
        let mut stmt = index.db().prepare(
            "SELECT DISTINCT s.path FROM links l JOIN notes s ON s.id = l.note
             WHERE (l.dst = ?1 OR (l.note = ?1 AND l.target_key = '')) AND l.anchor IS NOT NULL
             ORDER BY s.path",
        )?;
        let rows = stmt.query_map(params![note_id], |row| row.get::<_, String>(0))?;
        rows.collect::<Result<_, _>>()?
    };
    if !sources.iter().any(|s| s == path) {
        sources.insert(0, path.to_string());
    }

    let old_key = parse::section_key(old_heading);
    let mut writes = Vec::new();
    let mut result = SectionRenamed {
        path: path.to_string(),
        from: old_heading.to_string(),
        to: new_heading.to_string(),
        ..SectionRenamed::default()
    };

    for src in &sources {
        let disk = fs::read_to_string(root.join(src))?;
        let working = if src == path {
            renamed_self.clone()
        } else {
            disk.clone()
        };
        let (rewritten, count) =
            rewrite_heading_links(index, &working, src, note_id, &old_key, new_heading)?;
        if rewritten != disk {
            writes.push(write::BatchWrite {
                path: src.clone(),
                base: text::digest(&disk),
                text: rewritten,
            });
            if count > 0 {
                result.links += count;
                result.rewritten.push(src.clone());
            }
        }
    }

    let batch = write::Batch {
        moves: Vec::new(),
        writes,
    };
    let entry = journal.record_batch(&batch)?;
    write::finish_batch(root, &batch)?;
    journal.clear_batch(&entry);

    let mut dirty = vec![path.to_string()];
    for rewritten in &result.rewritten {
        if !dirty.contains(rewritten) {
            dirty.push(rewritten.clone());
        }
    }
    Ok((result, dirty))
}

fn rewrite_heading_links(
    index: &Index,
    source: &str,
    from: &str,
    target_id: i64,
    old_section_key: &str,
    new_heading: &str,
) -> Result<(String, usize), Error> {
    let spans = parse::spans(source);
    let mut edits: Vec<(std::ops::Range<usize>, String)> = Vec::new();
    for link in spans.wiki {
        let Some(anchor) = &link.anchor else {
            continue;
        };
        if anchor.starts_with('^') || parse::section_key(anchor) != old_section_key {
            continue;
        }
        let points_to_target = if link.target.is_empty() {
            index.row_of(from)? == Some(target_id)
        } else {
            index
                .resolve_path(&link.target, from)?
                .and_then(|resolved| index.row_of(&resolved).ok().flatten())
                == Some(target_id)
        };
        if !points_to_target {
            continue;
        }
        let raw = &source[link.span.clone()];
        if let Some(hash) = raw.find('#') {
            let tail = &raw[hash + 1..];
            let end = tail.find('|').unwrap_or(tail.len().saturating_sub(2));
            let anchor_start = link.span.start + hash + 1;
            let anchor_end = anchor_start + end;
            edits.push((anchor_start..anchor_end, new_heading.to_string()));
        }
    }
    edits.sort_by_key(|(range, _)| std::cmp::Reverse(range.start));
    let count = edits.len();
    let mut out = source.to_string();
    for (range, replacement) in edits {
        out.replace_range(range, &replacement);
    }
    Ok((out, count))
}

/// Masks fenced code, inline code, `[[...]]`, and `[...](...)` with spaces
/// while keeping byte offsets identical so whole-word matching stays accurate.
fn mask_links_and_code(body: &str) -> String {
    let bytes = body.as_bytes();
    let mut out = bytes.to_vec();
    let mut i = 0;
    let mut in_fence = false;
    let mut line_start = true;
    while i < bytes.len() {
        if line_start && (bytes[i..].starts_with(b"```") || bytes[i..].starts_with(b"~~~")) {
            in_fence = !in_fence;
            while i < bytes.len() && bytes[i] != b'\n' {
                out[i] = b' ';
                i += 1;
            }
            line_start = true;
            if i < bytes.len() {
                i += 1;
            }
            continue;
        }
        if in_fence {
            if bytes[i] == b'\n' {
                line_start = true;
            } else {
                out[i] = b' ';
                line_start = false;
            }
            i += 1;
            continue;
        }
        if bytes[i] == b'`' {
            out[i] = b' ';
            i += 1;
            while i < bytes.len() && bytes[i] != b'`' && bytes[i] != b'\n' {
                out[i] = b' ';
                i += 1;
            }
            if i < bytes.len() && bytes[i] == b'`' {
                out[i] = b' ';
                i += 1;
            }
            line_start = false;
            continue;
        }
        if bytes[i..].starts_with(b"[[") {
            let start = i;
            if let Some(close) = body[i + 2..].find("]]") {
                let end = i + 2 + close + 2;
                if !body[start..end].contains('\n') {
                    for slot in &mut out[start..end] {
                        *slot = b' ';
                    }
                    i = end;
                    line_start = false;
                    continue;
                }
            }
        }
        if bytes[i] == b'[' {
            let start = i;
            if let Some(mid) = body[i + 1..].find("](")
                && let Some(close) = body[i + 1 + mid + 2..].find(')')
            {
                let end = i + 1 + mid + 2 + close + 1;
                if !body[start..end].contains('\n') {
                    for slot in &mut out[start..end] {
                        *slot = b' ';
                    }
                    i = end;
                    line_start = false;
                    continue;
                }
            }
        }
        line_start = bytes[i] == b'\n';
        i += 1;
    }
    String::from_utf8(out).unwrap_or_else(|_| body.to_string())
}

fn find_whole_word(haystack: &str, needle: &str) -> Option<(usize, usize)> {
    let lower_hay = haystack.to_lowercase();
    let lower_needle = needle.to_lowercase();
    // Only use case-folded byte offsets when UTF-8 length matches (true for ASCII and almost all Latin).
    if lower_hay.len() != haystack.len() {
        let start = haystack.find(needle)?;
        let end = start + needle.len();
        return is_boundary(haystack, start, end).then_some((start, end));
    }
    let mut from = 0;
    while let Some(pos) = lower_hay[from..].find(&lower_needle) {
        let start = from + pos;
        let end = start + lower_needle.len();
        if is_boundary(haystack, start, end) {
            return Some((start, end));
        }
        from = end;
    }
    None
}

fn is_boundary(text: &str, start: usize, end: usize) -> bool {
    let left_ok = text[..start]
        .chars()
        .next_back()
        .is_none_or(|c| !c.is_alphanumeric());
    let right_ok = text[end..]
        .chars()
        .next()
        .is_none_or(|c| !c.is_alphanumeric());
    left_ok && right_ok
}
