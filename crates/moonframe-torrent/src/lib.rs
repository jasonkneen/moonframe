//! The `torrent` native provider: Riptide's torrents. For now its engine is
//! a qBittorrent the user already runs, read over qBittorrent's Web API, so
//! Riptide works on every private tracker that lists qBittorrent; a native
//! engine comes later behind the same data (plans/riptide.md).
//!
//! Settings (provider.toml `[settings]`), each overridden by an environment
//! variable: `url` (`RIPTIDE_QBITTORRENT_URL`, default
//! `http://localhost:8080`), `username` (`RIPTIDE_QBITTORRENT_USERNAME`),
//! `password` (`RIPTIDE_QBITTORRENT_PASSWORD`). With no user name it asks
//! without signing in, which qBittorrent allows from localhost or a
//! whitelisted subnet when told to.
//!
//! Publishes `app.torrent`:
//!
//! - `engine`: `{ kind = "qbittorrent", name, version, url, connected,
//!   error? }`
//! - `status`: `{ down, up, free, dht, connection, alt_speeds, peers, ratio }`,
//!   speeds and sizes as text
//! - `filters`: `{ status, categories, tags, trackers }`, each a list of `{
//!   id, label, count }` (status also `icon`; trackers also `private` and
//!   `errors`, grouped by host). An empty `id` is "Uncategorized",
//!   "Untagged" or "Trackerless".
//! - `choice`: `{ filter = { kind, id }, query, sort, descending, selected,
//!   tab }`
//! - `rows`: the torrents the filter and search let through, sorted: `{ id,
//!   name, size, progress (0-1), percent, status, icon, tone, tracker, seeds,
//!   peers, down, up, ratio, eta, category, tags, private }`
//! - `total`: how many torrents there are in all
//! - `selected`: the chosen torrent, or nil: `{ id, name, general = { {
//!   label, value } }, trackers, files, peers }` (only the open tab's list
//!   is fetched; tracker addresses have their passkeys hidden)
//!
//! - `notices`: what the last actions came to, newest last, each `{ id,
//!   level (success, error), title, body }`; each goes after a few seconds
//!
//! Any mod may send what only changes the view (`filter`, `query`, `sort`,
//! `select`, `page`, `tab`, `dismiss`, `reconnect`); everything else (adding,
//! removing, creating, reading .torrent files, moving from qBittorrent, the
//! VPN guard's settings) only the mods named in provider.toml's `writers`.
//! While the VPN guard's kill switch holds torrents stopped, what is added
//! stays stopped and nothing starts.
//!
//! Messages, one key each: `filter = { kind = "status" | "category" | "tag"
//! | "tracker", id }`; `query = "words"`; `sort = column` (again: the other
//! way); `select = hash` (the same again, or nil: none); `tab = "general" |
//! "trackers" | "peers" | "files"`; `reconnect = true`; `dismiss = id` (a
//! notice).
//!
//! Actions, on the torrents named (a hash or a list) or else the selected
//! one: `start`, `stop`, `reannounce`, `recheck`; `remove = { hashes?,
//! files = bool }`; `set_category = { hashes?, category }`; `tags = {
//! hashes?, add, remove }`; `file_priority = { hash?, id (or ids), priority
//! (0 skip, 1 normal, 6 high, 7 maximum) }`; `alt_speeds = true` (switch
//! the alternative speed limits); `add = { links (magnets and URLs, one a
//! line), files (paths of .torrent files), category, tags, stopped,
//! skip_check, sequential, save_path, cross_seed }` (a cross-seed is checked
//! where its files are, stopped once checked, and started only when every
//! piece is there).

// keep-sorted start
mod actions;
mod creator;
mod format;
mod metainfo;
#[cfg(feature = "native")]
mod migrate;
mod model;
#[cfg(feature = "native")]
mod native;
mod qbit;
mod rss;
mod sync;
mod tools;
mod view;
mod vpn;
#[cfg(feature = "native")]
mod webapi;
// keep-sorted end

use {
    moonframe_core::Data,
    moonframe_providers::{Handle, Mods, Native, to_json},
    qbit::{Account, Client, Failure},
    serde_json::{Value, json},
    std::{
        env,
        time::{Duration, Instant, SystemTime, UNIX_EPOCH},
    },
    sync::Maindata,
    view::Choice,
};

