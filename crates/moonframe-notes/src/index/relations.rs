//! Typed relations, dynamic node types, tag-nodes, kept binary files,
//! citations, and glossary lookups over the derived SQLite index.

use {
    super::Index,
    crate::{
        Error,
        index::query::{Listed, Order},
        text,
    },
    rusqlite::{OptionalExtension, params},
    serde::Serialize,
    std::collections::{BTreeMap, HashMap, HashSet},
};

/// Well-known typed relation keys and their human labels from both ends.
pub const KNOWN_RELATIONS: &[(&str, &str, &str)] = &[
    ("related", "Related", "Related"),
    ("author", "Author", "Author of"),
    ("founder", "Founder", "Founder of"),
    ("owner", "Owner", "Owner of"),
    ("project", "Project", "In this project"),
    ("topic", "Topic", "About this topic"),
    ("source", "Source", "Cited by"),
    ("parent", "Parent", "Child of"),
    ("part_of", "Part of", "Contains"),
];

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct RelationWords {
    pub label: String,
    pub inverse: String,
}

/// Human-facing forward and inverse wording for a frontmatter relation key.
pub fn relation_words(key: &str) -> RelationWords {
    let lower = key.trim().to_ascii_lowercase();
    if let Some((_, label, inverse)) = KNOWN_RELATIONS.iter().find(|(k, ..)| *k == lower) {
        return RelationWords {
            label: (*label).to_string(),
            inverse: (*inverse).to_string(),
        };
    }
    let words = lower.replace(['_', '-'], " ");
    let words = words.trim();
    let mut chars = words.chars();
    let label = match chars.next() {
        Some(first) => format!("{}{}", first.to_uppercase(), chars.as_str()),
        None => key.to_string(),
    };
    RelationWords {
        inverse: format!("{label} of"),
        label,
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct TypeCount {
    pub kind: String,
    pub count: i64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct RelationLink {
    pub path: Option<String>,
    pub title: String,
    pub target: String,
    pub line: i64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct RelationGroup {
    pub property: String,
    pub label: String,
    pub links: Vec<RelationLink>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct EmbedRef {
    pub path: String,
    pub title: String,
    pub line: i64,
    pub mode: String,
    pub anchor: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct KeptFileRow {
    pub path: String,
    pub label: String,
    pub kind: String,
    pub month: String,
    pub kept_in_path: String,
    pub kept_in_title: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct CitationRow {
    pub label: String,
    pub raw: String,
    pub author: Option<String>,
    pub target: Option<String>,
    pub url: Option<String>,
    pub line: i64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct GlossaryTerm {
    pub path: String,
    pub title: String,
    pub aliases: Vec<String>,
    pub description: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct TagSuggestion {
    pub path: String,
    pub title: String,
    pub score: usize,
}

impl Index {
    /// Distinct `type:` values present in the vault with their counts, most common first.
    /// Excludes implicit `day` notes when `include_days` is false.
    pub fn types(&self, include_days: bool) -> Result<Vec<TypeCount>, Error> {
        let sql = if include_days {
            "SELECT lower(kind), count(*) FROM notes WHERE kind IS NOT NULL AND kind != '' GROUP BY lower(kind) ORDER BY count(*) DESC, lower(kind)"
        } else {
            "SELECT lower(kind), count(*) FROM notes WHERE kind IS NOT NULL AND kind != '' AND lower(kind) != 'day' GROUP BY lower(kind) ORDER BY count(*) DESC, lower(kind)"
        };
        let mut statement = self.db.prepare_cached(sql)?;
        let rows = statement.query_map([], |row| {
            Ok(TypeCount {
                kind: row.get(0)?,
                count: row.get(1)?,
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Notes carrying `type: <kind>` (case-insensitive) across all folders.
    pub fn list_by_type(
        &self,
        kind: &str,
        order: Order,
        offset: usize,
        limit: usize,
    ) -> Result<Vec<Listed>, Error> {
        let order = match order {
            Order::Modified => "sort_time DESC, path",
            Order::Title => "title_key, path",
        };
        let sql = format!(
            "SELECT path, title, excerpt, sort_time, words FROM notes WHERE lower(kind) = ?1 ORDER BY {order} LIMIT ?2 OFFSET ?3"
        );
        let mut statement = self.db.prepare_cached(&sql)?;
        let rows = statement.query_map(
            params![kind.to_ascii_lowercase(), limit as i64, offset as i64],
            |row| {
                Ok(Listed {
                    path: row.get(0)?,
                    title: row.get(1)?,
                    excerpt: row.get(2)?,
                    mtime: row.get(3)?,
                    words: row.get(4)?,
                })
            },
        )?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Count of notes carrying `type: <kind>`.
    pub fn count_by_type(&self, kind: &str) -> Result<i64, Error> {
        Ok(self.db.query_row(
            "SELECT count(*) FROM notes WHERE lower(kind) = ?1",
            [kind.to_ascii_lowercase()],
            |row| row.get(0),
        )?)
    }

    /// Outgoing typed frontmatter relations from `path`, grouped by property key.
    pub fn relations_out(&self, path: &str) -> Result<Vec<RelationGroup>, Error> {
        let Some(id) = self.row_of(path)? else {
            return Ok(Vec::new());
        };
        let mut statement = self.db.prepare_cached(
            "SELECT l.property, l.target, l.display, l.line, d.path, d.title
             FROM links l
             LEFT JOIN notes d ON d.id = l.dst
             WHERE l.note = ?1 AND l.property IS NOT NULL AND l.property != 'tagged'
             ORDER BY l.line, l.rowid",
        )?;
        let rows = statement.query_map([id], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, Option<String>>(2)?,
                row.get::<_, i64>(3)?,
                row.get::<_, Option<String>>(4)?,
                row.get::<_, Option<String>>(5)?,
            ))
        })?;
        let mut groups: BTreeMap<String, Vec<RelationLink>> = BTreeMap::new();
        for row in rows {
            let (property, target, display, line, dst_path, dst_title) = row?;
            let title = display.or(dst_title).unwrap_or_else(|| target.clone());
            groups
                .entry(property.to_ascii_lowercase())
                .or_default()
                .push(RelationLink {
                    path: dst_path,
                    title,
                    target,
                    line,
                });
        }
        Ok(groups
            .into_iter()
            .map(|(property, links)| RelationGroup {
                label: relation_words(&property).label,
                property,
                links,
            })
            .collect())
    }

    /// Incoming typed frontmatter relations pointing to `path`, grouped by property key
    /// with inverse wording (`"Founder of"`, `"In this project"`).
    pub fn relations_in(&self, path: &str) -> Result<Vec<RelationGroup>, Error> {
        let Some(id) = self.row_of(path)? else {
            return Ok(Vec::new());
        };
        let mut statement = self.db.prepare_cached(
            "SELECT l.property, s.path, s.title, l.line
             FROM links l
             JOIN notes s ON s.id = l.note
             WHERE l.dst = ?1 AND l.note != ?1 AND l.property IS NOT NULL AND l.property != 'tagged'
             ORDER BY s.sort_time DESC, s.path, l.line",
        )?;
        let rows = statement.query_map([id], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, i64>(3)?,
            ))
        })?;
        let mut groups: BTreeMap<String, Vec<RelationLink>> = BTreeMap::new();
        for row in rows {
            let (property, src_path, src_title, line) = row?;
            groups
                .entry(property.to_ascii_lowercase())
                .or_default()
                .push(RelationLink {
                    target: src_title.clone(),
                    path: Some(src_path),
                    title: src_title,
                    line,
                });
        }
        Ok(groups
            .into_iter()
            .map(|(property, links)| RelationGroup {
                label: relation_words(&property).inverse,
                property,
                links,
            })
            .collect())
    }

    /// Notes linked to `target_path` via frontmatter relation `property` (e.g. `project`, `tagged`).
    pub fn by_relation(
        &self,
        property: &str,
        target_path: &str,
        offset: usize,
        limit: usize,
    ) -> Result<Vec<Listed>, Error> {
        let Some(id) = self.row_of(target_path)? else {
            return Ok(Vec::new());
        };
        let mut statement = self.db.prepare_cached(
            "SELECT DISTINCT s.path, s.title, s.excerpt, s.sort_time, s.words
             FROM links l
             JOIN notes s ON s.id = l.note
             WHERE l.dst = ?1 AND lower(l.property) = ?2
             ORDER BY s.sort_time DESC, s.path
             LIMIT ?3 OFFSET ?4",
        )?;
        let rows = statement.query_map(
            params![
                id,
                property.to_ascii_lowercase(),
                limit as i64,
                offset as i64
            ],
            |row| {
                Ok(Listed {
                    path: row.get(0)?,
                    title: row.get(1)?,
                    excerpt: row.get(2)?,
                    mtime: row.get(3)?,
                    words: row.get(4)?,
                })
            },
        )?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Notes that embed (`![[...]]`) `path`.
    pub fn embeds_of(&self, path: &str, limit: usize) -> Result<Vec<EmbedRef>, Error> {
        let Some(id) = self.row_of(path)? else {
            return Ok(Vec::new());
        };
        let mut statement = self.db.prepare_cached(
            "SELECT s.path, s.title, l.line, COALESCE(l.embed_mode, 'full'), l.anchor
             FROM links l
             JOIN notes s ON s.id = l.note
             WHERE l.dst = ?1 AND l.note != ?1 AND l.kind = 'embed'
             ORDER BY s.sort_time DESC, s.path, l.line
             LIMIT ?2",
        )?;
        let rows = statement.query_map(params![id, limit as i64], |row| {
            Ok(EmbedRef {
                path: row.get(0)?,
                title: row.get(1)?,
                line: row.get(2)?,
                mode: row.get(3)?,
                anchor: row.get(4)?,
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Members of a `type: tag` node via `tagged: ["[[tag]]"]`.
    pub fn tag_members(
        &self,
        tag_path: &str,
        offset: usize,
        limit: usize,
    ) -> Result<Vec<Listed>, Error> {
        self.by_relation("tagged", tag_path, offset, limit)
    }

    /// Suggests `type: tag` nodes for `path` based on tags worn by its 1-hop neighbours
    /// (weight 2) and whole-word mentions of tag titles/aliases in its body (weight 1, capped at 5).
    pub fn suggest_tags(&self, path: &str, limit: usize) -> Result<Vec<TagSuggestion>, Error> {
        let Some(id) = self.row_of(path)? else {
            return Ok(Vec::new());
        };
        let already: HashSet<i64> = {
            let mut stmt = self.db.prepare_cached(
                "SELECT l.dst FROM links l WHERE l.note = ?1 AND lower(l.property) = 'tagged' AND l.dst IS NOT NULL",
            )?;
            let rows = stmt.query_map([id], |row| row.get::<_, i64>(0))?;
            rows.collect::<Result<_, _>>()?
        };
        // Candidate tag nodes (`type: tag`).
        let mut tag_stmt = self.db.prepare_cached(
            "SELECT id, path, title FROM notes WHERE lower(kind) = 'tag' AND id != ?1",
        )?;
        let tags: Vec<(i64, String, String)> = tag_stmt
            .query_map([id], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?
            .collect::<Result<_, _>>()?;
        if tags.is_empty() {
            return Ok(Vec::new());
        }

        let mut scores: HashMap<i64, usize> = HashMap::new();

        // Neighbours' tags (weight 2 per neighbour).
        let mut neighbour_stmt = self.db.prepare_cached(
            "SELECT DISTINCT CASE WHEN note = ?1 THEN dst ELSE note END AS nb
             FROM links WHERE (note = ?1 OR dst = ?1) AND dst IS NOT NULL AND note != dst",
        )?;
        let neighbours: Vec<i64> = neighbour_stmt
            .query_map([id], |row| row.get::<_, i64>(0))?
            .collect::<Result<_, _>>()?;
        let mut nb_tags_stmt = self.db.prepare_cached(
            "SELECT DISTINCT dst FROM links WHERE note = ?1 AND lower(property) = 'tagged' AND dst IS NOT NULL",
        )?;
        for nb in neighbours {
            for tag_id in nb_tags_stmt.query_map([nb], |row| row.get::<_, i64>(0))? {
                let tag_id = tag_id?;
                if !already.contains(&tag_id) && tag_id != id {
                    *scores.entry(tag_id).or_default() += 2;
                }
            }
        }

        // Word mentions in this note's title + body (weight 1, capped at 5).
        let body: String = self
            .db
            .query_row(
                "SELECT title || ' ' || body FROM fts WHERE rowid = ?1",
                [id],
                |row| row.get::<_, String>(0),
            )
            .optional()?
            .unwrap_or_default()
            .to_lowercase();
        for (tag_id, _, title) in &tags {
            if already.contains(tag_id) {
                continue;
            }
            let needle = title.trim().to_lowercase();
            if needle.chars().count() < 2 {
                continue;
            }
            let count = count_word_occurrences(&body, &needle).min(5);
            if count > 0 {
                *scores.entry(*tag_id).or_default() += count;
            }
        }

        let mut ranked: Vec<TagSuggestion> = tags
            .into_iter()
            .filter_map(|(tag_id, tag_path, title)| {
                let score = scores.get(&tag_id).copied().unwrap_or(0);
                (score > 0).then_some(TagSuggestion {
                    path: tag_path,
                    title,
                    score,
                })
            })
            .collect();
        ranked.sort_by(|a, b| b.score.cmp(&a.score).then_with(|| a.title.cmp(&b.title)));
        ranked.truncate(limit);
        Ok(ranked)
    }

    /// Deduplicated kept binary files (`attachments/` and `raw/assets/`), newest month first.
    pub fn files(&self, offset: usize, limit: usize) -> Result<Vec<KeptFileRow>, Error> {
        let mut statement = self.db.prepare_cached(
            "SELECT k.path, k.label, k.kind, n.path, n.title
             FROM kept_files k
             JOIN notes n ON n.id = k.note
             ORDER BY n.path, k.line",
        )?;
        let rows = statement.query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, String>(4)?,
            ))
        })?;
        let mut seen: HashSet<String> = HashSet::new();
        let mut all = Vec::new();
        for row in rows {
            let (path, label, kind, kept_in_path, kept_in_title) = row?;
            if !seen.insert(path.clone()) {
                continue;
            }
            let month = attachment_month(&path);
            all.push(KeptFileRow {
                path,
                label,
                kind,
                month,
                kept_in_path,
                kept_in_title,
            });
        }
        all.sort_by(|a, b| {
            b.month
                .cmp(&a.month)
                .then_with(|| text::key(&a.label).cmp(&text::key(&b.label)))
        });
        Ok(all.into_iter().skip(offset).take(limit).collect())
    }

    /// Whether `rel_path` is indexed as a kept binary file in the vault.
    pub fn is_kept_file(&self, rel_path: &str) -> Result<bool, Error> {
        let count: i64 = self.db.query_row(
            "SELECT count(*) FROM kept_files WHERE path = ?1",
            [rel_path],
            |row| row.get(0),
        )?;
        Ok(count > 0)
    }

    /// Footnote citations extracted from `path`.
    pub fn citations(&self, path: &str) -> Result<Vec<CitationRow>, Error> {
        let Some(id) = self.row_of(path)? else {
            return Ok(Vec::new());
        };
        let mut statement = self.db.prepare_cached(
            "SELECT label, raw, author, target, url, line FROM citations WHERE note = ?1 ORDER BY line",
        )?;
        let rows = statement.query_map([id], |row| {
            Ok(CitationRow {
                label: row.get(0)?,
                raw: row.get(1)?,
                author: row.get(2)?,
                target: row.get(3)?,
                url: row.get(4)?,
                line: row.get(5)?,
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// All `type: term` glossary nodes with their aliases and short description/excerpt.
    pub fn glossary_terms(&self) -> Result<Vec<GlossaryTerm>, Error> {
        let mut stmt = self.db.prepare_cached(
            "SELECT id, path, title, excerpt, props FROM notes WHERE lower(kind) = 'term' ORDER BY title_key",
        )?;
        let rows: Vec<(i64, String, String, String, String)> = stmt
            .query_map([], |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                ))
            })?
            .collect::<Result<_, _>>()?;
        let mut alias_stmt = self
            .db
            .prepare_cached("SELECT alias FROM aliases WHERE note = ?1 ORDER BY rowid")?;
        let mut out = Vec::with_capacity(rows.len());
        for (id, path, title, excerpt, props_json) in rows {
            let aliases: Vec<String> = alias_stmt
                .query_map([id], |row| row.get::<_, String>(0))?
                .collect::<Result<_, _>>()?;
            let description = serde_json::from_str::<serde_json::Value>(&props_json)
                .ok()
                .and_then(|v| {
                    v.get("description")
                        .and_then(|d| d.as_str())
                        .map(str::to_string)
                })
                .filter(|d| !d.trim().is_empty())
                .unwrap_or(excerpt);
            out.push(GlossaryTerm {
                path,
                title,
                aliases,
                description,
            });
        }
        Ok(out)
    }
}

fn attachment_month(path: &str) -> String {
    let mut parts = path.split('/');
    if parts
        .next()
        .is_some_and(|p| p.eq_ignore_ascii_case("attachments"))
        && let (Some(year), Some(month)) = (parts.next(), parts.next())
        && year.len() == 4
        && month.len() == 2
        && year.bytes().all(|b| b.is_ascii_digit())
        && month.bytes().all(|b| b.is_ascii_digit())
    {
        return format!("{year}-{month}");
    }
    String::new()
}

fn count_word_occurrences(haystack: &str, needle: &str) -> usize {
    let mut count = 0;
    let mut from = 0;
    while let Some(pos) = haystack[from..].find(needle) {
        let start = from + pos;
        let end = start + needle.len();
        let left_ok = haystack[..start]
            .chars()
            .next_back()
            .is_none_or(|c| !c.is_alphanumeric());
        let right_ok = haystack[end..]
            .chars()
            .next()
            .is_none_or(|c| !c.is_alphanumeric());
        if left_ok && right_ok {
            count += 1;
        }
        from = end;
    }
    count
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn relation_words_handle_known_and_custom_keys() {
        let founder = relation_words("founder");
        assert_eq!(
            (founder.label.as_str(), founder.inverse.as_str()),
            ("Founder", "Founder of")
        );
        let custom = relation_words("inspired_by");
        assert_eq!(
            (custom.label.as_str(), custom.inverse.as_str()),
            ("Inspired by", "Inspired by of")
        );
    }

    #[test]
    fn extracts_month_from_attachment_paths() {
        assert_eq!(attachment_month("attachments/2026/12/abcd.pdf"), "2026-12");
        assert_eq!(attachment_month("raw/assets/pic.png"), "");
    }
}
