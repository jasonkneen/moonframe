//! Automated Journal synthesis (`journal/YYYY-MM-DD.md` `## Changes` derived
//! from that day's git commits) and live Today standing points (inbox count,
//! unresolved links, orphans, duplicate titles, stale tracked notes).

use {
    crate::{Error, Index, Vault, read_note},
    serde::Serialize,
    std::{collections::BTreeMap, path::Path},
};

/// The auto-maintained section heading in `journal/YYYY-MM-DD.md`.
pub const DAY_CHANGES: &str = "Changes";

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct DaySummary {
    pub date: String,
    pub points: Vec<String>,
    pub thumbnails: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct StandingPoints {
    pub inbox_count: usize,
    pub unresolved_count: usize,
    pub orphan_count: usize,
    pub duplicate_titles: Vec<Vec<String>>,
    pub stale_tracked: Vec<String>,
}

impl Vault {
    /// Live standing health and review points for Today's Journal view.
    /// Never writes to disk.
    pub fn standing_points(&self, stale_before_ms: Option<i64>) -> Result<StandingPoints, Error> {
        standing_points_in(&self.root, &self.index, stale_before_ms)
    }
}

pub(crate) fn standing_points_in(
    root: &Path,
    index: &Index,
    stale_before_ms: Option<i64>,
) -> Result<StandingPoints, Error> {
    let inbox_count = read_note(root, "inbox.md")
        .map(|text| {
            text.lines()
                .filter(|line| {
                    let t = line.trim_start();
                    t.starts_with("- ") || t.starts_with("* ") || t.starts_with("+ ")
                })
                .count()
        })
        .unwrap_or(0);

    let unresolved_count = index.unresolved(200)?.len();
    let orphan_count = index.orphans("wiki", 200)?.len();

    // Duplicate titles across non-day notes.
    let mut by_title: BTreeMap<String, Vec<String>> = BTreeMap::new();
    {
        let mut stmt = index.db().prepare_cached(
            "SELECT title_key, path FROM notes WHERE COALESCE(lower(kind), '') != 'day' ORDER BY path",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?;
        for row in rows {
            let (title_key, path) = row?;
            by_title.entry(title_key).or_default().push(path);
        }
    }
    let duplicate_titles: Vec<Vec<String>> = by_title
        .into_values()
        .filter(|paths| paths.len() > 1)
        .collect();

    // Tracked notes (`tracked: true`) quiet since `stale_before_ms`.
    let mut stale_tracked = Vec::new();
    if let Some(cutoff) = stale_before_ms {
        let mut stmt = index.db().prepare_cached(
            "SELECT n.path FROM notes n
             JOIN props p ON p.note = n.id
             WHERE p.key = 'tracked' AND p.value = 'true' AND n.sort_time < ?1
             ORDER BY n.sort_time ASC LIMIT 50",
        )?;
        let rows = stmt.query_map([cutoff], |row| row.get::<_, String>(0))?;
        for row in rows {
            stale_tracked.push(row?);
        }
    }

    Ok(StandingPoints {
        inbox_count,
        unresolved_count,
        orphan_count,
        duplicate_titles,
        stale_tracked,
    })
}

#[cfg(feature = "history")]
pub(crate) use history_journal::build_journal_sync;

#[cfg(feature = "history")]
mod history_journal {
    use {
        super::*,
        crate::{
            history::{Actor, ChangeKind},
            parse, text,
        },
        chrono::{Local, TimeZone},
        std::collections::BTreeSet,
    };

    const NAMES_SHOWN: usize = 3;

    impl Vault {
        /// Synthesizes a concise summary of vault changes that occurred on `date` (`YYYY-MM-DD`).
        pub fn day_summary(&self, date: &str) -> Result<DaySummary, Error> {
            let Some(history) = self.history() else {
                return Ok(DaySummary {
                    date: date.to_string(),
                    ..DaySummary::default()
                });
            };
            day_summary_from(history, date)
        }

        /// Updates the `## Changes` section of `journal/<date>.md` from that day's git commits.
        /// Never creates an empty day file when there were no changes. Preserves any bullets
        /// a human manually edited inside `## Changes` (detected via history locks).
        /// Returns `Ok(true)` if the day file was updated.
        pub fn sync_journal_day(&mut self, date: &str) -> Result<bool, Error> {
            let Some(history) = self.history() else {
                return Ok(false);
            };
            let day_path = format!("journal/{date}.md");
            let current = match self.read(&day_path) {
                Ok(text) => text,
                Err(Error::NotFound(_)) => String::new(),
                Err(error) => return Err(error),
            };
            let Some(updated) = build_journal_sync(history, &day_path, &current, date)? else {
                return Ok(false);
            };
            let message = format!("Journal for {date}");
            self.write_as(
                &day_path,
                &updated,
                (!current.is_empty()).then_some(current.as_str()),
                date,
                Actor::Seed,
                &message,
            )?;
            Ok(true)
        }
    }

    pub(crate) fn day_summary_from(
        history: &crate::History,
        date: &str,
    ) -> Result<DaySummary, Error> {
        let entries = history.log_all(500, None)?;
        let day_path = format!("journal/{date}.md");

        let mut captured: Vec<String> = Vec::new();
        let mut created: Vec<String> = Vec::new();
        let mut wiki_updated: Vec<String> = Vec::new();
        let mut noted: Vec<String> = Vec::new();
        let mut deleted: Vec<String> = Vec::new();
        let mut thumbnails: Vec<String> = Vec::new();
        let mut seen_thumbs: BTreeSet<String> = BTreeSet::new();

        for entry in entries.iter().rev() {
            if local_day(entry.at_ms) != date {
                continue;
            }
            // Skip initial seed and journal self-updates.
            if entry.actor == Some(Actor::Seed)
                && (entry.message.starts_with("Journal for ")
                    || entry.message == "Initialize vault history")
            {
                continue;
            }
            let changes = history.changes(&entry.oid)?;
            for changed in changes {
                if !crate::is_note(&changed.path) || changed.path == day_path {
                    continue;
                }
                let title = text::stem(&changed.path).to_string();
                let link = format!("[[{title}]]");
                let lower = changed.path.to_ascii_lowercase();
                match changed.change {
                    ChangeKind::Added => {
                        if lower.starts_with("raw/") || lower.starts_with("sources/") {
                            push_unique(&mut captured, link);
                        } else {
                            push_unique(&mut created, link);
                        }
                    },
                    ChangeKind::Modified => {
                        if lower.starts_with("wiki/") {
                            push_unique(&mut wiki_updated, link);
                        } else {
                            push_unique(&mut noted, link);
                        }
                    },
                    ChangeKind::Deleted => {
                        push_unique(&mut deleted, title);
                    },
                }
                if changed.change != ChangeKind::Deleted
                    && thumbnails.len() < 8
                    && let Ok(Some(content)) = history.read(&entry.oid, &changed.path)
                {
                    let parsed = parse(&changed.path, &content);
                    for file in parsed.kept_files {
                        if file.kind == parse::KeptFileKind::Image
                            && seen_thumbs.insert(file.path.clone())
                            && thumbnails.len() < 8
                        {
                            thumbnails.push(file.path);
                        }
                    }
                }
            }
        }

        let mut points = Vec::new();
        if !captured.is_empty() {
            points.push(format!("Captured {}", format_list(&captured)));
        }
        if !created.is_empty() {
            points.push(format!("Created {}", format_list(&created)));
        }
        if !wiki_updated.is_empty() {
            points.push(format!("Updated wiki pages {}", format_list(&wiki_updated)));
        }
        if !noted.is_empty() {
            points.push(format!("Edited {}", format_list(&noted)));
        }
        if !deleted.is_empty() {
            points.push(format!("Removed {}", format_list(&deleted)));
        }

        Ok(DaySummary {
            date: date.to_string(),
            points,
            thumbnails,
        })
    }

    pub(crate) fn build_journal_sync(
        history: &crate::History,
        day_path: &str,
        current: &str,
        date: &str,
    ) -> Result<Option<String>, Error> {
        let summary = day_summary_from(history, date)?;
        if summary.points.is_empty() {
            return Ok(None);
        }

        // Preserve any anchored blocks inside `## Changes` that a human edited.
        let mut preserved: Vec<String> = Vec::new();
        if !current.is_empty()
            && let Ok(locks) = history.locks(day_path)
        {
            for block in parse::split_blocks(current) {
                if block
                    .section
                    .as_deref()
                    .is_some_and(|s| parse::section_key(s) == parse::section_key(DAY_CHANGES))
                    && block
                        .anchor
                        .as_deref()
                        .is_some_and(|id| locks.is_block_locked(id))
                {
                    preserved.push(block.text);
                }
            }
        }

        let mut lines: Vec<String> = summary
            .points
            .iter()
            .map(|point| format!("- {point}"))
            .collect();
        for kept in preserved {
            if !lines.iter().any(|l| l == &kept) {
                lines.push(kept);
            }
        }
        let section_text = lines.join("\n");
        let base_doc = if current.is_empty() {
            parse::with_id(&format!("# {date}\n"), &text::ulid())
        } else {
            current.to_string()
        };
        let updated = parse::replace_section(&base_doc, DAY_CHANGES, &section_text);
        Ok((updated != current).then_some(updated))
    }

    fn local_day(at_ms: i64) -> String {
        Local
            .timestamp_millis_opt(at_ms)
            .single()
            .map_or_else(String::new, |dt| dt.format("%Y-%m-%d").to_string())
    }

    fn push_unique(list: &mut Vec<String>, item: String) {
        if !list.iter().any(|existing| existing == &item) {
            list.push(item);
        }
    }

    fn format_list(items: &[String]) -> String {
        let shown: Vec<&str> = items.iter().take(NAMES_SHOWN).map(String::as_str).collect();
        let rest = items.len().saturating_sub(shown.len());
        if rest > 0 {
            return format!("{} and {rest} more", shown.join(", "));
        }
        match shown.len() {
            0 => String::new(),
            1 => shown[0].to_string(),
            n => format!("{} and {}", shown[..n - 1].join(", "), shown[n - 1]),
        }
    }
}
