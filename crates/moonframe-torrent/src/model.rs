//! A torrent as Riptide sees it, whatever engine runs it, and what its
//! state means: which filters it falls in, and how a row draws it.

use serde_json::{Map, Value};

/// One torrent's fields, read from an engine's own names.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Torrent {
    pub hash: String,
    pub name: String,
    pub size: i64,
    /// 0 to 1.
    pub progress: f64,
    /// The engine's own state word (qBittorrent's `stalledUP`).
    pub state: String,
    pub down: i64,
    pub up: i64,
    pub ratio: f64,
    pub eta: i64,
    /// Connected seeds and leechers, and how many the trackers know of.
    pub seeds: i64,
    pub seeds_total: i64,
    pub peers: i64,
    pub peers_total: i64,
    pub category: String,
    pub tags: Vec<String>,
    /// The tracker it last announced to with success; empty when none.
    pub tracker: String,
    /// `None` when the engine does not say.
    pub private: Option<bool>,
    pub tracker_error: bool,
    pub tracker_warning: bool,
    pub added: i64,
    pub completed: i64,
    pub seeding_time: i64,
    pub uploaded: i64,
    pub downloaded: i64,
    pub save_path: String,
}

impl Torrent {
    /// From qBittorrent's fields for the torrent `hash`.
    pub(crate) fn from_qbittorrent(hash: &str, fields: &Map<String, Value>) -> Self {
        let int = |key: &str| fields.get(key).and_then(Value::as_i64).unwrap_or(0);
        let float = |key: &str| fields.get(key).and_then(Value::as_f64).unwrap_or(0.0);
        let text = |key: &str| {
            fields
                .get(key)
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned()
        };
        let flag = |key: &str| fields.get(key).and_then(Value::as_bool).unwrap_or(false);
        let tags = text("tags")
            .split(',')
            .map(str::trim)
            .filter(|tag| !tag.is_empty())
            .map(str::to_owned)
            .collect();
        Self {
            hash: hash.to_owned(),
            name: text("name"),
            size: int("size"),
            progress: float("progress").clamp(0.0, 1.0),
            state: text("state"),
            down: int("dlspeed"),
            up: int("upspeed"),
            ratio: float("ratio"),
            eta: int("eta"),
            seeds: int("num_seeds"),
            seeds_total: int("num_complete"),
            peers: int("num_leechs"),
            peers_total: int("num_incomplete"),
            category: text("category"),
            tags,
            tracker: text("tracker"),
            private: fields.get("private").and_then(Value::as_bool),
            // A tracker that answers with an error, or, for a private
            // torrent, one that cannot be reached at all: with no DHT to
            // fall back on, it is not announcing anywhere.
            tracker_error: flag("has_tracker_error")
                || (fields.get("private").and_then(Value::as_bool) == Some(true)
                    && flag("has_other_announce_error")),
            tracker_warning: flag("has_tracker_warning"),
            added: int("added_on"),
            completed: int("completion_on"),
            seeding_time: int("seeding_time"),
            uploaded: int("uploaded"),
            downloaded: int("downloaded"),
            save_path: text("save_path"),
        }
    }

    /// What the torrent is doing, in Riptide's own few words.
    pub(crate) fn activity(&self) -> Activity {
        match self.state.as_str() {
            "error" | "missingFiles" => Activity::Error,
            "stoppedDL" | "stoppedUP" | "pausedDL" | "pausedUP" => Activity::Stopped,
            "checkingDL" | "checkingUP" | "checkingResumeData" | "moving" | "allocating" => {
                Activity::Checking
            },
            "queuedDL" | "queuedUP" => Activity::Queued,
            "stalledDL" => Activity::Stalled,
            "metaDL" | "forcedMetaDL" => Activity::Metadata,
            "downloading" | "forcedDL" => Activity::Downloading,
            "uploading" | "forcedUP" | "stalledUP" => Activity::Seeding,
            _ => Activity::Unknown,
        }
    }

    /// Whether it falls under the status filter `id`.
    pub(crate) fn in_status(&self, id: &str) -> bool {
        let activity = self.activity();
        match id {
            "downloading" => {
                matches!(
                    activity,
                    Activity::Downloading | Activity::Metadata | Activity::Stalled
                ) || (activity == Activity::Queued && self.progress < 1.0)
            },
            "seeding" => {
                activity == Activity::Seeding
                    || (activity == Activity::Queued && self.progress >= 1.0)
            },
            "completed" => self.progress >= 1.0,
            "stopped" => activity == Activity::Stopped,
            "active" => self.down > 0 || self.up > 0,
            "stalled" => self.state == "stalledDL" || self.state == "stalledUP",
            "checking" => activity == Activity::Checking,
            "errored" => activity == Activity::Error,
            "tracker-error" => self.tracker_error,
            _ => true,
        }
    }

    /// How its row shows its state: a label, an icon and a tone.
    pub(crate) fn look(&self) -> (&'static str, &'static str, &'static str) {
        if self.tracker_error && self.activity() != Activity::Error {
            return ("Tracker error", "triangle-alert", "danger");
        }
        match self.activity() {
            Activity::Error if self.state == "missingFiles" => {
                ("Missing files", "triangle-alert", "danger")
            },
            Activity::Error => ("Error", "triangle-alert", "danger"),
            Activity::Stopped => ("Stopped", "pause", "muted"),
            Activity::Checking if self.state == "moving" => ("Moving", "refresh-cw", "muted"),
            Activity::Checking => ("Checking", "refresh-cw", "muted"),
            Activity::Queued => ("Queued", "clock", "muted"),
            Activity::Stalled => ("Stalled", "clock", "warning"),
            Activity::Metadata => ("Fetching metadata", "arrow-down", "accent"),
            Activity::Downloading => ("Downloading", "arrow-down", "accent"),
            Activity::Seeding => ("Seeding", "arrow-up", "success"),
            Activity::Unknown => ("Unknown", "circle-help", "muted"),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Activity {
    // keep-sorted start
    Checking,
    Downloading,
    Error,
    Metadata,
    Queued,
    Seeding,
    Stalled,
    Stopped,
    Unknown,
    // keep-sorted end
}

/// The status filters, in the order the sidebar lists them.
pub(crate) const STATUSES: &[(&str, &str, &str)] = &[
    ("all", "All", "layers"),
    ("downloading", "Downloading", "arrow-down"),
    ("seeding", "Seeding", "arrow-up"),
    ("completed", "Completed", "check"),
    ("stopped", "Stopped", "pause"),
    ("active", "Active", "activity"),
    ("stalled", "Stalled", "clock"),
    ("checking", "Checking", "refresh-cw"),
    ("errored", "Errored", "circle-x"),
    ("tracker-error", "Tracker errors", "triangle-alert"),
];
