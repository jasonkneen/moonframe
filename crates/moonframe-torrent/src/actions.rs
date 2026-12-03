//! What the user does to torrents: add, start, stop, remove, reannounce,
//! recheck, file them under a category or tags, and set file priorities.
//! Read from a mod's message, then run against qBittorrent's Web API.

use {
    crate::qbit::{Client, Failure},
    serde_json::Value,
    std::{fs, path::Path},
};

/// The largest .torrent file read: real ones are kilobytes, a few big
/// ones a few megabytes.
const TORRENT_LIMIT: u64 = 16 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Action {
    // keep-sorted start
    Add(Add),
    Category {
        hashes: Vec<String>,
        category: String,
    },
    FilePriority {
        hash: String,
        ids: Vec<i64>,
        priority: i64,
    },
    Reannounce(Vec<String>),
    Recheck(Vec<String>),
    Remove {
        hashes: Vec<String>,
        files: bool,
    },
    Start(Vec<String>),
    Stop(Vec<String>),
    Tags {
        hashes: Vec<String>,
        add: Vec<String>,
        remove: Vec<String>,
    },
    ToggleAltSpeeds,
    // keep-sorted end
}

/// A torrent to add: magnet links or URLs, and .torrent files on disk.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Add {
    pub links: Vec<String>,
    pub files: Vec<String>,
    pub category: String,
    pub tags: Vec<String>,
    /// Added stopped, to look at first.
    pub stopped: bool,
    /// The files are already there: seed without checking them.
    pub skip_check: bool,
    pub sequential: bool,
    /// Where the content already is (a cross-seed); empty: the category's
    /// folder, or qBittorrent's own.
    pub save_path: String,
    /// A cross-seed: its files are checked, and it stops once checked, so
    /// nothing downloads over the other torrent's files; the provider
    /// starts it when every piece is there.
    pub cross_seed: bool,
}

/// The action a mod's message asks for, if any. `selected` stands in when
/// the message names no torrents.
pub(crate) fn parse(message: &Value, selected: Option<&str>) -> Option<Action> {
    let message = message.as_object()?;
    let hashes = |value: &Value| -> Vec<String> {
        match value {
            Value::String(hash) => vec![hash.clone()],
            Value::Array(list) => list
                .iter()
                .filter_map(|v| v.as_str().map(str::to_owned))
                .collect(),
            _ => selected
                .map(|hash| vec![hash.to_owned()])
                .unwrap_or_default(),
        }
    };
    let words = |value: Option<&Value>| -> Vec<String> {
        match value {
            Some(Value::String(text)) => text
                .split(',')
                .map(str::trim)
                .filter(|w| !w.is_empty())
                .map(str::to_owned)
                .collect(),
            Some(Value::Array(list)) => list
                .iter()
                .filter_map(|v| v.as_str().map(str::to_owned))
                .collect(),
            _ => Vec::new(),
        }
    };
    let action = if let Some(value) = message.get("start") {
        Action::Start(hashes(value))
    } else if let Some(value) = message.get("stop") {
        Action::Stop(hashes(value))
    } else if let Some(value) = message.get("reannounce") {
        Action::Reannounce(hashes(value))
    } else if let Some(value) = message.get("recheck") {
        Action::Recheck(hashes(value))
    } else if let Some(value) = message.get("remove") {
        let (target, files) = match value.as_object() {
            Some(remove) => (
                remove.get("hashes").cloned().unwrap_or(Value::Bool(true)),
                remove
                    .get("files")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
            ),
            None => (value.clone(), false),
        };
        Action::Remove {
            hashes: hashes(&target),
            files,
        }
    } else if let Some(value) = message.get("set_category") {
        let category = value
            .get("category")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned();
        let target = value.get("hashes").cloned().unwrap_or(Value::Bool(true));
        Action::Category {
            hashes: hashes(&target),
            category,
        }
    } else if let Some(value) = message.get("tags") {
        let target = value.get("hashes").cloned().unwrap_or(Value::Bool(true));
        Action::Tags {
            hashes: hashes(&target),
            add: words(value.get("add")),
            remove: words(value.get("remove")),
        }
    } else if let Some(value) = message.get("file_priority") {
        let hash = value
            .get("hash")
            .and_then(Value::as_str)
            .map(str::to_owned)
            .or_else(|| selected.map(str::to_owned))?;
        let ids = match value.get("id")? {
            Value::Array(list) => list.iter().filter_map(Value::as_i64).collect(),
            other => other.as_i64().into_iter().collect(),
        };
        let priority = value.get("priority").and_then(Value::as_i64)?;
        Action::FilePriority {
            hash,
            ids,
            priority,
        }
    } else if let Some(value) = message.get("add") {
        let links = value
            .get("links")
            .and_then(Value::as_str)
            .unwrap_or("")
            .lines()
            .map(str::trim)
            .filter(|line| is_link(line))
            .map(str::to_owned)
            .collect();
        Action::Add(Add {
            links,
            files: words(value.get("files")),
            category: value
                .get("category")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned(),
            tags: words(value.get("tags")),
            stopped: value
                .get("stopped")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            skip_check: value
                .get("skip_check")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            sequential: value
                .get("sequential")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            save_path: value
                .get("save_path")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned(),
            cross_seed: value
                .get("cross_seed")
                .and_then(Value::as_bool)
                .unwrap_or(false),
        })
    } else if message.contains_key("alt_speeds") {
        Action::ToggleAltSpeeds
    } else {
        return None;
    };
    Some(action)
}

