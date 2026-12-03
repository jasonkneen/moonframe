//! What the engine does with each message, and the state it publishes as
//! `app.media`.

use {
    crate::{
        export::{Export, Options},
        files::Files,
        player::Player,
        waveform,
    },
    moonframe_edit::Document,
    moonframe_media::peaks,
    serde_json::{Value, json},
    std::io::Write,
};

/// The most peaks one reply carries: a provider line holds 10,000 values.
const MOST_PEAKS: usize = 8000;

pub struct Engine {
    player: Player,
    files: Files,
    export: Option<Export>,
    /// Whether a document is open.
    open: bool,
    error: Option<String>,
    ring: String,
    told: Value,
}

impl Engine {
    pub fn new() -> Self {
        // A ring of its own, so two apps playing don't share one.
        let ring = format!("{}-{}", moonframe_media::RING, std::process::id());
        Self {
            player: Player::new(&ring),
            files: Files::new(),
            export: None,
            open: false,
            error: None,
            ring,
            told: Value::Null,
        }
    }

    pub fn obey(&mut self, from: &str, message: &Value) {
        let number = |key: &str| message.get(key).and_then(Value::as_f64);
        match message {
            Value::String(word) => self.word(word),
            Value::Object(fields) => {
                if let Some(document) = fields.get("open") {
                    self.open(document);
                } else if let Some(word) = ["play", "pause", "toggle", "close"]
                    .into_iter()
                    .find(|word| fields.contains_key(*word))
                {
                    self.word(word);
                } else if let Some(at) = number("seek").or(number("scrub")) {
                    self.player.seek(at);
                } else if let Some(range) = fields.get("loop") {
                    let from = range.get("from").and_then(Value::as_f64);
                    let to = range.get("to").and_then(Value::as_f64);
                    self.player.set_loop(from.zip(to));
                } else if let Some(volume) = number("volume") {
                    self.player.set_volume(volume as f32);
                } else if let Some(longest) = number("preview") {
                    self.player.set_preview(longest as u32);
                } else if let Some(paths) = fields.get("probe") {
                    for path in paths
                        .as_array()
                        .map_or_else(|| vec![paths], |list| list.iter().collect())
                    {
                        if let Some(path) = path.as_str() {
                            self.files.want(path);
                        }
                    }
                } else if let Some(paths) = fields.get("refresh") {
                    for path in paths
                        .as_array()
                        .map_or_else(|| vec![paths], |list| list.iter().collect())
                    {
                        if let Some(path) = path.as_str() {
                            self.files.refresh(path);
                        }
                    }
                } else if let Some(asked) = fields.get("peaks") {
                    let reply = self.peaks(asked);
                    send(from, &json!({ "peaks": reply }));
                } else if let Some(export) = fields.get("export") {
                    self.export(export);
                } else if fields.contains_key("connected") {
                    // Said hello: tell everything again.
                    self.told = Value::Null;
                } else {
                    eprintln!("unknown message {message}");
                }
            },
            _ => eprintln!("unknown message {message}"),
        }
    }

    fn word(&mut self, word: &str) {
        match word {
            "play" => self.player.play(),
            "pause" => self.player.pause(),
            "toggle" if self.player.playing() => self.player.pause(),
            "toggle" => self.player.play(),
            "close" => {
                self.player.pause();
                self.player.set_document(Document::default());
                self.player.seek(0.);
                self.open = false;
            },
            _ => eprintln!("unknown message {word}"),
        }
    }

    fn open(&mut self, document: &Value) {
        match Document::from_value(document.clone()) {
            Ok(document) => {
                for media in document.media.values() {
                    self.files.want(&media.path);
                }
                self.player.set_document(document);
                self.open = true;
                self.error = None;
            },
            Err(error) => self.error = Some(error),
        }
    }

    fn export(&mut self, asked: &Value) {
        if asked.is_null() || *asked == json!(false) {
            if let Some(export) = &self.export {
                export.cancel();
            }
            return;
        }
        if self.export.as_ref().is_some_and(Export::running) {
            self.error = Some("an export is running; cancel it first".into());
            return;
        }
        match Options::from_value(asked) {
            Ok(options) => {
                self.export = Some(Export::start((*self.player.document()).clone(), options));
                self.error = None;
            },
            Err(error) => self.error = Some(error),
        }
    }

    /// `{ path, rate, from, to }`: a file's peaks over `from .. to`
    /// seconds (all of it by default), at most `rate` a second (100).
    fn peaks(&self, asked: &Value) -> Value {
        let path = asked
            .get("path")
            .or(Some(asked))
            .and_then(Value::as_str)
            .unwrap_or_default();
        let number = |key: &str| asked.get(key).and_then(Value::as_f64);
        let Some(file) = self.files.peaks_file(path) else {
            return json!({ "path": path, "pending": true });
        };
        let Some(all) = waveform::read(std::path::Path::new(&file)) else {
            return json!({ "path": path, "error": "the peaks could not be read" });
        };
        let per_second = f64::from(peaks::PER_SECOND);
        let from = number("from").unwrap_or(0.).max(0.);
        let first = ((from * per_second) as usize).min(all.len());
        let last = number("to").map_or(all.len(), |to| {
            ((to * per_second).ceil() as usize).clamp(first, all.len())
        });
        let rate = number("rate").unwrap_or(per_second).clamp(0.01, per_second);
        let most =
            (((last - first) as f64 * rate / per_second).ceil() as usize).clamp(1, MOST_PEAKS);
        let (values, rate) = peaks::reduce(&all[first..last], per_second, most);
        let values: Vec<f64> = values
            .iter()
            .map(|peak| (f64::from(*peak) * 1000.).round() / 1000.)
            .collect();
        json!({ "path": path, "rate": rate, "from": first as f64 / per_second, "values": values })
    }

    pub fn tick(&mut self) {
        self.player.tick();
    }

    fn state(&self) -> Value {
        let shared = &self.player.shared;
        let (width, height) = *shared
            .size
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let round = |value: f64| (value * 1000.).round() / 1000.;
        let document = self.player.document();
        json!({
            "ready": true,
            "ring": self.ring,
            "color": "rec709",
            "open": self.open,
            "playing": self.player.playing(),
            "playhead": round(self.player.position()),
            "duration": round(document.duration()),
            "fps": document.fps,
            "loop": self.player.looping().map(|(from, to)| json!({ "from": from, "to": to })),
            "volume": self.player.volume(),
            "preview": {
                "width": width,
                "height": height,
                "written": shared.written.load(std::sync::atomic::Ordering::Relaxed),
                "skipped": shared.skipped.load(std::sync::atomic::Ordering::Relaxed),
            },
            "files": self.files.table(),
            "export": self.export.as_ref().map(Export::state),
            "error": self.error,
        })
    }

    /// Publishes the state if it changed.
    pub fn publish(&mut self) {
        let state = self.state();
        if state != self.told {
            line(&json!({ "publish": state }));
            self.told = state;
        }
    }
}

fn send(to: &str, msg: &Value) {
    line(&json!({ "send": { "to": to, "msg": msg } }));
}

fn line(value: &Value) {
    let mut out = std::io::stdout().lock();
    let _ = writeln!(out, "{value}");
    let _ = out.flush();
}