/// How long to wait before asking an unreachable qBittorrent again.
const RETRY: Duration = Duration::from_secs(5);
/// How often the open detail tab is fetched again.
const DETAILS: Duration = Duration::from_secs(2);
/// How long a notice shows.
const NOTICE: Duration = Duration::from_secs(6);
/// The messages any mod may send: they change only what is shown.
const VIEW_ONLY: &[&str] = &[
    "dismiss",
    "filter",
    "page",
    "query",
    "reconnect",
    "select",
    "sort",
    "tab",
];

pub fn native() -> Box<dyn Native> {
    Box::new(Provider::default())
}

#[derive(Default)]
struct Provider {
    client: Option<Client>,
    data: Maindata,
    choice: Choice,
    version: String,
    api: actions::Api,
    notices: Vec<Notice>,
    next_notice: u64,
    connected: bool,
    error: Option<String>,
    /// When the last failed attempt was, to wait before the next.
    failed: Option<Instant>,
    /// The open tab's list for the selected torrent, and when it came.
    details: Option<(String, String, Value)>,
    fetched: Option<Instant>,
    /// What was published last.
    last: Option<String>,
    guard: Option<vpn::Guard>,
    /// What the last .torrent files looked into hold.
    inspected: Value,
    /// The torrent being created, and the category to seed it under once
    /// done (None: only write the file).
    creating: Option<creator::Job>,
    seed_created: Option<String>,
    /// qBittorrent's feeds and rules, read while the RSS page shows.
    rss: Value,
    rss_at: Option<Instant>,
    /// provider.toml's settings, for the qBittorrent a move comes from.
    settings: Value,
    /// The mods that may change torrents and settings (`[settings]
    /// writers`).
    writers: Mods,
    /// Cross-seeds being checked, and when each was added: started once
    /// every piece is there.
    cross_seeds: Vec<(String, Instant)>,
    /// qBittorrent's Web API, served by the native engine for *arr apps.
    #[cfg(feature = "native")]
    web_api: Option<(webapi::Server, webapi::Gate)>,
}

impl Provider {
    fn connect(&mut self) -> Result<(), Failure> {
        let Some(client) = &mut self.client else {
            return Ok(());
        };
        if !client.is_open() {
            client.login()?;
        }
        let version = client.get_text("app/version")?;
        self.version = version.trim().to_owned();
        self.api = actions::Api::parse(&client.get_text("app/webapiVersion")?);
        self.data = Maindata::default();
        Ok(())
    }

    /// Ask qBittorrent what changed, and the open tab's list when due.
    fn refresh(&mut self) {
        if self.failed.is_some_and(|at| at.elapsed() < RETRY) {
            return;
        }
        let result = (|| {
            if !self.connected {
                self.connect()?;
                self.connected = true;
            }
            let Some(client) = &mut self.client else {
                return Ok(());
            };
            let answer = client.get_json(&format!("sync/maindata?rid={}", self.data.rid))?;
            self.data.apply(&answer);
            self.fetch_details()
        })();
        match result {
            Ok(()) => {
                self.error = None;
                self.failed = None;
            },
            Err(failure) => {
                tracing::debug!("torrent: {failure}");
                self.connected = false;
                self.error = Some(failure.to_string());
                self.failed = Some(Instant::now());
            },
        }
    }

    fn fetch_details(&mut self) -> Result<(), Failure> {
        let Some(hash) = self.choice.selected.clone() else {
            self.details = None;
            return Ok(());
        };
        if !self.data.torrents.contains_key(&hash) {
            self.choice.selected = None;
            self.details = None;
            return Ok(());
        }
        let tab = self.choice.tab.clone();
        let fresh = self
            .details
            .as_ref()
            .is_some_and(|(h, t, _)| h == &hash && t == &tab)
            && self.fetched.is_some_and(|at| at.elapsed() < DETAILS);
        if fresh || tab == "general" {
            return Ok(());
        }
        let Some(client) = &mut self.client else {
            return Ok(());
        };
        let path = match tab.as_str() {
            "trackers" => format!("torrents/trackers?hash={hash}"),
            "files" => format!("torrents/files?hash={hash}"),
            "peers" => format!("sync/torrentPeers?hash={hash}&rid=0"),
            _ => return Ok(()),
        };
        let answer = client.get_json(&path)?;
        let rows = match tab.as_str() {
            "trackers" => view::tracker_rows(&answer, now()),
            "files" => view::file_rows(&answer),
            _ => view::peer_rows(&answer),
        };
        self.details = Some((hash, tab, rows));
        self.fetched = Some(Instant::now());
        Ok(())
    }