/// A magnet link, or a URL qBittorrent can fetch a .torrent from.
pub(crate) fn is_link(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    lower.starts_with("magnet:?")
        || lower.starts_with("http://")
        || lower.starts_with("https://")
        || lower.starts_with("bc://bt/")
}

/// Which names qBittorrent's API uses: 5.0 (Web API 2.11) renamed pause and
/// resume to stop and start.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Api {
    pub major: u32,
    pub minor: u32,
}

impl Api {
    pub(crate) fn parse(version: &str) -> Self {
        let mut parts = version.trim().trim_start_matches('v').split('.');
        let major = parts.next().and_then(|p| p.parse().ok()).unwrap_or(2);
        let minor = parts.next().and_then(|p| p.parse().ok()).unwrap_or(0);
        Self { major, minor }
    }

    pub(crate) fn stop_start(self) -> bool {
        (self.major, self.minor) >= (2, 11)
    }
}

/// Run `action`. Returns a short sentence saying what was done.
pub(crate) fn run(client: &mut Client, api: Api, action: &Action) -> Result<String, Failure> {
    let joined = |hashes: &[String]| hashes.join("|");
    let none = || Failure::Body("no torrent is selected".to_owned());
    match action {
        Action::Start(hashes)
        | Action::Stop(hashes)
        | Action::Reannounce(hashes)
        | Action::Recheck(hashes) => {
            if hashes.is_empty() {
                return Err(none());
            }
            let (path, done) = match action {
                Action::Start(_) if api.stop_start() => ("torrents/start", "Started"),
                Action::Start(_) => ("torrents/resume", "Started"),
                Action::Stop(_) if api.stop_start() => ("torrents/stop", "Stopped"),
                Action::Stop(_) => ("torrents/pause", "Stopped"),
                Action::Reannounce(_) => ("torrents/reannounce", "Announced again to its trackers"),
                _ => ("torrents/recheck", "Checking its files"),
            };
            client.post_form(path, &[("hashes", &joined(hashes))])?;
            Ok(done.to_owned())
        },
        Action::Remove { hashes, files } => {
            if hashes.is_empty() {
                return Err(none());
            }
            let delete = if *files {
                "true"
            } else {
                "false"
            };
            client.post_form("torrents/delete", &[
                ("hashes", &joined(hashes)),
                ("deleteFiles", delete),
            ])?;
            Ok(if *files {
                "Removed, with its files"
            } else {
                "Removed; its files stay"
            }
            .to_owned())
        },
        Action::Category { hashes, category } => {
            client.post_form("torrents/setCategory", &[
                ("hashes", &joined(hashes)),
                ("category", category),
            ])?;
            Ok(if category.is_empty() {
                "Category cleared".to_owned()
            } else {
                format!("Filed under {category}")
            })
        },
        Action::Tags {
            hashes,
            add,
            remove,
        } => {
            if !add.is_empty() {
                client.post_form("torrents/addTags", &[
                    ("hashes", &joined(hashes)),
                    ("tags", &add.join(",")),
                ])?;
            }
            if !remove.is_empty() {
                client.post_form("torrents/removeTags", &[
                    ("hashes", &joined(hashes)),
                    ("tags", &remove.join(",")),
                ])?;
            }
            Ok("Tags changed".to_owned())
        },
        Action::FilePriority {
            hash,
            ids,
            priority,
        } => {
            let ids: Vec<String> = ids.iter().map(i64::to_string).collect();
            client.post_form("torrents/filePrio", &[
                ("hash", hash),
                ("id", &ids.join("|")),
                ("priority", &priority.to_string()),
            ])?;
            Ok("File priority set".to_owned())
        },
        Action::ToggleAltSpeeds => {
            client.post_form("transfer/toggleSpeedLimitsMode", &[])?;
            Ok("Alternative speeds switched".to_owned())
        },
        Action::Add(add) => add_torrents(client, api, add),
    }
}

