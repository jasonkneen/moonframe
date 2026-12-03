//! The `words` native provider: the words spoken in a media file (.mov,
//! .mp4, .wav…), each with its start and end in seconds of that file, and
//! the sentences they make, for an editor to cut by the words, find false
//! starts and long pauses, and make captions. The sound is read on this
//! machine (`audio`) and heard by one of the engines `[settings.engines]`
//! names, as the `speech` provider's are written, that gives each word's
//! times: Apple's on-device recognizer, or a program such as whisper.cpp
//! given `words` arguments. Remote engines are never used for a file.
//!
//! Messages, only from mods in `[settings] askers`; a cancel or forget
//! from any other is ignored, and a transcribe answered with an error:
//! - `{ transcribe = { path, id?, engine?, language?, fresh? } }` (or
//!   `transcribe = path`) hears the file at `path`, after the files asked
//!   before it (at most 16 wait). A file heard before and unchanged since
//!   (same size and modification time) is answered at once, from memory or
//!   the cache, unless `fresh` or it was heard by another `engine` or in
//!   another `language` than named. Answered with `{ reply = id, action =
//!   "transcribe", ok, path, engine, count, language?, duration, text,
//!   words, sentences, file?, cached? }`, or `{ ..., ok = false, error,
//!   cancelled? }`; `id` is the path when not given. `words` is a list of
//!   `{ text, start, ["end"], confidence?, speaker?, turn? }` (`turn`:
//!   another speaker talks next), `sentences` of `{ text, start, ["end"],
//!   first, last, turn, speaker? }` (`first` and `last` index `words`;
//!   `turn` counts speakers' turns from 1), and `file` the cache file
//!   holding them as JSON.
//! - `{ cancel = id }` stops what that mod asked with `id` (or for that
//!   path); the file stops being heard once nobody waits for it.
//! - `{ forget = path }` drops a file from `app.words`; its cache stays.
//! - Anything else checks the engines again.
//!
//! What a file says goes only to the mods that asked for it, as with the
//! `speech` provider: `app.words` is `{ available, engine?, reason?,
//! engines, media }`, `engines` as `app.speech`'s (`ready` meaning ready
//! for files), and `media[path]` only how each file stands, `{ path,
//! state, engine, progress?, error?, language?, duration?, count? }`.
//! `state` is `"queued"`, `"extracting"` (reading the sound out of the
//! file), `"transcribing"`, `"done"` or `"failed"`; `progress` goes from 0
//! to 1 while transcribing, and `count` is how many words a done file has.
//! The last 64 files done or failed are listed; a file longer than
//! `max_hours` (4) is refused.

// keep-sorted start
mod audio;
mod cache;
mod lists;
mod transcript;
// keep-sorted end

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests;

pub use transcript::{Sentence, Transcript, Word, ends_sentence};
use {
    crate::{
        engine::{Cancel, Engine, Engines, FileRequest, Status},
        lock,
    },
    cache::{Cache, Stamp},
    moonframe_core::Data,
    moonframe_providers::{Handle, Mods, Native, Origin, from_json, owner, to_json},
    serde_json::{Value, json},
    std::{
        collections::{BTreeMap, VecDeque},
        path::PathBuf,
        sync::{Arc, Mutex},
        thread,
    },
};
pub(crate) use {audio::Wav, transcript::parse};

/// Makes the provider, for the app's registry.
pub fn native() -> Box<dyn Native> {
    Box::new(Words::new(None))
}

/// The most files waiting to be heard, the one being heard aside.
const MAX_WAITING: usize = 16;
/// The most files done or failed that `media` lists.
const MAX_KEPT: usize = 64;
/// The longest file heard when `max_hours` isn't set.
const MAX_HOURS: f64 = 4.0;

type Shared<T> = Arc<Mutex<T>>;

/// A mod waiting for a file's words.
#[derive(Clone)]
struct Asker {
    from: String,
    id: Value,
    origin: Origin,
}

