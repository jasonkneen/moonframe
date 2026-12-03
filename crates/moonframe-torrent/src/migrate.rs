//! Moving from qBittorrent to Riptide's own engine without downloading a
//! byte again: every torrent's .torrent (qBittorrent's `torrents/export`),
//! added where its files already are with the check skipped, under the
//! same category and tags, stopped if it was. qBittorrent's copy can then
//! be stopped, so one client, not two, announces for each torrent.

use {
    crate::{
        actions::Api,
        qbit::{Account, Client, Failure, Remote},
    },
    serde_json::Value,
};

/// How a move went.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Report {
    pub moved: usize,
    pub already: usize,
    /// Magnets still fetching their metadata: nothing to export yet.
    pub waiting: usize,
    pub failed: Vec<String>,
}

impl Report {
    pub(crate) fn sentence(&self) -> String {
        let mut words = format!("{} moved", self.moved);
        if self.already > 0 {
            words.push_str(&format!(", {} already here", self.already));
        }
        if self.waiting > 0 {
            words.push_str(&format!(
                ", {} still fetching metadata (move them later)",
                self.waiting
            ));
        }
        if !self.failed.is_empty() {
            words.push_str(&format!(
                ", {} failed ({})",
                self.failed.len(),
                self.failed.join("; ")
            ));
        }
        words
    }
}

/// Move every torrent of the qBittorrent at `account` into `native`;
/// `stop_there` stops each in qBittorrent once it is here.
pub(crate) fn from_qbittorrent(
    account: Account,
    native: &mut Client,
    stop_there: bool,
) -> Result<Report, Failure> {
    let mut remote = Remote::new(account);
    if !remote.is_open() {
        remote.login()?;
    }
    // Categories first, with their folders.
    let categories = remote.get_json("torrents/categories")?;
    for (name, category) in categories.as_object().into_iter().flatten() {
        let path = category
            .get("savePath")
            .and_then(Value::as_str)
            .unwrap_or("");
        native.post_form("torrents/createCategory", &[
            ("category", name),
            ("savePath", path),
        ])?;
    }
    let here = native.get_json("sync/maindata?rid=0")?;
    let torrents = remote.get_json("torrents/info")?;
    let mut report = Report::default();
    for torrent in torrents.as_array().into_iter().flatten() {
        let text = |key: &str| {
            torrent
                .get(key)
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned()
        };
        let hash = text("hash");
        let name = text("name");
        if here.pointer(&format!("/torrents/{hash}")).is_some() {
            report.already += 1;
            continue;
        }
        // A magnet without metadata has no .torrent to export yet.
        if torrent.get("has_metadata").and_then(Value::as_bool) == Some(false) {
            report.waiting += 1;
            continue;
        }
        let bytes = match remote.get_bytes(&format!("torrents/export?hash={hash}")) {
            Ok(bytes) => bytes,
            Err(failure) => {
                report.failed.push(format!("{name}: {failure}"));
                continue;
            },
        };
        let state = text("state");
        let stopped = state.starts_with("stopped") || state.starts_with("paused");
        let done = torrent
            .get("progress")
            .and_then(Value::as_f64)
            .unwrap_or(0.0)
            >= 1.0;
        let save_path = text("save_path");
        let category = text("category");
        let tags = text("tags");
        let flag = |on: bool| {
            if on {
                "true"
            } else {
                "false"
            }
        };
        let fields = [
            ("savepath", save_path.as_str()),
            ("category", category.as_str()),
            ("tags", tags.as_str()),
            ("stopped", flag(stopped)),
            // Finished ones seed at once; the rest are checked against
            // what is on disk.
            ("skip_checking", flag(done)),
        ];
        match native.post_multipart("torrents/add", &fields, &[(
            "torrents",
            "export.torrent",
            bytes.as_slice(),
        )]) {
            Ok(_) => {
                report.moved += 1;
                if stop_there {
                    let path = if remote
                        .get_text("app/webapiVersion")
                        .is_ok_and(|v| Api::parse(&v).stop_start())
                    {
                        "torrents/stop"
                    } else {
                        "torrents/pause"
                    };
                    let _ = remote.post_form(path, &[("hashes", &hash)]);
                }
            },
            Err(failure) => report.failed.push(format!("{name}: {failure}")),
        }
    }
    Ok(report)
}