fn add_torrents(client: &mut Client, api: Api, add: &Add) -> Result<String, Failure> {
    if add.links.is_empty() && add.files.is_empty() {
        return Err(Failure::Body(
            "give a magnet link, a URL or a .torrent file".to_owned(),
        ));
    }
    let mut torrents = Vec::new();
    for path in &add.files {
        let bytes = read_torrent(Path::new(path)).map_err(Failure::Body)?;
        let name = Path::new(path)
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| "file.torrent".to_owned());
        torrents.push((name, bytes));
    }
    let links = add.links.join("\n");
    let tags = add.tags.join(",");
    let stopped_key = if api.stop_start() {
        "stopped"
    } else {
        "paused"
    };
    let flag = |on: bool| {
        if on {
            "true"
        } else {
            "false"
        }
    };
    let mut fields: Vec<(&str, &str)> = vec![
        (stopped_key, flag(add.stopped && !add.cross_seed)),
        ("skip_checking", flag(add.skip_check && !add.cross_seed)),
        ("sequentialDownload", flag(add.sequential)),
    ];
    if add.cross_seed {
        // Checked, then stopped (qBittorrent 4.5 and later; Riptide's own).
        fields.push(("stopCondition", "FilesChecked"));
    }
    if !links.is_empty() {
        fields.push(("urls", &links));
    }
    if !add.category.is_empty() {
        fields.push(("category", &add.category));
        // Save where the category says, as the Add dialog promises;
        // without it qBittorrent keeps its default folder.
        fields.push(("autoTMM", "true"));
    }
    if !tags.is_empty() {
        fields.push(("tags", &tags));
    }
    if !add.save_path.is_empty() {
        // Exactly where the files are, whatever the category says.
        fields.retain(|(key, _)| *key != "autoTMM");
        fields.push(("autoTMM", "false"));
        fields.push(("savepath", &add.save_path));
    }
    let files: Vec<(&str, &str, &[u8])> = torrents
        .iter()
        .map(|(name, bytes)| ("torrents", name.as_str(), bytes.as_slice()))
        .collect();
    let answer = client.post_multipart("torrents/add", &fields, &files)?;
    // qBittorrent 4 answers "Fails." with 200; 5.2 a count in JSON.
    if answer.trim() == "Fails." {
        return Err(Failure::Refused(
            200,
            "it could not read the torrent".to_owned(),
        ));
    }
    if let Ok(counts) = serde_json::from_str::<Value>(&answer)
        && counts.get("success_count").and_then(Value::as_u64) == Some(0)
        && counts.get("pending_count").and_then(Value::as_u64) == Some(0)
    {
        return Err(Failure::Refused(
            200,
            "it added none: already there, or unreadable".to_owned(),
        ));
    }
    let count = add.links.len() + torrents.len();
    Ok(if count == 1 {
        "Torrent added".to_owned()
    } else {
        format!("{count} torrents added")
    })
}

fn read_torrent(path: &Path) -> Result<Vec<u8>, String> {
    let size = fs::metadata(path)
        .map_err(|error| format!("{}: {error}", path.display()))?
        .len();
    if size > TORRENT_LIMIT {
        return Err(format!(
            "{} is too large for a .torrent file",
            path.display()
        ));
    }
    let bytes = fs::read(path).map_err(|error| format!("{}: {error}", path.display()))?;
    // Every .torrent is a bencoded dictionary.
    if bytes.first() != Some(&b'd') {
        return Err(format!("{} is not a .torrent file", path.display()));
    }
    Ok(bytes)
}
