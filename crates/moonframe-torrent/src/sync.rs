//! qBittorrent's `sync/maindata` kept up to date: the first answer is
//! whole, every later one (asked with the last `rid`) holds only what
//! changed, field by field, plus what was removed.

use {
    serde_json::{Map, Value},
    std::collections::{BTreeMap, BTreeSet},
};

/// Everything `sync/maindata` told so far.
#[derive(Debug, Default)]
pub(crate) struct Maindata {
    /// The `rid` to ask with next.
    pub rid: u64,
    /// Each torrent's fields by hash, as qBittorrent names them.
    pub torrents: BTreeMap<String, Map<String, Value>>,
    /// Category name to its fields (`savePath`, limits).
    pub categories: BTreeMap<String, Map<String, Value>>,
    pub tags: BTreeSet<String>,
    /// Tracker URL to the hashes of the torrents announcing to it.
    pub trackers: BTreeMap<String, BTreeSet<String>>,
    /// Speeds, totals, free space, DHT nodes, connection status.
    pub server: Map<String, Value>,
}

impl Maindata {
    /// Take one answer in. Returns whether anything changed.
    pub(crate) fn apply(&mut self, answer: &Value) -> bool {
        let Some(answer) = answer.as_object() else {
            return false;
        };
        if let Some(rid) = answer.get("rid").and_then(Value::as_u64) {
            self.rid = rid;
        }
        if answer.get("full_update").and_then(Value::as_bool) == Some(true) {
            self.torrents.clear();
            self.categories.clear();
            self.tags.clear();
            self.trackers.clear();
            self.server.clear();
        }
        let mut changed = false;
        if let Some(torrents) = answer.get("torrents").and_then(Value::as_object) {
            for (hash, fields) in torrents {
                if let Some(fields) = fields.as_object() {
                    merge(self.torrents.entry(hash.clone()).or_default(), fields);
                    changed = true;
                }
            }
        }
        for hash in strings(answer.get("torrents_removed")) {
            changed |= self.torrents.remove(&hash).is_some();
            for hashes in self.trackers.values_mut() {
                hashes.remove(&hash);
            }
        }
        if let Some(categories) = answer.get("categories").and_then(Value::as_object) {
            for (name, fields) in categories {
                if let Some(fields) = fields.as_object() {
                    merge(self.categories.entry(name.clone()).or_default(), fields);
                    changed = true;
                }
            }
        }
        for name in strings(answer.get("categories_removed")) {
            changed |= self.categories.remove(&name).is_some();
        }
        for tag in strings(answer.get("tags")) {
            changed |= self.tags.insert(tag);
        }
        for tag in strings(answer.get("tags_removed")) {
            changed |= self.tags.remove(&tag);
        }
        if let Some(trackers) = answer.get("trackers").and_then(Value::as_object) {
            for (url, hashes) in trackers {
                self.trackers
                    .insert(url.clone(), strings(Some(hashes)).collect());
                changed = true;
            }
        }
        for url in strings(answer.get("trackers_removed")) {
            changed |= self.trackers.remove(&url).is_some();
        }
        if let Some(server) = answer.get("server_state").and_then(Value::as_object) {
            merge(&mut self.server, server);
            changed = true;
        }
        changed
    }
}

fn merge(into: &mut Map<String, Value>, fields: &Map<String, Value>) {
    for (key, value) in fields {
        into.insert(key.clone(), value.clone());
    }
}

fn strings(value: Option<&Value>) -> impl Iterator<Item = String> + '_ {
    value
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|item| item.as_str().map(str::to_owned))
}
