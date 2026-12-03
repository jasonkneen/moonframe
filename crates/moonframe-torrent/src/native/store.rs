//! What the native engine keeps besides libtorrent's fast-resume data:
//! categories and their folders, each torrent's category and tags, and the
//! network settings the VPN guard and the user change. One JSON file.

use {
    serde_json::{Map, Value, json},
    std::{
        collections::{BTreeMap, BTreeSet},
        fs,
        path::{Path, PathBuf},
    },
};

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Store {
    /// Category name to its folder (empty: the default folder/name).
    pub categories: BTreeMap<String, String>,
    pub tags: BTreeSet<String>,
    /// Torrent hash to its category and tags.
    pub torrents: BTreeMap<String, (String, Vec<String>)>,
    pub save_path: String,
    /// The interface to bind to; empty: any.
    pub interface: String,
    pub listen_port: u16,
    pub upnp: bool,
    pub lsd: bool,
    pub dht: bool,
    pub alt_speeds: bool,
    /// Bytes a second while alternative speeds are on.
    pub alt_down: i32,
    pub alt_up: i32,
    /// A SOCKS5 proxy as `host:port`; empty: none.
    pub proxy: String,
}

impl Store {
    pub(crate) fn new(downloads: &Path) -> Self {
        Self {
            categories: BTreeMap::new(),
            tags: BTreeSet::new(),
            torrents: BTreeMap::new(),
            save_path: downloads.display().to_string(),
            interface: String::new(),
            listen_port: 6881,
            upnp: true,
            lsd: true,
            dht: true,
            alt_speeds: false,
            alt_down: 1024 * 1024,
            alt_up: 512 * 1024,
            proxy: String::new(),
        }
    }

    /// Where a torrent of `category` goes.
    pub(crate) fn folder(&self, category: &str) -> String {
        match self.categories.get(category) {
            Some(path) if !path.is_empty() => path.clone(),
            Some(_) => Path::new(&self.save_path)
                .join(category)
                .display()
                .to_string(),
            None => self.save_path.clone(),
        }
    }

    pub(crate) fn category(&self, hash: &str) -> &str {
        self.torrents
            .get(hash)
            .map_or("", |(category, _)| category.as_str())
    }

    pub(crate) fn torrent_tags(&self, hash: &str) -> &[String] {
        self.torrents
            .get(hash)
            .map_or(&[], |(_, tags)| tags.as_slice())
    }

    pub(crate) fn json(&self) -> Value {
        let torrents: Map<String, Value> = self
            .torrents
            .iter()
            .map(|(hash, (category, tags))| {
                (hash.clone(), json!({ "category": category, "tags": tags }))
            })
            .collect();
        json!({
            "categories": self.categories,
            "tags": self.tags,
            "torrents": torrents,
            "save_path": self.save_path,
            "interface": self.interface,
            "listen_port": self.listen_port,
            "upnp": self.upnp,
            "lsd": self.lsd,
            "dht": self.dht,
            "alt_speeds": self.alt_speeds,
            "alt_down": self.alt_down,
            "alt_up": self.alt_up,
            "proxy": self.proxy,
        })
    }

    pub(crate) fn load(file: &Path, downloads: &Path) -> Self {
        let mut store = Self::new(downloads);
        let Some(value) = fs::read_to_string(file)
            .ok()
            .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        else {
            return store;
        };
        let text = |key: &str| value.get(key).and_then(Value::as_str).map(str::to_owned);
        let flag = |key: &str| value.get(key).and_then(Value::as_bool);
        if let Some(categories) = value.get("categories").and_then(Value::as_object) {
            store.categories = categories
                .iter()
                .map(|(name, path)| (name.clone(), path.as_str().unwrap_or("").to_owned()))
                .collect();
        }
        if let Some(tags) = value.get("tags").and_then(Value::as_array) {
            store.tags = tags
                .iter()
                .filter_map(|t| t.as_str().map(str::to_owned))
                .collect();
        }
        if let Some(torrents) = value.get("torrents").and_then(Value::as_object) {
            for (hash, entry) in torrents {
                let category = entry
                    .get("category")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_owned();
                let tags = entry
                    .get("tags")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .filter_map(|t| t.as_str().map(str::to_owned))
                    .collect();
                store.torrents.insert(hash.clone(), (category, tags));
            }
        }
        if let Some(path) = text("save_path") {
            store.save_path = path;
        }
        store.interface = text("interface").unwrap_or_default();
        store.listen_port = value
            .get("listen_port")
            .and_then(Value::as_u64)
            .and_then(|p| u16::try_from(p).ok())
            .unwrap_or(store.listen_port);
        store.upnp = flag("upnp").unwrap_or(store.upnp);
        store.lsd = flag("lsd").unwrap_or(store.lsd);
        store.dht = flag("dht").unwrap_or(store.dht);
        store.alt_speeds = flag("alt_speeds").unwrap_or(false);
        store.proxy = text("proxy").unwrap_or_default();
        store
    }

    pub(crate) fn save(&self, file: &PathBuf) {
        if let Some(folder) = file.parent() {
            let _ = fs::create_dir_all(folder);
        }
        let temporary = file.with_extension("json.tmp");
        if let Ok(text) = serde_json::to_string_pretty(&self.json())
            && fs::write(&temporary, text).is_ok()
        {
            let _ = fs::rename(&temporary, file);
        }
    }
}
