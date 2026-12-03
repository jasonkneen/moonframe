//! Riptide's own engine (libtorrent, through moonframe-libtorrent), behind
//! the same Web API qBittorrent answers: `sync/maindata`, `torrents/*`,
//! `app/preferences` and the rest are answered here, in process, so the
//! views, the actions and the VPN guard work on either engine unchanged.
//! The same answers can later be served over HTTP for Sonarr, Radarr and
//! the like (plans/riptide.md, phase 5).
//!
//! It announces as `-RT0100-` (Riptide 0.1.0.0), never as another client.

mod store;

use {
    crate::qbit::Failure,
    moonframe_libtorrent::{Engine, Settings, Status},
    serde_json::{Map, Value, json},
    std::{
        collections::BTreeMap,
        env,
        net::IpAddr,
        path::{Path, PathBuf},
        time::{Duration, Instant},
    },
    store::Store,
};

/// Riptide's version, as trackers see it in the peer ID and User-Agent.
const VERSION: &str = "0.1.0";
/// The peer ID prefix: Riptide 0.1.0.0, Azureus style.
const FINGERPRINT: &str = "-RT0100-";
/// How often trackers are read for the error flags (each torrent's list).
const TRACKERS: Duration = Duration::from_secs(10);
/// How often changed torrents save their fast-resume data.
const RESUME: Duration = Duration::from_secs(60);

pub(crate) struct Native {
    engine: Engine,
    store: Store,
    file: PathBuf,
    rid: u64,
    /// Per torrent: its tracker URLs, an error, an unreachable one.
    trackers: BTreeMap<String, (Vec<String>, bool, bool)>,
    trackers_at: Option<Instant>,
    saved_at: Instant,
    problems: Vec<String>,
}

impl Native {
    /// Start the engine, its state under `folder` (fast-resume data and the
    /// store), downloading to `~/Downloads/Riptide` unless the store says
    /// otherwise.
    pub(crate) fn start(folder: &Path) -> Result<Self, String> {
        let home = env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
        let file = folder.join("native.json");
        let store = Store::load(&file, &home.join("Downloads").join("Riptide"));
        let engine = Engine::new(&settings(&store, &folder.join("resume")))?;
        Ok(Self {
            engine,
            store,
            file,
            rid: 0,
            trackers: BTreeMap::new(),
            trackers_at: None,
            saved_at: Instant::now(),
            problems: Vec::new(),
        })
    }

    pub(crate) fn version() -> String {
        format!("v{VERSION} (libtorrent {})", Engine::version())
    }

    fn apply(&mut self) {
        let resume = self.file.with_file_name("resume");
        self.engine.apply(&settings(&self.store, &resume));
        self.store.save(&self.file);
    }

    /// Keep libtorrent's alerts flowing and its resume data saved.
    fn housekeeping(&mut self) {
        self.problems.extend(self.engine.poll());
        let excess = self.problems.len().saturating_sub(20);
        self.problems.drain(..excess);
        if self.saved_at.elapsed() >= RESUME {
            self.engine.save_changed();
            self.saved_at = Instant::now();
        }
    }

    fn read_trackers(&mut self, statuses: &[Status]) {
        if self.trackers_at.is_some_and(|at| at.elapsed() < TRACKERS) {
            return;
        }
        self.trackers_at = Some(Instant::now());
        self.trackers = statuses
            .iter()
            .map(|status| {
                let list = self.engine.trackers(&status.hash);
                let urls = list.iter().map(|t| t.url.clone()).collect();
                let error = list
                    .iter()
                    .any(|t| t.contacted && !t.working && !t.message.is_empty() && t.fails == 0);
                let unreachable =
                    !list.is_empty() && list.iter().all(|t| t.fails > 0 && !t.working);
                (status.hash.clone(), (urls, error, unreachable))
            })
            .collect();
    }

    pub(crate) fn get_text(&mut self, path: &str) -> Result<String, Failure> {
        match path {
            "app/version" => Ok(Self::version()),
            "app/webapiVersion" => Ok("2.11.0".to_owned()),
            _ => self.get_json(path).map(|value| value.to_string()),
        }
    }

