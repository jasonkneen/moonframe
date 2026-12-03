//! Moving from qBittorrent to Riptide's own engine without downloading a
//! byte again: every torrent's .torrent (qBittorrent's `torrents/export`),
//! added where its files already are with the check skipped, under the
//! same category, tags and file priorities, stopped if it was.
//! qBittorrent's copy can then be stopped, so one client, not two,
//! announces for each torrent; a stop that fails is reported, and moving
//! again stops it then.

use {
    crate::{
        actions::Api,
        qbit::{Account, Client, Failure, Remote},
    },
    serde_json::Value,
    std::collections::BTreeMap,
};

/// How a move went.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Report {
    pub moved: usize,
    pub already: usize,
    /// Magnets still fetching their metadata: nothing to export yet.
    pub waiting: usize,
    pub failed: Vec<String>,
    /// Here, but still running in qBittorrent: its stop failed.
    pub not_stopped: Vec<String>,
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
        if !self.not_stopped.is_empty() {
            words.push_str(&format!(
                ", {} still running in qBittorrent ({}): move again to stop them",
                self.not_stopped.len(),
                self.not_stopped.join("; ")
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
    let stop_path = if remote
        .get_text("app/webapiVersion")
        .is_ok_and(|v| Api::parse(&v).stop_start())
    {
        "torrents/stop"
    } else {
        "torrents/pause"
    };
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
        let state = text("state");
        let stopped = state.starts_with("stopped") || state.starts_with("paused");
        let running_there = stop_there && !stopped;
        if here.pointer(&format!("/torrents/{hash}")).is_some() {
            report.already += 1;
            // Moved before, its stop there may have failed: try it again.
            if running_there {
                stop(&mut remote, stop_path, &hash, &name, &mut report);
            }
            continue;
        }
        // A magnet without metadata has no .torrent to export yet.
        if torrent.get("has_metadata").and_then(Value::as_bool) == Some(false) {
            report.waiting += 1;
            continue;
        }
        let fetched = remote
            .get_bytes(&format!("torrents/export?hash={hash}"))
            .and_then(|bytes| {
                Ok((
                    bytes,
                    priorities(&remote.get_json(&format!("torrents/files?hash={hash}"))?),
                ))
            });
        let (bytes, priorities) = match fetched {
            Ok(fetched) => fetched,
            Err(failure) => {
                report.failed.push(format!("{name}: {failure}"));
                continue;
            },
        };
        // Skipped files are not on disk: only a torrent with every file
        // there may seed unchecked.
        let done = torrent
            .get("progress")
            .and_then(Value::as_f64)
            .unwrap_or(0.0)
            >= 1.0
            && !priorities.contains_key(&0);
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
                for (priority, ids) in &priorities {
                    let ids = ids.join("|");
                    let priority = priority.to_string();
                    if let Err(failure) = native.post_form("torrents/filePrio", &[
                        ("hash", &hash),
                        ("id", &ids),
                        ("priority", &priority),
                    ]) {
                        report
                            .failed
                            .push(format!("{name}'s file priorities: {failure}"));
                    }
                }
                if running_there {
                    stop(&mut remote, stop_path, &hash, &name, &mut report);
                }
            },
            Err(failure) => report.failed.push(format!("{name}: {failure}")),
        }
    }
    Ok(report)
}

/// Stop a torrent in qBittorrent, noting a failure.
fn stop(remote: &mut Remote, path: &str, hash: &str, name: &str, report: &mut Report) {
    if let Err(failure) = remote.post_form(path, &[("hashes", hash)]) {
        report.not_stopped.push(format!("{name}: {failure}"));
    }
}

/// qBittorrent's `torrents/files`, as the file indexes of each priority
/// other than normal (1): 0 skip, 6 high, 7 maximum.
fn priorities(files: &Value) -> BTreeMap<i64, Vec<String>> {
    let mut out: BTreeMap<i64, Vec<String>> = BTreeMap::new();
    for (position, file) in files.as_array().into_iter().flatten().enumerate() {
        let priority = file.get("priority").and_then(Value::as_i64).unwrap_or(1);
        if priority == 1 {
            continue;
        }
        let index = file
            .get("index")
            .and_then(Value::as_u64)
            .map_or(position.to_string(), |i| i.to_string());
        out.entry(priority).or_default().push(index);
    }
    out
}

#[cfg(test)]
mod tests {
    use {super::*, serde_json::json};

    #[test]
    fn priorities_other_than_normal_are_kept_by_index() {
        let files = json!([
            { "index": 0, "priority": 1 },
            { "index": 1, "priority": 0 },
            { "index": 2, "priority": 7 },
            { "priority": 0 },
        ]);
        let got = priorities(&files);
        assert_eq!(got.get(&0), Some(&vec!["1".to_owned(), "3".to_owned()]));
        assert_eq!(got.get(&7), Some(&vec!["2".to_owned()]));
        assert!(!got.contains_key(&1));
    }
}
