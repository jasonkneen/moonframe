//! What the engine knows of each file, by path, as `app.media.files`: its
//! probe first, then its thumbnails, then its peaks, each as soon as it is
//! made. A thread works through the files asked for, one at a time, so
//! playing never waits for it.

use {
    crate::{cache, probe, thumbs, waveform},
    serde_json::{Value, json},
    std::{
        collections::{BTreeMap, HashSet},
        sync::{
            Arc, Mutex, MutexGuard, PoisonError,
            mpsc::{self, Sender},
        },
        thread,
    },
};

type Table = Arc<Mutex<BTreeMap<String, Value>>>;

pub struct Files {
    table: Table,
    asked: HashSet<String>,
    work: Sender<String>,
}

fn lock(table: &Table) -> MutexGuard<'_, BTreeMap<String, Value>> {
    table.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Files {
    pub fn new() -> Self {
        let table = Table::default();
        let (work, paths) = mpsc::channel::<String>();
        let worker_table = table.clone();
        let spawned = thread::Builder::new().name("files".into()).spawn(move || {
            for path in paths {
                let set = |key: &str, value: Value| {
                    if let Some(entry) = lock(&worker_table).get_mut(&path) {
                        entry[key] = value;
                    }
                };
                if let Err(error) = make(&path, &set) {
                    set("error", json!(error));
                }
                set("pending", json!(false));
            }
        });
        if let Err(error) = spawned {
            eprintln!("files: {error}");
        }
        Self {
            table,
            asked: HashSet::new(),
            work,
        }
    }

    /// Learns about `path`, unless it was asked before.
    pub fn want(&mut self, path: &str) {
        if path.is_empty() || !self.asked.insert(path.to_owned()) {
            return;
        }
        lock(&self.table).insert(path.to_owned(), json!({ "pending": true }));
        let _ = self.work.send(path.to_owned());
    }

    /// Forgets what was made for `path` and learns it again: the file
    /// changed.
    pub fn refresh(&mut self, path: &str) {
        self.asked.remove(path);
        self.want(path);
    }

    /// Every file, as published.
    pub fn table(&self) -> Value {
        Value::Object(
            lock(&self.table)
                .iter()
                .map(|(path, value)| (path.clone(), value.clone()))
                .collect(),
        )
    }

    /// Where `path`'s peaks are kept, once made.
    pub fn peaks_file(&self, path: &str) -> Option<String> {
        lock(&self.table)
            .get(path)?
            .get("peaks")?
            .get("file")?
            .as_str()
            .map(str::to_owned)
    }
}

/// Probes `path`, then makes its thumbnails and peaks, telling `set` each.
fn make(path: &str, set: &dyn Fn(&str, Value)) -> Result<(), String> {
    let found = probe::probe(path)?;
    for (key, value) in found.as_object().into_iter().flatten() {
        set(key, value.clone());
    }
    let duration = found["duration"].as_f64().unwrap_or(0.);
    let dir = cache::folder(path)?;
    if found["video"] == json!(true) {
        match thumbs::thumbs(path, &dir, duration) {
            Ok(thumbs) => set("thumbs", thumbs),
            Err(error) => set("thumbs_error", json!(error)),
        }
    }
    if found["audio"] == json!(true) {
        let (file, count) = waveform::peaks(path, &dir, duration)?;
        set(
            "peaks",
            json!({
                "rate": moonframe_media::peaks::PER_SECOND,
                "count": count,
                "file": file.to_string_lossy(),
            }),
        );
    }
    Ok(())
}