    pub(crate) fn get_json(&mut self, path: &str) -> Result<Value, Failure> {
        let (route, query) = path.split_once('?').unwrap_or((path, ""));
        let param = |key: &str| {
            query
                .split('&')
                .find_map(|pair| {
                    pair.strip_prefix(key)
                        .and_then(|rest| rest.strip_prefix('='))
                })
                .unwrap_or("")
                .to_owned()
        };
        match route {
            "sync/maindata" => Ok(self.maindata()),
            // What Sonarr, Radarr and the like read through the Web API.
            "torrents/info" => {
                let data = self.maindata();
                let category = param("category");
                let wanted: Vec<String> = param("hashes")
                    .split('|')
                    .filter(|h| !h.is_empty())
                    .map(str::to_owned)
                    .collect();
                Ok(data["torrents"]
                    .as_object()
                    .into_iter()
                    .flatten()
                    .filter(|(hash, fields)| {
                        (wanted.is_empty() || wanted.contains(hash))
                            && (category.is_empty()
                                || fields["category"] == category.replace("%20", " ").as_str())
                    })
                    .map(|(hash, fields)| {
                        let mut row = fields.clone();
                        row["hash"] = json!(hash);
                        row["content_path"] = json!(format!(
                            "{}/{}",
                            fields["save_path"].as_str().unwrap_or(""),
                            fields["name"].as_str().unwrap_or("")
                        ));
                        row
                    })
                    .collect())
            },
            "torrents/categories" => Ok(self
                .store
                .categories
                .keys()
                .map(|name| {
                    (
                        name.clone(),
                        json!({ "name": name, "savePath": self.store.folder(name) }),
                    )
                })
                .collect::<Map<String, Value>>()
                .into()),
            "torrents/properties" => {
                let hash = param("hash");
                let data = self.maindata();
                let fields = data
                    .pointer(&format!("/torrents/{hash}"))
                    .cloned()
                    .ok_or(Failure::Status(404))?;
                Ok(json!({
                    "save_path": fields["save_path"],
                    "total_size": fields["total_size"],
                    "seeding_time": fields["seeding_time"],
                    "total_uploaded": fields["uploaded"],
                    "total_downloaded": fields["downloaded"],
                    "share_ratio": fields["ratio"],
                    "addition_date": fields["added_on"],
                    "completion_date": fields["completion_on"],
                    "is_private": fields["private"],
                }))
            },
            "transfer/info" => {
                let data = self.maindata();
                Ok(data["server_state"].clone())
            },
            "torrents/trackers" => Ok(self.trackers_of(&param("hash"))),
            "torrents/files" => Ok(self.files_of(&param("hash"))),
            "sync/torrentPeers" => Ok(self.peers_of(&param("hash"))),
            "app/preferences" => Ok(self.preferences()),
            "app/networkInterfaceList" => Ok(interfaces()
                .into_iter()
                .map(|(name, _)| json!({ "name": name, "value": name }))
                .collect()),
            "app/networkInterfaceAddressList" => {
                let wanted = param("iface");
                Ok(interfaces()
                    .into_iter()
                    .filter(|(name, _)| *name == wanted)
                    .flat_map(|(_, addresses)| addresses)
                    .map(Value::String)
                    .collect())
            },
            route if route.starts_with("rss/") => Err(Failure::Body(
                "RSS runs in qBittorrent; Riptide's own engine has none yet".to_owned(),
            )),
            _ => Err(Failure::Status(404)),
        }
    }