    fn published(&self) -> Value {
        let all = view::torrents(&self.data);
        let mut shown: Vec<_> = all
            .iter()
            .filter(|t| view::shown(&self.data, &self.choice, t))
            .collect();
        view::sort(&mut shown, &self.choice.sort, self.choice.descending);
        let rows: Vec<Value> = shown.iter().map(|t| view::row(t)).collect();
        let selected = self
            .choice
            .selected
            .as_ref()
            .and_then(|hash| all.iter().find(|t| &t.hash == hash))
            .map(|torrent| {
                let mut out = json!({
                    "id": torrent.hash,
                    "name": torrent.name,
                    "general": view::general(torrent, now()),
                    "private": torrent.private == Some(true),
                    "ratio": format::ratio(torrent.ratio),
                    "seeded": format::duration(torrent.seeding_time),
                    "hit_and_run": view::hit_and_run(torrent),
                    "stopped": torrent.activity() == model::Activity::Stopped,
                    "category": torrent.category,
                    "tags": torrent.tags,
                });
                if let Some((hash, tab, rows)) = &self.details
                    && hash == &torrent.hash
                {
                    out[tab.as_str()] = rows.clone();
                }
                out
            });
        let name = self.client.as_ref().map_or("qBittorrent", Client::name);
        let url = self
            .client
            .as_ref()
            .map(|c| c.url().to_owned())
            .unwrap_or_default();
        json!({
            "engine": {
                "kind": if name == "qBittorrent" { "qbittorrent" } else { "native" },
                "name": name,
                "version": self.version,
                "url": url,
                "connected": self.connected,
                "error": self.error,
            },
            "status": view::status(&self.data.server),
            "filters": view::filters(&self.data, &all),
            "choice": {
                "filter": { "kind": self.choice.filter_kind, "id": self.choice.filter_id },
                "query": self.choice.query,
                "sort": self.choice.sort,
                "descending": self.choice.descending,
                "selected": self.choice.selected,
                "tab": self.choice.tab,
                "page": self.choice.page,
            },
            "rows": rows,
            "total": all.len(),
            "selected": selected,
            "notices": self.notices.iter().map(Notice::json).collect::<Vec<_>>(),
            "vpn": self.guard.as_ref().map(vpn::Guard::json),
            "inspected": self.inspected,
            "creating": self.creating.as_ref().map(tools::job_json),
            "rss": self.rss,
            "trackers": if self.choice.page == "trackers" { view::tracker_page(&self.data, &all) } else { Value::Null },
        })
    }

    fn publish(&mut self, host: &Handle) {
        let value = self.published();
        let line = value.to_string();
        if self.last.as_ref() != Some(&line) {
            host.publish_json(&value);
            self.last = Some(line);
        }
    }

    /// Take a message from a mod. Returns whether the open tab must be
    /// fetched again at once.
    fn receive_json(&mut self, message: &Value) -> bool {
        let Some(message) = message.as_object() else {
            return false;
        };
        let text = |value: &Value| value.as_str().unwrap_or("").to_owned();
        if let Some(filter) = message.get("filter").and_then(Value::as_object) {
            self.choice.filter_kind = filter
                .get("kind")
                .map(text)
                .unwrap_or_else(|| "status".to_owned());
            self.choice.filter_id = filter.get("id").map(text).unwrap_or_default();
        }
        if let Some(query) = message.get("query") {
            self.choice.query = text(query);
        }
        if let Some(key) = message.get("sort").and_then(Value::as_str) {
            if self.choice.sort == key {
                self.choice.descending = !self.choice.descending;
            } else {
                self.choice.sort = key.to_owned();
                // Numbers read best biggest first; names from A.
                self.choice.descending = !matches!(key, "name" | "status" | "tracker" | "eta");
            }
        }
        let mut fetch = false;
        if let Some(select) = message.get("select") {
            let hash = select.as_str().map(str::to_owned);
            self.choice.selected = if hash == self.choice.selected {
                None
            } else {
                hash
            };
            fetch = true;
        }
        if let Some(page) = message.get("page").and_then(Value::as_str) {
            self.choice.page = page.to_owned();
            self.rss_at = None;
        }
        if let Some(tab) = message.get("tab").and_then(Value::as_str) {
            self.choice.tab = tab.to_owned();
            fetch = true;
        }
        if let Some(id) = message.get("dismiss").and_then(Value::as_u64) {
            self.notices.retain(|notice| notice.id != id);
        }
        if message.contains_key("reconnect") {
            self.connected = false;
            self.failed = None;
            fetch = true;
        }
        fetch
    }
}