struct Job {
    path: String,
    stamp: Stamp,
    engine: Engine,
    language: Option<String>,
    askers: Vec<Asker>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Progress {
    transcribing: bool,
    /// While transcribing, when the engine says.
    fraction: Option<f32>,
}

struct Running {
    job: Job,
    cancel: Cancel,
    progress: Shared<Progress>,
    outcome: Shared<Option<Result<Heard, String>>>,
}

/// A file's words, and where the cache keeps them.
#[derive(Clone)]
struct Heard {
    transcript: Arc<Transcript>,
    file: Option<PathBuf>,
}

/// What `app.words.media[path]` says.
enum Entry {
    Waiting { engine: String },
    Done { heard: Heard, stamp: Stamp },
    Failed { engine: String, error: String },
}

pub(crate) struct Words {
    /// The mods that may ask; none by default.
    askers: Mods,
    engines: Engines,
    statuses: Vec<Status>,
    cache: Cache,
    media: BTreeMap<String, Entry>,
    /// The paths of `media` done or failed, oldest first.
    kept: VecDeque<String>,
    max_seconds: f64,
    queue: VecDeque<Job>,
    running: Option<Running>,
    last: Option<Data>,
}

impl Words {
    /// Keeping transcripts in `cache`, else where settings say or the
    /// default.
    pub(crate) fn new(cache: Option<PathBuf>) -> Self {
        Self {
            askers: Mods::default(),
            engines: Engines::default(),
            statuses: Vec::new(),
            cache: Cache::new(cache.unwrap_or_else(Cache::default_dir)),
            media: BTreeMap::new(),
            kept: VecDeque::new(),
            max_seconds: MAX_HOURS * 3600.0,
            queue: VecDeque::new(),
            running: None,
            last: None,
        }
    }

    fn check_engines(&mut self) {
        self.statuses = self.engines.all.iter().map(Engine::check_words).collect();
    }

    fn ask(&mut self, host: &Handle, from: &str, request: &Value) {
        let request = match request {
            Value::String(path) => json!({ "path": path }),
            other => other.clone(),
        };
        let text = |key: &str| request.get(key).and_then(Value::as_str).map(str::to_owned);
        let path = text("path").map(|path| crate::engine::expand(&path));
        let asker = Asker {
            from: from.to_owned(),
            id: request
                .get("id")
                .cloned()
                .or_else(|| path.clone().map(Value::from))
                .unwrap_or(Value::Null),
            origin: host.origin(),
        };
        if !self.askers.allows(from) {
            let refused = format!("`{}` isn't in the words provider's askers", owner(from));
            return answer(host, &asker, None, Err(refused));
        }
        let Some(path) = path.filter(|path| PathBuf::from(path).is_absolute()) else {
            return answer(
                host,
                &asker,
                None,
                Err("`transcribe` needs a full `path`".into()),
            );
        };
        let (engine, language) = (text("engine"), text("language"));
        let fresh = request
            .get("fresh")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let stamp = match Stamp::of(PathBuf::from(&path).as_path()) {
            Ok(stamp) => stamp,
            Err(error) => return answer(host, &asker, Some(&path), Err(error)),
        };
        let fits = |transcript: &Transcript| {
            engine
                .as_ref()
                .is_none_or(|name| *name == transcript.engine)
                && language
                    .as_ref()
                    .is_none_or(|wanted| Some(wanted) == transcript.language.as_ref())
        };
        if !fresh {
            if let Some(Entry::Done { heard, stamp: was }) = self.media.get(&path)
                && *was == stamp
                && fits(&heard.transcript)
            {
                let done = Ok((heard.clone(), true));
                return answer(host, &asker, Some(&path), done);
            }
            if let Some(transcript) = self.cache.read(&path, stamp)
                && fits(&transcript)
            {
                let heard = Heard {
                    transcript: Arc::new(transcript),
                    file: Some(self.cache.file(&path)),
                };
                answer(host, &asker, Some(&path), Ok((heard.clone(), true)));
                self.keep(path, Entry::Done { heard, stamp });
                return;
            }
        }
        // Already on its way: wait for it too, if it is what was asked.
        let waiting = self
            .running
            .iter_mut()
            .map(|running| &mut running.job)
            .chain(self.queue.iter_mut())
            .find(|job| job.path == path);
        if let Some(job) = waiting {
            let same = job.stamp == stamp
                && engine.as_ref().is_none_or(|name| *name == job.engine.name)
                && language
                    .as_ref()
                    .is_none_or(|wanted| Some(wanted) == job.language.as_ref());
            if same {
                job.askers.push(asker);
            } else {
                let busy = format!(
                    "{path} is being heard by `{}` already; ask again once it is done",
                    job.engine.name
                );
                answer(host, &asker, Some(&path), Err(busy));
            }
            return;
        }
        if self.queue.len() >= MAX_WAITING {
            let full = format!("{MAX_WAITING} files are waiting already; ask again later");
            return answer(host, &asker, Some(&path), Err(full));
        }
        self.check_engines();
        let chosen = match &engine {
            Some(name) => match self.engines.named(name) {
                None => Err(format!("No speech engine named `{name}`")),
                Some(found) => match self.statuses.iter().find(|status| status.name == *name) {
                    Some(Status {
                        reason: Some(reason),
                        ..
                    }) => Err(reason.clone()),
                    _ => Ok(found.clone()),
                },
            },
            None => self
                .engines
                .default_engine(&self.statuses)
                .cloned()
                .ok_or_else(|| nothing_ready(&self.statuses)),
        };
        let engine = match chosen {
            Ok(engine) => engine,
            Err(error) => return answer(host, &asker, Some(&path), Err(error)),
        };
        self.kept.retain(|kept| *kept != path);
        self.media.insert(path.clone(), Entry::Waiting {
            engine: engine.name.clone(),
        });
        self.queue.push_back(Job {
            path,
            stamp,
            engine,
            language,
            askers: vec![asker],
        });
        self.next();
    }