    pub(crate) fn post_form(
        &mut self,
        path: &str,
        form: &[(&str, &str)],
    ) -> Result<String, Failure> {
        let field = |key: &str| {
            form.iter()
                .find(|(k, _)| *k == key)
                .map(|(_, v)| (*v).to_owned())
                .unwrap_or_default()
        };
        let hashes = self.hashes(&field("hashes"));
        let each = |native: &mut Self, act: fn(&mut Engine, &str) -> bool| {
            for hash in &hashes {
                act(&mut native.engine, hash);
            }
            Ok(String::new())
        };
        match path {
            "auth/login" => Ok("Ok.".to_owned()),
            "torrents/start" | "torrents/resume" => each(self, Engine::resume),
            "torrents/stop" | "torrents/pause" => each(self, Engine::pause),
            "torrents/reannounce" => each(self, Engine::reannounce),
            "torrents/recheck" => each(self, Engine::recheck),
            "torrents/delete" => {
                let files = field("deleteFiles") == "true";
                for hash in &hashes {
                    self.engine.remove(hash, files);
                    self.store.torrents.remove(hash);
                }
                self.store.save(&self.file);
                Ok(String::new())
            },
            "torrents/setCategory" => {
                let category = field("category");
                if !category.is_empty() && !self.store.categories.contains_key(&category) {
                    return Err(Failure::Refused(409, "no such category".to_owned()));
                }
                for hash in &hashes {
                    self.store.torrents.entry(hash.clone()).or_default().0 = category.clone();
                }
                self.store.save(&self.file);
                Ok(String::new())
            },
            "torrents/addTags" | "torrents/removeTags" => {
                let tags: Vec<String> = field("tags")
                    .split(',')
                    .map(str::trim)
                    .filter(|t| !t.is_empty())
                    .map(str::to_owned)
                    .collect();
                for hash in &hashes {
                    let entry = &mut self.store.torrents.entry(hash.clone()).or_default().1;
                    for tag in &tags {
                        if path == "torrents/addTags" {
                            if !entry.contains(tag) {
                                entry.push(tag.clone());
                            }
                        } else {
                            entry.retain(|t| t != tag);
                        }
                    }
                }
                if path == "torrents/addTags" {
                    self.store.tags.extend(tags);
                }
                self.store.save(&self.file);
                Ok(String::new())
            },
            "torrents/createCategory" => {
                let category = field("category");
                if !category_name_ok(&category) {
                    return Err(Failure::Refused(400, "not a category name".to_owned()));
                }
                self.store.categories.insert(category, field("savePath"));
                self.store.save(&self.file);
                Ok(String::new())
            },
            "torrents/filePrio" => {
                let hash = field("hash");
                // qBittorrent's 0 skip, 1 normal, 6 high, 7 maximum; libtorrent's
                // normal is 4.
                let priority = match field("priority").parse::<i32>().unwrap_or(1) {
                    1 => 4,
                    other => other.clamp(0, 7),
                };
                let mut done = true;
                for id in field("id").split('|').filter_map(|i| i.parse::<i32>().ok()) {
                    done &= self.engine.set_file_priority(&hash, id, priority);
                }
                if done {
                    Ok(String::new())
                } else {
                    Err(Failure::Refused(
                        409,
                        "its metadata has not come yet".to_owned(),
                    ))
                }
            },
            "transfer/toggleSpeedLimitsMode" => {
                self.store.alt_speeds = !self.store.alt_speeds;
                self.apply();
                Ok(String::new())
            },
            "app/setPreferences" => {
                let preferences: Value = serde_json::from_str(&field("json"))
                    .map_err(|e| Failure::Body(e.to_string()))?;
                self.set_preferences(&preferences);
                Ok(String::new())
            },
            _ => Err(Failure::Status(404)),
        }
    }