impl Native for Provider {
    fn start(&mut self, host: &Handle) -> Result<(), String> {
        let settings = to_json(host.settings());
        self.writers = Mods::from_settings(host.settings(), "writers");
        let client = engine(&settings)?;
        #[cfg(feature = "native")]
        if matches!(client, Client::Native(_)) {
            self.serve_api(&settings);
        }
        self.settings = settings;
        self.guard = Some(vpn::Guard::new(vpn::file(), client.url()));
        self.client = Some(client);
        self.refresh();
        self.publish(host);
        Ok(())
    }

    fn tick(&mut self, host: &Handle) {
        self.notices.retain(|notice| notice.at.elapsed() < NOTICE);
        self.refresh();
        self.guard_tick();
        self.seed_when_created();
        self.finish_cross_seeds();
        self.read_rss();
        #[cfg(feature = "native")]
        self.answer_api();
        self.publish(host);
    }

    fn receive(&mut self, host: &Handle, from: &str, message: Data) {
        let message = to_json(&message);
        if !view_only(&message) && !self.writers.allows(from) {
            tracing::warn!("torrent: {from} is not among the provider's writers");
            return;
        }
        if self.receive_tool(&message) {
            self.publish(host);
            return;
        }
        if let Some(guard) = &mut self.guard {
            match guard.receive(&message) {
                Ok(true) => {
                    self.guard_tick();
                    self.publish(host);
                    return;
                },
                Ok(false) => {},
                Err(problem) => {
                    self.notify(
                        "error",
                        "Could not save the VPN settings".to_owned(),
                        problem,
                    );
                    self.publish(host);
                    return;
                },
            }
        }
        if let Some(action) = actions::parse(&message, self.choice.selected.as_deref()) {
            self.act(&action);
            // What it changed shows at the next sync; ask for it now.
            self.refresh();
            self.publish(host);
            return;
        }
        if self.receive_json(&message) {
            self.fetched = None;
            if self.connected {
                if let Err(failure) = self.fetch_details() {
                    self.error = Some(failure.to_string());
                }
            } else {
                self.refresh();
            }
        }
        self.publish(host);
    }
}

/// What an action came to, shown for a few seconds.
struct Notice {
    id: u64,
    level: &'static str,
    title: String,
    body: String,
    at: Instant,
}

impl Notice {
    fn json(&self) -> Value {
        json!({ "id": self.id, "level": self.level, "title": self.title, "body": self.body })
    }
}

#[cfg(feature = "native")]
impl Provider {
    /// Serve qBittorrent's Web API on `api_port` (or `RIPTIDE_API_PORT`),
    /// loopback only, with `api_password` (or `RIPTIDE_API_PASSWORD`).
    fn serve_api(&mut self, settings: &Value) {
        let port = env::var("RIPTIDE_API_PORT")
            .ok()
            .and_then(|p| p.parse::<u16>().ok())
            .or_else(|| {
                settings
                    .get("api_port")
                    .and_then(Value::as_u64)
                    .and_then(|p| u16::try_from(p).ok())
            });
        let Some(port) = port else {
            return;
        };
        let password = env::var("RIPTIDE_API_PASSWORD")
            .ok()
            .or_else(|| {
                settings
                    .get("api_password")
                    .and_then(Value::as_str)
                    .map(str::to_owned)
            })
            .filter(|p| !p.is_empty());
        // Any web page can reach a loopback port: never serve without one.
        let Some(password) = password else {
            self.notify(
                "error",
                "The Web API did not start".to_owned(),
                "Set RIPTIDE_API_PASSWORD (or api_password) first".to_owned(),
            );
            return;
        };
        // Sign-ins shut for minutes after a few wrong guesses, not hours (a
        // lockout shuts them for every app): only a long password makes
        // guessing hopeless at that pace.
        if password.chars().count() < webapi::PASSWORD_LENGTH {
            self.notify(
                "error",
                "The Web API did not start".to_owned(),
                format!(
                    "Its password must be at least {} characters",
                    webapi::PASSWORD_LENGTH
                ),
            );
            return;
        }
        match webapi::serve(port) {
            Ok(server) => {
                let port = server.port;
                self.web_api = Some((server, webapi::Gate::new(password, port)));
            },
            Err(problem) => self.notify("error", "The Web API did not start".to_owned(), problem),
        }
    }

