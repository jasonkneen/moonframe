//! The seeder's tools around the engine: looking inside .torrent files
//! before adding them (and finding the same files already seeded, to
//! cross-seed), and creating torrents.

use {
    crate::{
        creator::{Job, Request},
        format, metainfo,
        sync::Maindata,
    },
    serde_json::{Value, json},
    std::{fs, path::PathBuf},
};

/// What each .torrent file holds, and which seeded torrents have the same
/// content: same name and size, from another tracker. Adding it at that
/// torrent's save path with the check skipped seeds it at once.
pub(crate) fn inspect(paths: &[String], data: &Maindata) -> Value {
    let rows: Vec<Value> = paths
        .iter()
        .map(|path| match fs::read(path).map_err(|e| e.to_string()).and_then(|bytes| metainfo::read(&bytes)) {
            Ok(info) => {
                let already = !info.hash.is_empty() && data.torrents.contains_key(&info.hash);
                let matches: Vec<Value> = data
                    .torrents
                    .iter()
                    .filter(|(hash, fields)| {
                        **hash != info.hash
                            && fields.get("name").and_then(Value::as_str) == Some(info.name.as_str())
                            && fields.get("total_size").or_else(|| fields.get("size")).and_then(Value::as_i64) == Some(info.size)
                            && fields.get("progress").and_then(Value::as_f64).unwrap_or(0.0) >= 1.0
                    })
                    .map(|(hash, fields)| {
                        let text = |key: &str| fields.get(key).and_then(Value::as_str).unwrap_or("").to_owned();
                        json!({
                            "hash": hash,
                            "name": text("name"),
                            "tracker": format::tracker_name(&text("tracker")),
                            "save_path": text("save_path"),
                        })
                    })
                    .collect();
                json!({
                    "path": path,
                    "name": info.name,
                    "size": format::size(info.size),
                    "files": info.files.len(),
                    "private": info.private,
                    "source": info.source,
                    "trackers": info.trackers.iter().map(|t| format::tracker_name(t)).collect::<Vec<_>>(),
                    "hash": info.hash,
                    "already": already,
                    "matches": matches,
                })
            },
            Err(problem) => json!({ "path": path, "error": problem }),
        })
        .collect();
    Value::Array(rows)
}

/// A creation asked for by a mod: `create = { source, output?, trackers,
/// private, tag, comment, piece_length, skip_hidden }`. The .torrent goes
/// beside the source unless `output` says where.
pub(crate) fn request(message: &Value) -> Result<Request, String> {
    let text = |key: &str| {
        message
            .get(key)
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned()
    };
    let source = PathBuf::from(text("source"));
    if source.as_os_str().is_empty() {
        return Err("choose a file or folder to share".to_owned());
    }
    let output = match text("output") {
        out if !out.is_empty() => PathBuf::from(out),
        _ => {
            let name = source
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| "torrent".to_owned());
            source.with_file_name(format!("{name}.torrent"))
        },
    };
    Ok(Request {
        source,
        output,
        trackers: text("trackers"),
        private: message
            .get("private")
            .and_then(Value::as_bool)
            .unwrap_or(true),
        tag: text("tag"),
        comment: text("comment"),
        piece_length: message
            .get("piece_length")
            .and_then(Value::as_u64)
            .unwrap_or(0),
        skip_hidden: message
            .get("skip_hidden")
            .and_then(Value::as_bool)
            .unwrap_or(true),
    })
}

/// A running or finished creation, for `app.torrent.creating`.
pub(crate) fn job_json(job: &Job) -> Value {
    let progress = job.progress();
    let fraction = if progress.total > 0 {
        #[allow(clippy::cast_precision_loss)]
        let f = progress.done as f64 / progress.total as f64;
        f
    } else {
        0.0
    };
    let name = job
        .request
        .source
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    json!({
        "name": name,
        "output": job.request.output.display().to_string(),
        "source": job.request.source.display().to_string(),
        "progress": fraction,
        "detail": format!(
            "{} of {}",
            format::size(i64::try_from(progress.done).unwrap_or(0)),
            format::size(i64::try_from(progress.total).unwrap_or(0))
        ),
        "finished": progress.finished,
        "hash": progress.hash,
        "error": progress.error,
        "private": job.request.private,
    })
}

/// Start creating; the piece length is chosen when not given.
pub(crate) fn start(request: Request) -> Job {
    Job::start(request)
}

/// The folder the content sits in: where an engine seeds it from.
pub(crate) fn seed_folder(request: &Request) -> String {
    request
        .source
        .parent()
        .map(|p| p.display().to_string())
        .unwrap_or_default()
}