    /// `torrents/add`: magnet links and .torrent URLs (`urls`, one a line)
    /// and .torrent files, with qBittorrent's fields.
    pub(crate) fn post_multipart(
        &mut self,
        path: &str,
        fields: &[(&str, &str)],
        files: &[(&str, &str, &[u8])],
    ) -> Result<String, Failure> {
        if path != "torrents/add" {
            return Err(Failure::Status(404));
        }
        let field = |key: &str| {
            fields
                .iter()
                .find(|(k, _)| *k == key)
                .map(|(_, v)| (*v).to_owned())
                .unwrap_or_default()
        };
        let category = field("category");
        let tags: Vec<String> = field("tags")
            .split(',')
            .map(str::trim)
            .filter(|t| !t.is_empty())
            .map(str::to_owned)
            .collect();
        if !category.is_empty() && !category_name_ok(&category) {
            return Err(Failure::Refused(400, "not a category name".to_owned()));
        }
        // A new category gets a folder of its own under the default one.
        if !category.is_empty() && !self.store.categories.contains_key(&category) {
            self.store
                .categories
                .insert(category.clone(), String::new());
        }
        let save_path = match field("savepath") {
            path if !path.is_empty() => path,
            _ => self.store.folder(&category),
        };
        // qBittorrent's `stopCondition=FilesChecked`: check, then stop.
        let check_only = field("stopCondition") == "FilesChecked";
        let paused = check_only || field("stopped") == "true" || field("paused") == "true";
        let skip = !check_only && field("skip_checking") == "true";
        let sequential = field("sequentialDownload") == "true";
        let mut added = Vec::new();
        for link in field("urls")
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty())
        {
            let hash = if link.to_ascii_lowercase().starts_with("magnet:") {
                self.engine.add_magnet(link, &save_path, paused)
            } else {
                self.download(link).and_then(|bytes| {
                    self.engine
                        .add_torrent(&bytes, &save_path, paused, skip, sequential)
                })
            };
            added.push(hash.map_err(|problem| Failure::Refused(415, problem))?);
        }
        for (_, _, bytes) in files {
            let hash = self
                .engine
                .add_torrent(bytes, &save_path, paused, skip, sequential)
                .map_err(|problem| Failure::Refused(415, problem))?;
            added.push(hash);
        }
        if check_only {
            for hash in &added {
                self.engine.check_then_stop(hash);
            }
        }
        self.store.tags.extend(tags.iter().cloned());
        for hash in &added {
            self.store
                .torrents
                .insert(hash.clone(), (category.clone(), tags.clone()));
        }
        self.store.save(&self.file);
        self.trackers_at = None;
        Ok(json!({ "added_torrent_ids": added, "success_count": added.len(), "failure_count": 0, "pending_count": 0 }).to_string())
    }

    /// `all`, or hashes joined by `|`.
    fn hashes(&self, text: &str) -> Vec<String> {
        if text == "all" {
            return self.engine.statuses().into_iter().map(|s| s.hash).collect();
        }
        text.split('|')
            .filter(|h| !h.is_empty())
            .map(str::to_owned)
            .collect()
    }

    /// Every torrent, as qBittorrent's `sync/maindata` names its fields:
    /// always a full update (the provider merges either way).
    fn maindata(&mut self) -> Value {
        self.housekeeping();
        let statuses = self.engine.statuses();
        self.read_trackers(&statuses);
        self.rid += 1;
        let mut torrents = Map::new();
        let mut trackers: BTreeMap<String, Vec<String>> = BTreeMap::new();
        let (mut down, mut up, mut peers) = (0i64, 0i64, 0i64);
        for status in &statuses {
            let (urls, error, unreachable) =
                self.trackers.get(&status.hash).cloned().unwrap_or_default();
            for url in urls {
                trackers.entry(url).or_default().push(status.hash.clone());
            }
            down += i64::from(status.download_rate);
            up += i64::from(status.upload_rate);
            peers += i64::from(status.num_peers);
            torrents.insert(status.hash.clone(), self.fields(status, error, unreachable));
        }
        let categories: Map<String, Value> = self
            .store
            .categories
            .keys()
            .map(|name| {
                (
                    name.clone(),
                    json!({ "name": name, "savePath": self.store.folder(name) }),
                )
            })
            .collect();
        let listening = self.engine.listen_error().is_empty();
        json!({
            "rid": self.rid,
            "full_update": true,
            "torrents": torrents,
            "categories": categories,
            "tags": self.store.tags,
            "trackers": trackers,
            "server_state": {
                "dl_info_speed": down,
                "up_info_speed": up,
                "free_space_on_disk": free_space(Path::new(&self.store.save_path)),
                "dht_nodes": 0,
                "connection_status": if listening { "connected" } else { "disconnected" },
                "use_alt_speed_limits": self.store.alt_speeds,
                "total_peer_connections": peers,
                "global_ratio": global_ratio(&statuses),
                // What trackers said they saw us at, for the leak check.
                "last_external_address_v4": self.engine.external_address(),
            },
        })
    }

    fn fields(&self, s: &Status, error: bool, unreachable: bool) -> Value {
        let downloaded = s.all_time_download;
        let ratio = if downloaded > 0 {
            #[allow(clippy::cast_precision_loss)]
            let r = s.all_time_upload as f64 / downloaded as f64;
            r
        } else if s.total_done > 0 {
            #[allow(clippy::cast_precision_loss)]
            let r = s.all_time_upload as f64 / s.total_done as f64;
            r
        } else {
            0.0
        };
        let left = (s.total_wanted - s.total_done).max(0);
        let eta = if s.download_rate > 0 {
            left / i64::from(s.download_rate)
        } else {
            8_640_000
        };
        json!({
            "name": s.name,
            "size": s.total_wanted,
            "total_size": s.total_size,
            "progress": s.progress,
            "state": state(s),
            "dlspeed": s.download_rate,
            "upspeed": s.upload_rate,
            "ratio": ratio,
            "eta": eta,
            "num_seeds": s.num_seeds,
            "num_complete": s.num_complete,
            "num_leechs": (s.num_peers - s.num_seeds).max(0),
            "num_incomplete": s.num_incomplete,
            "category": self.store.category(&s.hash),
            "tags": self.store.torrent_tags(&s.hash).join(", "),
            "tracker": s.current_tracker,
            "private": s.is_private,
            "has_metadata": s.has_metadata,
            "has_tracker_error": error,
            "has_tracker_warning": false,
            "has_other_announce_error": unreachable,
            "added_on": s.added_time,
            "completion_on": if s.completed_time > 0 { s.completed_time } else { -1 },
            "seeding_time": s.seeding_seconds,
            "uploaded": s.all_time_upload,
            "downloaded": s.all_time_download,
            "save_path": s.save_path,
        })
    }

    fn trackers_of(&self, hash: &str) -> Value {
        let private = self
            .engine
            .statuses()
            .iter()
            .any(|s| s.hash == hash && s.is_private);
        let mut rows: Vec<Value> = ["** [DHT] **", "** [PeX] **", "** [LSD] **"]
            .iter()
            .map(|name| {
                json!({
                    "url": name, "tier": -1, "num_seeds": 0, "num_leeches": 0, "num_downloaded": 0,
                    "status": if private { 0 } else { 2 },
                    "msg": if private { "This torrent is private" } else { "" },
                })
            })
            .collect();
        for t in self.engine.trackers(hash) {
            let status = if t.updating {
                3
            } else if t.working {
                2
            } else if t.fails > 0 {
                4
            } else if t.contacted && !t.message.is_empty() {
                5
            } else {
                1
            };
            rows.push(json!({
                "url": t.url, "tier": t.tier, "status": status, "msg": t.message,
                "num_seeds": t.seeds, "num_leeches": t.leeches, "num_downloaded": t.downloaded,
                "endpoints": [{ "next_announce": crate::now() + t.next_announce }],
            }));
        }
        Value::Array(rows)
    }

    fn files_of(&self, hash: &str) -> Value {
        self.engine
            .files(hash)
            .into_iter()
            .map(|f| {
                #[allow(clippy::cast_precision_loss)]
                let progress = if f.size > 0 { f.done as f64 / f.size as f64 } else { 1.0 };
                // libtorrent's 4 is qBittorrent's 1 (normal).
                let priority = match f.priority {
                    0 => 0,
                    6 => 6,
                    7 => 7,
                    _ => 1,
                };
                json!({ "index": f.index, "name": f.path, "size": f.size, "progress": progress, "priority": priority })
            })
            .collect()
    }

    fn peers_of(&self, hash: &str) -> Value {
        let peers: Map<String, Value> = self
            .engine
            .peers(hash)
            .into_iter()
            .map(|p| {
                let key = format!("{}:{}", p.ip, p.port);
                let value = json!({
                    "ip": p.ip, "port": p.port, "client": p.client, "progress": p.progress,
                    "dl_speed": p.down, "up_speed": p.up, "flags": p.flags, "connection": "BT", "country_code": "",
                });
                (key, value)
            })
            .collect();
        json!({ "peers": peers })
    }

    fn preferences(&self) -> Value {
        json!({
            "current_network_interface": self.store.interface,
            "current_interface_address": "",
            "listen_port": self.store.listen_port,
            "random_port": false,
            "upnp": self.store.upnp,
            "lsd": self.store.lsd,
            "dht": self.store.dht,
            "save_path": self.store.save_path,
            "proxy_type": if self.store.proxy.is_empty() { "None" } else { "SOCKS5" },
            "proxy_ip": self.store.proxy.rsplit_once(':').map_or("", |(host, _)| host),
            "proxy_port": self.store.proxy.rsplit_once(':').and_then(|(_, port)| port.parse::<u16>().ok()).unwrap_or(0),
            "proxy_peer_connections": !self.store.proxy.is_empty(),
            "proxy_bittorrent": !self.store.proxy.is_empty(),
            "proxy_hostname_lookup": true,
            "rss_processing_enabled": false,
            "rss_auto_downloading_enabled": false,
        })
    }

    fn set_preferences(&mut self, preferences: &Value) {
        if let Some(interface) = preferences
            .get("current_network_interface")
            .and_then(Value::as_str)
        {
            self.store.interface = interface.to_owned();
        }
        if let Some(port) = preferences
            .get("listen_port")
            .and_then(Value::as_u64)
            .and_then(|p| u16::try_from(p).ok())
        {
            self.store.listen_port = port;
        }
        for (key, slot) in [
            ("upnp", &mut self.store.upnp),
            ("lsd", &mut self.store.lsd),
            ("dht", &mut self.store.dht),
        ] {
            if let Some(value) = preferences.get(key).and_then(Value::as_bool) {
                *slot = value;
            }
        }
        if let Some(kind) = preferences.get("proxy_type").and_then(Value::as_str) {
            if kind == "SOCKS5" {
                let host = preferences
                    .get("proxy_ip")
                    .and_then(Value::as_str)
                    .unwrap_or("127.0.0.1");
                let port = preferences
                    .get("proxy_port")
                    .and_then(Value::as_u64)
                    .unwrap_or(1080);
                self.store.proxy = format!("{host}:{port}");
            } else {
                self.store.proxy.clear();
            }
        }
        if let Some(path) = preferences.get("save_path").and_then(Value::as_str) {
            self.store.save_path = path.to_owned();
        }
        self.apply();
    }
}

