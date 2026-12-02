//! Per-note visit timestamps kept in the app's cache folder (`visits.json`,
//! outside the vault) so the UI can highlight notes and blocks changed by
//! agents or external editors since you last looked.

use {
    crate::{Error, write::atomic_write},
    serde::{Deserialize, Serialize},
    std::{
        collections::BTreeMap,
        fs,
        path::{Path, PathBuf},
    },
};

/// Visits within 30 minutes of the sitting's start count as the same sitting.
const SITTING_MS: i64 = 30 * 60 * 1000;

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
struct Entry {
    /// Timestamp of the previous sitting (what counts as "since you last looked").
    previous_ms: i64,
    /// Start of the current sitting.
    sitting_ms: i64,
}

/// Persisted visit log for a vault.
#[derive(Clone, Debug, Default)]
pub struct Visits {
    file: PathBuf,
    entries: BTreeMap<String, Entry>,
}

impl Visits {
    /// Loads `visits.json` inside `cache_dir` (empty when absent or unreadable).
    pub fn load(cache_dir: &Path) -> Self {
        let file = cache_dir.join("visits.json");
        let entries = fs::read_to_string(&file)
            .ok()
            .and_then(|raw| serde_json::from_str::<BTreeMap<String, Entry>>(&raw).ok())
            .unwrap_or_default();
        Self { file, entries }
    }

    /// Records a visit to `note_key` (its ULID `id`, or path fallback) at `now_ms`.
    pub fn record(&mut self, note_key: &str, now_ms: i64) -> Result<(), Error> {
        let entry = self.entries.entry(note_key.to_string()).or_insert(Entry {
            previous_ms: now_ms,
            sitting_ms: now_ms,
        });
        if now_ms - entry.sitting_ms > SITTING_MS {
            entry.previous_ms = entry.sitting_ms;
            entry.sitting_ms = now_ms;
        }
        self.save()
    }

    /// The cutoff timestamp for "changed since you last looked" on `note_key`.
    pub fn last_seen(&self, note_key: &str) -> Option<i64> {
        self.entries.get(note_key).map(|e| e.previous_ms)
    }

    /// Whether a change made at `changed_at_ms` is newer than the last sitting on `note_key`.
    pub fn is_unseen(&self, note_key: &str, changed_at_ms: i64) -> bool {
        self.last_seen(note_key)
            .is_some_and(|seen| changed_at_ms > seen)
    }

    fn save(&self) -> Result<(), Error> {
        let json = serde_json::to_vec_pretty(&self.entries)
            .map_err(|e| Error::Invalid(format!("visits json: {e}")))?;
        atomic_write(&self.file, &json)
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn sitting_window_keeps_previous_cutoff_until_next_sitting() {
        let temp = tempfile::tempdir().unwrap();
        let mut visits = Visits::load(temp.path());
        let t0 = 1_700_000_000_000;
        visits.record("note-1", t0).unwrap();
        assert_eq!(visits.last_seen("note-1"), Some(t0));
        // 5 minutes later: still same sitting.
        visits.record("note-1", t0 + 5 * 60 * 1000).unwrap();
        assert_eq!(visits.last_seen("note-1"), Some(t0));
        // 45 minutes later: new sitting, previous moves to t0.
        visits.record("note-1", t0 + 45 * 60 * 1000).unwrap();
        assert_eq!(visits.last_seen("note-1"), Some(t0));
        assert!(visits.is_unseen("note-1", t0 + 1000));

        // Reload from disk.
        let reloaded = Visits::load(temp.path());
        assert_eq!(reloaded.last_seen("note-1"), Some(t0));
    }
}