    /// Starts the next file if none is being heard.
    fn next(&mut self) {
        if self.running.is_some() {
            return;
        }
        let Some(job) = self.queue.pop_front() else {
            return;
        };
        let cancel = Cancel::default();
        let progress: Shared<Progress> = Arc::default();
        let outcome: Shared<_> = Arc::default();
        let work = Work {
            path: PathBuf::from(&job.path),
            stamp: job.stamp,
            engine: job.engine.clone(),
            language: job.language.clone(),
            cache: self.cache.clone(),
            max_seconds: self.max_seconds,
        };
        let (stopping, telling, done) =
            (cancel.clone(), Arc::clone(&progress), Arc::clone(&outcome));
        let spawned = thread::Builder::new()
            .name("words".to_owned())
            .spawn(move || {
                let result = work.run(&stopping, &telling);
                *lock(&done) = Some(result);
            });
        if let Err(error) = spawned {
            *lock(&outcome) = Some(Err(format!("Could not start: {error}")));
        }
        self.running = Some(Running {
            job,
            cancel,
            progress,
            outcome,
        });
    }

    /// Stops waiting for what `from` asked as `id` (or for the path `id`).
    fn cancel(&mut self, host: &Handle, from: &str, id: &Value) {
        let mine = |asker: &Asker| owner(&asker.from) == owner(from) && asker.id == *id;
        let mut dropped = Vec::new();
        let jobs = self
            .running
            .iter_mut()
            .map(|running| &mut running.job)
            .chain(self.queue.iter_mut());
        for job in jobs {
            let whole = id.as_str() == Some(job.path.as_str());
            let (gone, kept): (Vec<_>, Vec<_>) = job
                .askers
                .drain(..)
                .partition(|asker| mine(asker) || (whole && owner(&asker.from) == owner(from)));
            job.askers = kept;
            dropped.extend(gone.into_iter().map(|asker| (asker, job.path.clone())));
        }
        for (asker, path) in &dropped {
            send(
                host,
                asker,
                &json!({
                    "reply": asker.id, "action": "transcribe", "ok": false, "cancelled": true,
                    "path": path,
                }),
            );
        }
        // A file nobody waits for any more stops being heard.
        let idle: Vec<String> = self
            .queue
            .iter()
            .filter(|job| job.askers.is_empty())
            .map(|job| job.path.clone())
            .collect();
        self.queue.retain(|job| !job.askers.is_empty());
        for path in idle {
            self.media.remove(&path);
        }
        if let Some(running) = &self.running
            && running.job.askers.is_empty()
        {
            running.cancel.set();
            self.media.remove(&running.job.path);
            self.running = None;
            self.next();
        }
    }

    fn forget(&mut self, path: &str) {
        let busy = self
            .running
            .iter()
            .map(|running| &running.job)
            .chain(self.queue.iter())
            .any(|job| job.path == path);
        if !busy {
            self.media.remove(path);
            self.kept.retain(|kept| kept != path);
        }
    }

    /// Lists a file done or failed, dropping the oldest past [`MAX_KEPT`].
    fn keep(&mut self, path: String, entry: Entry) {
        self.kept.retain(|kept| *kept != path);
        self.kept.push_back(path.clone());
        self.media.insert(path, entry);
        while self.kept.len() > MAX_KEPT {
            if let Some(oldest) = self.kept.pop_front() {
                self.media.remove(&oldest);
            }
        }
    }

