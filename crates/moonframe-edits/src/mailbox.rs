//! Where the `edit` provider and `moonframe mcp edit` meet: a folder. The
//! provider writes the edit there as it changes (`current.json`) and reads
//! the agent's requests from `inbox/`, answering each beside it; neither
//! waits for the other to be running.
//!
//! An agent may only ask what a user's click may: apply operations, undo,
//! redo, move the playhead, choose clips. Opening, loading and saving
//! files stay the app's.

use {
    serde_json::Value,
    std::{
        path::{Path, PathBuf},
        time::{SystemTime, UNIX_EPOCH},
    },
};

/// The keys a request from the inbox may carry.
pub(crate) const ALLOWED: &[&str] = &[
    "apply",
    "by",
    "label",
    "mark_playhead",
    "redo",
    "seek",
    "select",
    "split_playhead",
    "undo",
];
/// The most requests read in one look, so a flood cannot hold the provider.
const MOST: usize = 32;
/// The largest request read.
const MOST_BYTES: u64 = 4 << 20;

/// The folder: `$MOONFRAME_EDIT`, else the cache folder's `moonframe/edit`.
pub fn default_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("MOONFRAME_EDIT").filter(|d| !d.is_empty()) {
        return PathBuf::from(dir);
    }
    let cache = std::env::var_os("XDG_CACHE_HOME")
        .filter(|d| !d.is_empty())
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".cache")))
        .unwrap_or_else(std::env::temp_dir);
    cache.join("moonframe").join("edit")
}

pub(crate) fn inbox(dir: &Path) -> PathBuf {
    dir.join("inbox")
}

/// Writes `value` to `path` whole: beside it first, then in its place.
pub(crate) fn write(path: &Path, value: &Value) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut temp = path.as_os_str().to_owned();
    temp.push(".writing");
    let temp = PathBuf::from(temp);
    std::fs::write(&temp, value.to_string())?;
    std::fs::rename(&temp, path)
}

pub(crate) fn read(path: &Path) -> Option<Value> {
    let meta = std::fs::symlink_metadata(path).ok()?;
    if !meta.is_file() || meta.len() > MOST_BYTES {
        return None;
    }
    serde_json::from_str(&std::fs::read_to_string(path).ok()?).ok()
}

/// The requests waiting, oldest first: `(name, request)`. A file that is
/// no request is answered as one that failed.
pub(crate) fn waiting(dir: &Path) -> Vec<(String, Option<Value>)> {
    let Ok(entries) = std::fs::read_dir(inbox(dir)) else {
        return Vec::new();
    };
    let mut names: Vec<String> = entries
        .filter_map(Result::ok)
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|n| n.ends_with(".json") && !n.ends_with(".reply.json") && is_name(n))
        .collect();
    names.sort();
    names.truncate(MOST);
    names
        .into_iter()
        .map(|name| {
            let path = inbox(dir).join(&name);
            let request = read(&path);
            let _ = std::fs::remove_file(&path);
            (name, request)
        })
        .collect()
}

/// Answers the request `name` (`x.json` is answered in `x.reply.json`).
pub(crate) fn answer(dir: &Path, name: &str, reply: &Value) {
    let stem = name.trim_end_matches(".json");
    let _ = write(&inbox(dir).join(format!("{stem}.reply.json")), reply);
}

/// A request's file name: letters, digits, `-` and `_`, then `.json`.
pub(crate) fn is_name(name: &str) -> bool {
    let stem = name.trim_end_matches(".json");
    !stem.is_empty()
        && stem.len() <= 80
        && stem
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.')
        && !stem.contains("..")
}

/// A name for a new request, in time order.
pub(crate) fn fresh_name() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    format!("{nanos:024}-{}", std::process::id())
}
