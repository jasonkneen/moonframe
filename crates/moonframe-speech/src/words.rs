//! The `words` native provider: the words spoken in a media file (.mov,
//! .mp4, .wav…), each with its start and end in seconds of that file, and
//! the sentences they make, for an editor to cut by the words, find false
//! starts and long pauses, and make captions. The sound is read on this
//! machine (`audio`) and heard by one of the engines `[settings.engines]`
//! names, as the `speech` provider's are written, that gives each word's
//! times: Apple's on-device recognizer, or a program such as whisper.cpp
//! given `words` arguments. Remote engines are never used for a file.
//!
//! Messages, only from mods in `[settings] askers` (a file's words are
//! shown to every mod, so only those may name a file to read); a cancel or
//! forget from any other is ignored, and a transcribe answered with an
//! error:
//! - `{ transcribe = { path, id?, engine?, language?, fresh? } }` (or
//!   `transcribe = path`) hears the file at `path`, after the files asked
//!   before it. A file heard before and unchanged since (same size and
//!   modification time) is answered at once from the cache, unless `fresh`
//!   or it was heard by another `engine` or in another `language` than
//!   named. Answered when done with `{ reply = id, action = "transcribe",
//!   ok, path, engine, words | error, cached?, cancelled? }`; `id` is the
//!   path when not given.
//! - `{ cancel = id }` stops what that mod asked with `id` (or for that
//!   path); the file stops being heard once nobody waits for it.
//! - `{ forget = path }` drops a file from `app.words`; its cache stays.
//! - Anything else checks the engines again.
//!
//! `app.words` is `{ available, engine?, reason?, engines, media }`:
//! `engines` as `app.speech`'s, `ready` meaning ready for files, and
//! `media[path]` `{ path, state, engine, progress?, error?, language?,
//! duration?, text?, words?, sentences?, file? }`. `state` is `"queued"`,
//! `"extracting"` (reading the sound out of the file), `"transcribing"`,
//! `"done"` or `"failed"`; `progress` goes from 0 to 1 while transcribing.
//! Once done, `words` is a list of `{ text, start, ["end"], confidence?,
//! speaker?, turn? }` (`turn`: another speaker talks next), `sentences` of
//! `{ text, start, ["end"], first, last, turn, speaker? }` (`first` and
//! `last` index `words`; `turn` counts speakers' turns from 1), and `file`
//! the cache file holding them as JSON. Both lists are read in place, not
//! copied, so an hour of speech costs nothing to publish.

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

struct Heard {
    transcript: Transcript,
    file: Option<PathBuf>,
}

/// What `app.words.media[path]` says.
enum Entry {
    Waiting { engine: String },
    Done(lists::Published),
    Failed { engine: String, error: String },
}

pub(crate) struct Words {
    /// The mods that may ask; none by default.
    askers: Mods,
    engines: Engines,
    statuses: Vec<Status>,
    cache: Cache,
    media: BTreeMap<String, Entry>,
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
            if let Some(Entry::Done(done)) = self.media.get(&path)
                && done.stamp == stamp
                && fits(&done.transcript)
            {
                let done = Ok(Outcome::of(&done.transcript, true));
                return answer(host, &asker, Some(&path), done);
            }
            if let Some(transcript) = self.cache.read(&path, stamp)
                && fits(&transcript)
            {
                let done = Ok(Outcome::of(&transcript, true));
                let file = self.cache.file(&path);
                self.media.insert(
                    path.clone(),
                    Entry::Done(lists::Published::new(transcript, stamp, Some(file))),
                );
                return answer(host, &asker, Some(&path), done);
            }
        }
        // Already on its way: wait for it too.
        let waiting = self
            .running
            .iter_mut()
            .map(|running| &mut running.job)
            .chain(self.queue.iter_mut())
            .find(|job| job.path == path);
        if let Some(job) = waiting {
            job.askers.push(asker);
            return;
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
        let outcome = result
            .as_ref()
            .map(|heard| Outcome::of(&heard.transcript, false))
            .map_err(Clone::clone);
        for asker in &job.askers {
            answer(host, asker, Some(&job.path), outcome.clone());
        }
        let entry = match result {
            Ok(heard) => Entry::Done(lists::Published::new(
                heard.transcript,
                job.stamp,
                heard.file,
            )),
            Err(error) => Entry::Failed {
                engine: job.engine.name.clone(),
                error,
            },
        };
        self.media.insert(job.path, entry);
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
        Entry::Done(done) => fields.extend(done.fields()),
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
        if let Some(dir) = settings.get("cache").and_then(Value::as_str) {
            self.cache = Cache::new(PathBuf::from(crate::engine::expand(dir)));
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
        Ok(Heard { transcript, file })
    }
}

/// What an answer says of a file that was heard.
#[derive(Clone)]
struct Outcome {
    engine: String,
    words: usize,
    cached: bool,
}

impl Outcome {
    fn of(transcript: &Transcript, cached: bool) -> Self {
        Self {
            engine: transcript.engine.clone(),
            words: transcript.words.len(),
            cached,
        }
    }
}

fn answer(host: &Handle, asker: &Asker, path: Option<&str>, outcome: Result<Outcome, String>) {
    let mut value = json!({
        "reply": asker.id, "action": "transcribe", "ok": outcome.is_ok(), "path": path,
    });
    match outcome {
        Ok(outcome) => {
            value["engine"] = json!(outcome.engine);
            value["words"] = json!(outcome.words);
            if outcome.cached {
                value["cached"] = json!(true);
            }
        },
        Err(error) => {
            if error == "Cancelled" {
                value["cancelled"] = json!(true);
            }
            value["error"] = json!(error);
        },
    }
    send(host, asker, &value);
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