/// libtorrent's settings from the store: bound to the interface when one
/// is set, for listening and for every outgoing connection.
fn settings(store: &Store, resume: &Path) -> Settings {
    let port = store.listen_port;
    let (listen, outgoing) = if store.interface.is_empty() {
        (format!("0.0.0.0:{port},[::]:{port}"), String::new())
    } else {
        (
            format!("{}:{port}", store.interface),
            store.interface.clone(),
        )
    };
    let (proxy_host, proxy_port) = match store.proxy.rsplit_once(':') {
        Some((host, port)) => (host.to_owned(), port.parse().unwrap_or(1080)),
        None => (String::new(), 0),
    };
    let (down, up) = if store.alt_speeds {
        (store.alt_down, store.alt_up)
    } else {
        (0, 0)
    };
    Settings {
        listen_interfaces: listen,
        outgoing_interfaces: outgoing,
        fingerprint: FINGERPRINT.to_owned(),
        user_agent: format!("Riptide/{VERSION} libtorrent/{}", Engine::version()),
        dht: store.dht,
        lsd: store.lsd && store.interface.is_empty(),
        upnp: store.upnp && store.interface.is_empty(),
        natpmp: store.upnp && store.interface.is_empty(),
        download_limit: down,
        upload_limit: up,
        state_dir: resume.display().to_string(),
        proxy_host,
        proxy_port,
    }
}

