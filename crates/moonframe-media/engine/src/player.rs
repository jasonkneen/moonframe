//! Playing a document: a thread mixes its sound into the clock's queue a
//! little ahead of the speakers, and one draws the frame at the clock's
//! time into `ui.video`'s ring each time the frame changes, paused or not
//! (a seek or an edit while paused draws once). The sound is the clock, so
//! the picture follows what is heard.

use {
    crate::{
        output::{self, Output},
        render::{Compositor, Mixer},
    },
    moonframe_edit::Document,
    moonframe_frames::{Format, Pattern, Writer},
    moonframe_media::{clock::Clock, picture::preview_size},
    std::{
        sync::{
            Arc, Mutex, MutexGuard, PoisonError,
            atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering},
        },
        thread,
        time::{Duration, SystemTime, UNIX_EPOCH},
    },
};

/// Sound mixed ahead of the speakers, seconds: what an edit or a seek
/// takes to be heard, at most.
const AHEAD: f64 = 0.12;
/// Frames mixed at a time.
const CHUNK: usize = 1024;
/// The preview's longer side, unless the app asks for another.
pub const PREVIEW: u32 = 1280;
/// Slots in the ring: one written, one read, one between.
const SLOTS: u32 = 3;

pub struct Shared {
    clock: Arc<Clock>,
    document: Mutex<Arc<Document>>,
    /// Bumped at each new document, for the picture to be drawn again.
    version: AtomicU64,
    stop: AtomicBool,
    looping: Mutex<Option<(f64, f64)>>,
    /// The preview's longer side, pixels.
    longest: AtomicU32,
    ring: String,
    pub written: AtomicU64,
    pub skipped: AtomicU64,
    pub size: Mutex<(u32, u32)>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Shared {
    fn document(&self) -> Arc<Document> {
        lock(&self.document).clone()
    }

    fn looping(&self) -> Option<(f64, f64)> {
        *lock(&self.looping)
    }
}

pub struct Player {
    pub shared: Arc<Shared>,
    threads: Vec<thread::JoinHandle<()>>,
    _output: Output,
}

impl Player {
    /// A player with an empty document, paused at 0, drawing into the ring
    /// `ring`.
    pub fn new(ring: &str) -> Self {
        let (clock, output) = output::open();
        let shared = Arc::new(Shared {
            clock,
            document: Mutex::new(Arc::new(Document::default())),
            version: AtomicU64::new(0),
            stop: AtomicBool::new(false),
            looping: Mutex::new(None),
            longest: AtomicU32::new(PREVIEW),
            ring: ring.to_owned(),
            written: AtomicU64::new(0),
            skipped: AtomicU64::new(0),
            size: Mutex::new((0, 0)),
        });
        let mut threads = Vec::new();
        for (name, work) in [("mix", mix as fn(&Shared)), ("draw", draw)] {
            let shared = shared.clone();
            match thread::Builder::new()
                .name(name.into())
                .spawn(move || work(&shared))
            {
                Ok(thread) => threads.push(thread),
                Err(error) => eprintln!("{name}: {error}"),
            }
        }
        Self {
            shared,
            threads,
            _output: output,
        }
    }

    /// Plays `document` from where the playhead is: an edit is heard and
    /// seen at once.
    pub fn set_document(&self, document: Document) {
        *lock(&self.shared.document) = Arc::new(document);
        self.shared.version.fetch_add(1, Ordering::AcqRel);
        let at = self.position();
        self.shared.clock.jump(at);
    }

    pub fn document(&self) -> Arc<Document> {
        self.shared.document()
    }

    pub fn play(&self) {
        let end = self.document().duration();
        let at = self.position();
        match self.shared.looping() {
            Some((from, to)) if at < from || at >= to => self.seek(from),
            None if at >= end - 1e-3 => self.seek(0.),
            _ => {},
        }
        self.shared.clock.pause(false);
    }

    pub fn pause(&self) {
        self.shared.clock.pause(true);
    }

    pub fn playing(&self) -> bool {
        !self.shared.clock.is_paused()
    }

    pub fn seek(&self, at: f64) {
        let end = self.document().duration();
        self.shared.clock.jump(at.clamp(0., end.max(0.)));
    }

    pub fn position(&self) -> f64 {
        self.shared.clock.now()
    }

    /// Plays `from .. to` over and over; `None` plays on to the end.
    pub fn set_loop(&self, range: Option<(f64, f64)>) {
        let range = range.filter(|(from, to)| to > from && *from >= 0.);
        *lock(&self.shared.looping) = range;
        // Sound mixed past the loop's end, or wrapped at an old one, goes.
        let at = self.position();
        match range {
            Some((from, to)) if at < from || at >= to => self.seek(from),
            _ => self.seek(at),
        }
    }

    pub fn looping(&self) -> Option<(f64, f64)> {
        self.shared.looping()
    }