    /// Answer what Sonarr, Radarr and the like asked since the last tick.
    fn answer_api(&mut self) {
        let holds = self.guard.as_ref().is_some_and(vpn::Guard::holds);
        let (Some((server, gate)), Some(client)) = (&mut self.web_api, &mut self.client) else {
            return;
        };
        while let Ok(call) = server.calls.try_recv() {
            let answer = webapi::answer(client, gate, &call, holds);
            let _ = call.reply.send(answer);
        }
    }
}

impl Provider {
    /// The tools' messages: `inspect = { paths }`, `create = { ... }`,
    /// `cancel_create = true`, `forget_created = true`. Returns whether it
    /// was one.
    fn receive_tool(&mut self, message: &Value) -> bool {
        #[cfg(feature = "native")]
        if let Some(from) = message.get("import_qbittorrent") {
            // Where qBittorrent is: the message's, else provider.toml's.
            let account = account(if from.get("url").is_some() {
                from
            } else {
                &self.settings
            });
            let stop_there = from.get("stop").and_then(Value::as_bool).unwrap_or(true);
            let result = match &mut self.client {
                Some(client @ Client::Native(_)) => {
                    migrate::from_qbittorrent(account, client, stop_there)
                },
                _ => Err(Failure::Body(
                    "switch to Riptide's own engine first".to_owned(),
                )),
            };
            match result {
                Ok(report) => self.notify(
                    "success",
                    "Moved from qBittorrent".to_owned(),
                    report.sentence(),
                ),
                Err(failure) => self.notify(
                    "error",
                    "The move from qBittorrent failed".to_owned(),
                    failure.to_string(),
                ),
            }
            return true;
        }
        if let Some(download) = message.get("rss_download") {
            let text = |key: &str| download.get(key).and_then(Value::as_str).unwrap_or("");
            let url = match &mut self.client {
                Some(client) => rss::article_url(client, text("feed"), text("id")),
                None => Err(Failure::Network("not connected".to_owned())),
            };
            match url {
                Ok(url) => self.act(&actions::Action::Add(actions::Add {
                    links: vec![url],
                    ..actions::Add::default()
                })),
                Err(failure) => self.notify(
                    "error",
                    "RSS: that didn't work".to_owned(),
                    failure.to_string(),
                ),
            }
            return true;
        }
        if let Some(client) = &mut self.client
            && let Some(result) = rss::act(client, message)
        {
            match result {
                Ok(done) if done.is_empty() => {},
                Ok(done) => self.notify("success", done, String::new()),
                Err(failure) => self.notify(
                    "error",
                    "RSS: that didn't work".to_owned(),
                    failure.to_string(),
                ),
            }
            self.rss_at = None;
            self.read_rss();
            return true;
        }
        if let Some(paths) = message.get("inspect") {
            let paths: Vec<String> = paths
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|p| p.as_str().map(str::to_owned))
                .collect();
            self.inspected = tools::inspect(&paths, &self.data);
            return true;
        }
        if let Some(create) = message.get("create") {
            match tools::request(create) {
                Ok(request) => {
                    if let Some(job) = &self.creating {
                        job.cancel();
                    }
                    self.seed_created = create
                        .get("seed")
                        .and_then(Value::as_bool)
                        .unwrap_or(false)
                        .then(|| {
                            create
                                .get("category")
                                .and_then(Value::as_str)
                                .unwrap_or("")
                                .to_owned()
                        });
                    self.creating = Some(tools::start(request));
                },
                Err(problem) => {
                    self.notify("error", "Can't create that torrent".to_owned(), problem)
                },
            }
            return true;
        }
        if message.get("cancel_create").is_some() {
            if let Some(job) = self.creating.take() {
                job.cancel();
            }
            self.seed_created = None;
            return true;
        }
        if message.get("forget_created").is_some() {
            self.creating = None;
            return true;
        }
        false
    }

    /// Read qBittorrent's feeds and rules while the RSS page shows, every
    /// few seconds.
    fn read_rss(&mut self) {
        if self.choice.page != "rss"
            || !self.connected
            || self
                .rss_at
                .is_some_and(|at| at.elapsed() < Duration::from_secs(5))
        {
            return;
        }
        self.rss_at = Some(Instant::now());
        if let Some(client) = &mut self.client {
            match rss::read(client) {
                Ok(value) => self.rss = value,
                Err(failure) => self.rss = json!({ "error": failure.to_string() }),
            }
        }
    }

    /// Once a created torrent is written, add it to seed from where its
    /// content already is, when that was asked.
    fn seed_when_created(&mut self) {
        let Some(job) = &self.creating else {
            return;
        };
        let progress = job.progress();
        if !progress.finished || self.seed_created.is_none() {
            return;
        }
        let category = self.seed_created.take().unwrap_or_default();
        if progress.error.is_some() {
            return;
        }
        let add = actions::Add {
            files: vec![job.request.output.display().to_string()],
            category,
            skip_check: true,
            save_path: tools::seed_folder(&job.request),
            ..actions::Add::default()
        };
        self.act(&actions::Action::Add(add));
    }

    /// Start the cross-seeds whose check found every piece; say which
    /// found other files (they stay stopped).
    fn finish_cross_seeds(&mut self) {
        if self.cross_seeds.is_empty() || !self.connected {
            return;
        }
        let holds = self.guard.as_ref().is_some_and(vpn::Guard::holds);
        let mut start = Vec::new();
        let mut notices = Vec::new();
        let data = &self.data;
        self.cross_seeds
            .retain(|(hash, since)| match tools::checked(data, hash, *since) {
                tools::Checked::Waiting => true,
                tools::Checked::Matched(_) if holds => true,
                tools::Checked::Matched(name) => {
                    start.push(hash.clone());
                    notices.push((
                        "success",
                        format!("Cross-seeding {name}"),
                        "Every piece is there".to_owned(),
                    ));
                    false
                },
                tools::Checked::Differs(name) => {
                    notices.push((
                        "error",
                        format!("{name} was not cross-seeded"),
                        "Its files differ from the ones there: it stays stopped".to_owned(),
                    ));
                    false
                },
                tools::Checked::Gone => false,
            });
        if !start.is_empty()
            && let Some(client) = &mut self.client
            && let Err(failure) = actions::run(client, self.api, &actions::Action::Start(start))
        {
            notices.push((
                "error",
                "A cross-seed did not start".to_owned(),
                failure.to_string(),
            ));
        }
        for (level, title, body) in notices {
            self.notify(level, title, body);
        }
    }

    /// Let the VPN guard watch, bind, stop or start, and tell what it did.
    fn guard_tick(&mut self) {
        if !self.connected {
            return;
        }
        let (Some(guard), Some(client)) = (&mut self.guard, &mut self.client) else {
            return;
        };
        if let Some((level, title, body)) = guard.tick(client, &self.data, self.api) {
            self.notify(level, title, body);
        }
    }

    fn notify(&mut self, level: &'static str, title: String, body: String) {
        self.next_notice += 1;
        self.notices.push(Notice {
            id: self.next_notice,
            level,
            title,
            body,
            at: Instant::now(),
        });
        let excess = self.notices.len().saturating_sub(3);
        self.notices.drain(..excess);
    }

    /// Run an action against qBittorrent and say how it went.
    fn act(&mut self, action: &actions::Action) {
        // The kill switch holds: what is added stays stopped, nothing starts.
        let holds = self.guard.as_ref().is_some_and(vpn::Guard::holds);
        let held;
        let action = match action {
            actions::Action::Start(_) if holds => {
                self.notify(
                    "error",
                    "The VPN is down".to_owned(),
                    "Torrents stay stopped until it is back".to_owned(),
                );
                return;
            },
            actions::Action::Add(add) if holds && (!add.stopped || add.cross_seed) => {
                held = actions::Action::Add(actions::Add {
                    stopped: true,
                    cross_seed: false,
                    ..add.clone()
                });
                &held
            },
            _ => action,
        };
        let result = match &mut self.client {
            Some(client) if self.connected => actions::run(client, self.api, action),
            _ => Err(Failure::Network("not connected".to_owned())),
        };
        if let (Ok(_), actions::Action::Add(add)) = (&result, action)
            && add.cross_seed
        {
            let now = Instant::now();
            self.cross_seeds.extend(
                tools::hashes(&add.files)
                    .into_iter()
                    .map(|hash| (hash, now)),
            );
        }
        let (level, title, body) = match result {
            Ok(done) => ("success", done, self.subject(action)),
            Err(failure) => ("error", "That didn't work".to_owned(), failure.to_string()),
        };
        if let actions::Action::Remove { hashes, .. } = action
            && level == "success"
            && self
                .choice
                .selected
                .as_ref()
                .is_some_and(|hash| hashes.contains(hash))
        {
            self.choice.selected = None;
        }
        self.notify(level, title, body);
    }

    /// The torrent an action was about, by name, for its notice.
    fn subject(&self, action: &actions::Action) -> String {
        let hashes = match action {
            actions::Action::Start(h)
            | actions::Action::Stop(h)
            | actions::Action::Reannounce(h)
            | actions::Action::Recheck(h)
            | actions::Action::Remove { hashes: h, .. }
            | actions::Action::Category { hashes: h, .. }
            | actions::Action::Tags { hashes: h, .. } => h.clone(),
            actions::Action::FilePriority { hash, .. } => vec![hash.clone()],
            actions::Action::Add(add) => return add.category.clone(),
            actions::Action::ToggleAltSpeeds => return String::new(),
        };
        let names: Vec<String> = hashes
            .iter()
            .filter_map(|hash| self.data.torrents.get(hash))
            .filter_map(|fields| {
                fields
                    .get("name")
                    .and_then(Value::as_str)
                    .map(str::to_owned)
            })
            .collect();
        match names.as_slice() {
            [] => String::new(),
            [one] => one.clone(),
            [first, rest @ ..] => format!("{first} and {} more", rest.len()),
        }
    }
}