/// qBittorrent's word for what a torrent is doing.
fn state(s: &Status) -> &'static str {
    let done = s.progress >= 1.0;
    if !s.error.is_empty() {
        return "error";
    }
    if s.paused {
        return if done {
            "stoppedUP"
        } else {
            "stoppedDL"
        };
    }
    match s.state {
        1 | 7 => {
            if done {
                "checkingUP"
            } else {
                "checkingDL"
            }
        },
        2 => "metaDL",
        4 | 5 => {
            if s.upload_rate > 0 {
                "uploading"
            } else {
                "stalledUP"
            }
        },
        _ => {
            if s.download_rate > 0 {
                "downloading"
            } else {
                "stalledDL"
            }
        },
    }
}

fn global_ratio(statuses: &[Status]) -> String {
    let up: i64 = statuses.iter().map(|s| s.all_time_upload).sum();
    let down: i64 = statuses.iter().map(|s| s.all_time_download).sum();
    if down == 0 {
        return "0.00".to_owned();
    }
    #[allow(clippy::cast_precision_loss)]
    let ratio = up as f64 / down as f64;
    format!("{ratio:.2}")
}

/// The network interfaces and their addresses, as qBittorrent lists them.
fn interfaces() -> Vec<(String, Vec<String>)> {
    let Ok(networks) = sysinfo::Networks::new_with_refreshed_list() else {
        return Vec::new();
    };
    let mut list: Vec<(String, Vec<String>)> = (&networks)
        .into_iter()
        .map(|(name, data)| {
            let addresses = data
                .ip_networks()
                .iter()
                .map(|network| match network.addr {
                    IpAddr::V4(v4) => v4.to_string(),
                    IpAddr::V6(v6) => v6.to_string(),
                })
                .collect();
            (name.to_string_lossy().into_owned(), addresses)
        })
        .collect();
    list.sort();
    list
}