    pub fn set_volume(&self, volume: f32) {
        self.shared.clock.set_volume(volume);
    }

    pub fn volume(&self) -> f32 {
        self.shared.clock.volume()
    }

    /// The preview's longer side, pixels.
    pub fn set_preview(&self, longest: u32) {
        self.shared
            .longest
            .store(longest.clamp(16, 7680), Ordering::Release);
        self.shared.version.fetch_add(1, Ordering::AcqRel);
    }

    /// Stops at the end, unless looping. Called often.
    pub fn tick(&self) {
        if !self.playing() || self.looping().is_some() {
            return;
        }
        let end = self.document().duration();
        if self.position() >= end - 1e-3 {
            self.pause();
            self.shared.clock.jump(end);
        }
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::Release);
        for thread in self.threads.drain(..) {
            let _ = thread.join();
        }
    }
}

/// Keeps `AHEAD` seconds of sound queued from the playhead on.
fn mix(shared: &Shared) {
    let clock = &shared.clock;
    let rate = f64::from(clock.rate());
    let mut mixer = Mixer::new(clock.rate(), clock.channels());
    // The generation mixed for, and the timeline time mixed up to.
    let mut place: Option<(u64, f64)> = None;
    let mut version = u64::MAX;
    while !shared.stop.load(Ordering::Acquire) {
        let (generation, now) = clock.position();
        if place.is_none_or(|(of, _)| of != generation) {
            place = Some((generation, now));
        }
        let seen = shared.version.load(Ordering::Acquire);
        if seen != version {
            version = seen;
            mixer.retry();
        }
        if clock.queued() >= AHEAD {
            thread::sleep(Duration::from_millis(4));
            continue;
        }
        let document = shared.document();
        let Some((_, mut cursor)) = place else {
            continue;
        };
        let looping = shared.looping();
        if let Some((from, to)) = looping
            && cursor >= to - 1e-9
        {
            cursor = from;
        }
        let limit = looping.map_or_else(|| document.duration(), |(_, to)| to);
        if cursor >= limit - 1e-9 {
            thread::sleep(Duration::from_millis(4));
            continue;
        }
        let frames = (((limit - cursor) * rate).ceil() as usize).clamp(1, CHUNK);
        let samples = mixer.mix(&document, cursor, frames);
        if clock.push(generation, cursor, &samples) {
            place = Some((generation, cursor + frames as f64 / rate));
        }
    }
}

/// Draws the frame at the playhead whenever it changes.
fn draw(shared: &Shared) {
    let mut compositor = Compositor::new(2, 2);
    let mut ring: Option<(Writer, usize)> = None;
    // What was drawn last: generation, version, frame and size.
    let mut drawn = (u64::MAX, u64::MAX, i64::MIN, (0, 0));
    while !shared.stop.load(Ordering::Acquire) {
        let (generation, now) = shared.clock.position();
        let version = shared.version.load(Ordering::Acquire);
        let document = shared.document();
        let fps = if document.fps > 0. {
            document.fps
        } else {
            25.
        };
        let end = document.duration();
        let mut frame = (now * fps + 1e-6).floor() as i64;
        // At the very end, the last frame stays.
        if end > 0. && frame as f64 / fps >= end {
            frame = ((end * fps).ceil() as i64 - 1).max(0);
        }
        let longest = shared.longest.load(Ordering::Acquire);
        let size = preview_size(document.width, document.height, longest);
        let wanted = (generation, version, frame, size);
        if wanted == drawn {
            thread::sleep(Duration::from_millis(2));
            continue;
        }
        if (generation, version) == (drawn.0, drawn.1) && frame > drawn.2 + 1 {
            shared
                .skipped
                .fetch_add((frame - drawn.2 - 1) as u64, Ordering::Relaxed);
        }
        if version != drawn.1 {
            compositor.retry();
        }
        drawn = wanted;
        let canvas = compositor.draw(&document, frame as f64 / fps, size.0, size.1);
        let bytes = canvas.pixels.len();
        if ring.as_ref().is_none_or(|(_, room)| *room < bytes) {
            // The old ring goes first: the name is reused.
            ring = None;
            match Writer::create(&shared.ring, SLOTS, bytes) {
                Ok(writer) => ring = Some((writer, bytes)),
                Err(error) => {
                    eprintln!("frame ring: {error}");
                    thread::sleep(Duration::from_millis(100));
                    continue;
                },
            }
        }
        if let Some((writer, _)) = &mut ring {
            match writer.write(
                canvas.width,
                canvas.height,
                Format::Rgba8,
                Pattern::Rggb,
                epoch_nanos(),
                &canvas.pixels,
            ) {
                Ok(_) => {
                    shared.written.fetch_add(1, Ordering::Relaxed);
                    *lock(&shared.size) = (canvas.width, canvas.height);
                },
                Err(error) => eprintln!("frame ring: {error}"),
            }
        }
    }
}

fn epoch_nanos() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_nanos() as u64)
}