    /// Takes in the file being heard once it is done.
    fn finish(&mut self, host: &Handle) {
        let result = match &self.running {
            Some(running) => lock(&running.outcome).take(),
            None => None,
        };
        let Some(result) = result else {
            return;
        };
        let Some(running) = self.running.take() else {
            return;
        };
        let job = running.job;
        for asker in &job.askers {
            let outcome = result
                .as_ref()
                .map(|heard| (heard.clone(), false))
                .map_err(Clone::clone);
            answer(host, asker, Some(&job.path), outcome);
        }
        let entry = match result {
            Ok(heard) => Entry::Done {
                heard,
                stamp: job.stamp,
            },
            Err(error) => Entry::Failed {
                engine: job.engine.name.clone(),
                error,
            },
        };
        self.keep(job.path, entry);
        self.next();
    }

    fn publish(&mut self, host: &Handle) {
        let engines: Vec<Value> = self
            .engines
            .all
            .iter()
            .map(|engine| {
                engine.publish(
                    self.statuses
                        .iter()
                        .find(|status| status.name == engine.name),
                )
            })
            .collect();
        let default = self.engines.default_engine(&self.statuses);
        let mut head = json!({ "available": default.is_some(), "engines": engines });
        match default {
            Some(engine) => head["engine"] = json!(engine.name),
            None => head["reason"] = json!(nothing_ready(&self.statuses)),
        }
        let Ok(Data::Map(mut value)) = from_json(&head) else {
            return;
        };
        let running = self
            .running
            .as_ref()
            .map(|running| (running.job.path.as_str(), *lock(&running.progress)));
        let media = self
            .media
            .iter()
            .map(|(path, entry)| {
                let now = running.filter(|(busy, _)| busy == path).map(|(_, now)| now);
                (path.clone(), publish_entry(path, entry, now))
            })
            .collect();
        value.insert("media".to_owned(), Data::Map(media));
        let value = Data::Map(value);
        if self.last.as_ref() != Some(&value) {
            host.publish(value.clone());
            self.last = Some(value);
        }
    }
}

fn publish_entry(path: &str, entry: &Entry, now: Option<Progress>) -> Data {
    let mut fields = vec![("path", Data::from(path))];
    match entry {
        Entry::Waiting { engine } => {
            let state = match now {
                None => "queued",
                Some(Progress {
                    transcribing: false,
                    ..
                }) => "extracting",
                Some(_) => "transcribing",
            };
            fields.push(("state", Data::from(state)));
            fields.push(("engine", Data::from(engine.as_str())));
            if let Some(fraction) = now.and_then(|now| now.fraction) {
                let rounded = (f64::from(fraction) * 100.0).round() / 100.0;
                fields.push(("progress", Data::from(rounded.clamp(0.0, 1.0))));
            }
        },
        Entry::Done { heard, .. } => {
            let transcript = &heard.transcript;
            fields.push(("state", Data::from("done")));
            fields.push(("engine", Data::from(transcript.engine.as_str())));
            fields.push(("duration", Data::from(transcript.duration)));
            fields.push(("count", lists::count(transcript.words.len())));
            if let Some(language) = &transcript.language {
                fields.push(("language", Data::from(language.as_str())));
            }
        },
        Entry::Failed { engine, error } => {
            fields.push(("state", Data::from("failed")));
            fields.push(("engine", Data::from(engine.as_str())));
            fields.push(("error", Data::from(error.as_str())));
        },
    }
    Data::map(fields)
}

impl Native for Words {
    fn start(&mut self, host: &Handle) -> Result<(), String> {
        let settings = to_json(host.settings());
        // Empty is the default folder.
        if let Some(dir) = settings
            .get("cache")
            .and_then(Value::as_str)
            .filter(|dir| !dir.trim().is_empty())
        {
            self.cache = Cache::new(PathBuf::from(crate::engine::expand(dir)));
        }
        if let Some(hours) = settings
            .get("max_hours")
            .and_then(Value::as_f64)
            .filter(|hours| *hours > 0.0)
        {
            self.max_seconds = hours * 3600.0;
        }
        self.askers = Mods::from_settings(host.settings(), "askers");
        self.engines = Engines::read_with(host.settings(), &[]);
        for problem in &self.engines.problems {
            tracing::warn!(target: "moonframe::words", "{problem}");
        }
        self.check_engines();
        self.publish(host);
        Ok(())
    }

    fn tick(&mut self, host: &Handle) {
        self.finish(host);
        self.publish(host);
    }