/// Free space on the disk holding `path` (or the nearest folder above it
/// that exists).
fn free_space(path: &Path) -> i64 {
    let Ok(disks) = sysinfo::Disks::new_with_refreshed_list() else {
        return 0;
    };
    let mut target = path.to_path_buf();
    while !target.exists() {
        if !target.pop() {
            break;
        }
    }
    (&disks)
        .into_iter()
        .filter(|disk| target.starts_with(disk.mount_point()))
        .max_by_key(|disk| disk.mount_point().as_os_str().len())
        .map_or(0, |disk| {
            i64::try_from(disk.available_space()).unwrap_or(i64::MAX)
        })
}

/// Whether a category name stays a folder under the default one: not
/// absolute, and no `..` (`tv/hd` is a subcategory, as in qBittorrent).
pub(crate) fn category_name_ok(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with(['/', '\\'])
        && !name.contains(['\\', '\0', ':'])
        && name
            .split('/')
            .all(|part| !part.is_empty() && part != "." && part != "..")
}

impl Native {
    /// A .torrent from a URL, only by a route the VPN carries: the request
    /// leaves by the default route, so with the session bound to a VPN
    /// interface that must be the default route too (a full tunnel), and
    /// behind a SOCKS5 proxy it is refused (the tracker's site would see
    /// this computer's own address).
    fn download(&self, url: &str) -> Result<Vec<u8>, String> {
        let refused = "Riptide fetches .torrent links only when the VPN carries all traffic: add the file or a magnet link instead";
        if !self.store.proxy.is_empty() {
            return Err(refused.to_owned());
        }
        if !self.store.interface.is_empty()
            && crate::vpn::default_route().as_deref() != Some(self.store.interface.as_str())
        {
            return Err(refused.to_owned());
        }
        download(url)
    }
}

/// A .torrent from a URL, by the default route.
fn download(url: &str) -> Result<Vec<u8>, String> {
    let agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(20)))
        .build()
        .new_agent();
    // The address carries a passkey: say only its masked form.
    let shown = crate::format::mask_tracker(url);
    let mut response = agent.get(url).call().map_err(|e| format!("{shown}: {e}"))?;
    response
        .body_mut()
        .with_config()
        .limit(16 * 1024 * 1024)
        .read_to_vec()
        .map_err(|e| format!("{shown}: {e}"))
}