/// Whether a message only changes what is shown.
fn view_only(message: &Value) -> bool {
    message
        .as_object()
        .is_some_and(|keys| keys.keys().all(|key| VIEW_ONLY.contains(&key.as_str())))
}

/// The engine the settings choose: `engine = "native"` (or
/// `RIPTIDE_ENGINE=native`) for Riptide's own, else the qBittorrent at
/// `url`.
fn engine(settings: &Value) -> Result<Client, String> {
    let choice = env::var("RIPTIDE_ENGINE")
        .ok()
        .or_else(|| {
            settings
                .get("engine")
                .and_then(Value::as_str)
                .map(str::to_owned)
        })
        .unwrap_or_default();
    if choice == "native" {
        #[cfg(feature = "native")]
        {
            let folder = vpn::file().with_file_name("native");
            return native::Native::start(&folder).map(|native| Client::Native(Box::new(native)));
        }
        #[cfg(not(feature = "native"))]
        return Err(
            "this build has no native engine: build with the `torrent-native` feature".to_owned(),
        );
    }
    Ok(Client::new(account(settings)))
}

/// The account from the settings, each overridden by its environment
/// variable.
fn account(settings: &Value) -> Account {
    let pick = |key: &str, variable: &str, default: &str| {
        env::var(variable)
            .ok()
            .filter(|value| !value.is_empty())
            .or_else(|| settings.get(key).and_then(Value::as_str).map(str::to_owned))
            .unwrap_or_else(|| default.to_owned())
    };
    let url = pick("url", "RIPTIDE_QBITTORRENT_URL", "http://localhost:8080");
    Account {
        url: url.trim_end_matches('/').to_owned(),
        username: pick("username", "RIPTIDE_QBITTORRENT_USERNAME", ""),
        password: pick("password", "RIPTIDE_QBITTORRENT_PASSWORD", ""),
    }
}

fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|elapsed| i64::try_from(elapsed.as_secs()).ok())
        .unwrap_or(0)
}

#[cfg(all(test, feature = "native"))]
mod native_tests;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod tools_tests;