    fn receive(&mut self, host: &Handle, from: &str, message: Data) {
        let message = to_json(&message);
        let allowed = self.askers.allows(from);
        if let Some(request) = message.get("transcribe") {
            self.ask(host, from, request);
        } else if let Some(id) = message.get("cancel") {
            if allowed {
                self.cancel(host, from, id);
            }
        } else if let Some(path) = message.get("forget").and_then(Value::as_str) {
            if allowed {
                self.forget(&crate::engine::expand(path));
            }
        } else {
            self.check_engines();
        }
        self.publish(host);
    }
}

impl Drop for Words {
    /// The app quits or the provider restarts: no engine runs on for nobody.
    fn drop(&mut self) {
        if let Some(running) = &self.running {
            running.cancel.set();
        }
    }
}

/// What hearing a file needs, off the provider's thread.
struct Work {
    path: PathBuf,
    stamp: Stamp,
    engine: Engine,
    language: Option<String>,
    cache: Cache,
    max_seconds: f64,
}

impl Work {
    fn run(self, cancel: &Cancel, progress: &Shared<Progress>) -> Result<Heard, String> {
        let folder = tempfile::Builder::new()
            .prefix("moonframe-words-")
            .tempdir()
            .map_err(|error| format!("Could not make a folder for the sound: {error}"))?;
        let sound = folder.path().join("sound.wav");
        audio::extract(&self.path, &sound, cancel)?;
        let wav = Wav::open(&sound)?;
        if wav.seconds() > self.max_seconds {
            return Err(format!(
                "{} is longer than the {} hours a file may be (`max_hours`)",
                self.path.display(),
                self.max_seconds / 3600.0
            ));
        }
        *lock(progress) = Progress {
            transcribing: true,
            fraction: Some(0.0),
        };
        let tell = |fraction: f32| {
            lock(progress).fraction = Some(fraction.clamp(0.0, 1.0));
        };
        let request = FileRequest {
            language: self.language.as_deref(),
            seconds: wav.seconds(),
            cancel,
            progress: &tell,
        };
        let words = self.engine.words(&sound, &request)?;
        if cancel.is_set() {
            return Err("Cancelled".into());
        }
        let transcript = Transcript::new(
            &self.engine.name,
            self.language.as_deref(),
            wav.seconds(),
            words,
        );
        let key = self.path.to_string_lossy();
        let file = match self.cache.write(&key, self.stamp, &transcript) {
            Ok(file) => Some(file),
            Err(problem) => {
                tracing::warn!(target: "moonframe::words", "{problem}");
                None
            },
        };
        Ok(Heard {
            transcript: Arc::new(transcript),
            file,
        })
    }
}

/// Answers `asker`: a file's words (and whether they were kept from
/// before), or why not. Built as data, not JSON: an hour of words is more
/// than a JSON message may hold.
fn answer(
    host: &Handle,
    asker: &Asker,
    path: Option<&str>,
    outcome: Result<(Heard, bool), String>,
) {
    let mut fields = vec![
        ("reply", from_json(&asker.id).unwrap_or(Data::Nil)),
        ("action", Data::from("transcribe")),
        ("ok", Data::from(outcome.is_ok())),
    ];
    if let Some(path) = path {
        fields.push(("path", Data::from(path)));
    }
    match outcome {
        Ok((heard, cached)) => {
            let transcript = &heard.transcript;
            fields.extend([
                ("engine", Data::from(transcript.engine.as_str())),
                ("count", lists::count(transcript.words.len())),
                ("duration", Data::from(transcript.duration)),
                ("text", Data::from(transcript.text())),
                ("words", lists::words(transcript)),
                ("sentences", lists::sentences(transcript)),
            ]);
            if let Some(language) = &transcript.language {
                fields.push(("language", Data::from(language.as_str())));
            }
            if let Some(file) = &heard.file {
                fields.push(("file", Data::from(file.to_string_lossy().into_owned())));
            }
            if cached {
                fields.push(("cached", Data::from(true)));
            }
        },
        Err(error) => {
            if error == "Cancelled" {
                fields.push(("cancelled", Data::from(true)));
            }
            fields.push(("error", Data::from(error)));
        },
    }
    host.send_to_origin(asker.origin, &asker.from, Data::map(fields));
}

fn send(host: &Handle, asker: &Asker, value: &Value) {
    if let Ok(data) = from_json(value) {
        host.send_to_origin(asker.origin, &asker.from, data);
    }
}

fn nothing_ready(statuses: &[Status]) -> String {
    let why = statuses.iter().find_map(|status| status.reason.as_deref());
    match why {
        Some(why) => format!("No engine can hear a file's words. {why}"),
        None => "No engine for a file's words is set up".to_owned(),
    }
}
