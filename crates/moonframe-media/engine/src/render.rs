//! A document's picture and sound at a moment: the compositor and the
//! mixer, which playing and exporting share. Each keeps a reader per track
//! and file, so clips that follow each other on a track read on, and drops
//! the ones it hasn't used for a while.

use {
    crate::{audio::AudioSource, video::VideoSource},
    moonframe_edit::Document,
    moonframe_media::{
        picture::{Canvas, fit},
        timeline,
    },
    std::collections::HashMap,
};

/// Uses without needing a reader after which it is dropped.
const UNUSED: u64 = 100;

/// A reader of each kind, by track and file, and when it was last used.
struct Readers<T> {
    open: HashMap<(String, String), (T, u64)>,
    /// Files that would not open, so they aren't tried each frame.
    failed: HashMap<String, String>,
    uses: u64,
}

impl<T> Readers<T> {
    fn new() -> Self {
        Self {
            open: HashMap::new(),
            failed: HashMap::new(),
            uses: 0,
        }
    }

    fn get(
        &mut self,
        track: &str,
        path: &str,
        open: impl FnOnce(&str) -> Result<T, String>,
    ) -> Option<&mut T> {
        if self.failed.contains_key(path) {
            return None;
        }
        let key = (track.to_owned(), path.to_owned());
        if !self.open.contains_key(&key) {
            match open(path) {
                Ok(reader) => {
                    self.open.insert(key.clone(), (reader, self.uses));
                },
                Err(error) => {
                    eprintln!("{error}");
                    self.failed.insert(path.to_owned(), error);
                    return None;
                },
            }
        }
        let uses = self.uses;
        self.open.get_mut(&key).map(|(reader, used)| {
            *used = uses;
            reader
        })
    }

    /// Ends a use: drops the readers left unused too long.
    fn done(&mut self) {
        self.uses += 1;
        let now = self.uses;
        self.open.retain(|_, (_, used)| now - *used < UNUSED);
    }

    /// Tries files that failed again: one may be there now.
    fn retry(&mut self) {
        self.failed.clear();
    }
}

/// Draws a document's frames.
pub struct Compositor {
    readers: Readers<VideoSource>,
    pub canvas: Canvas,
}

impl Compositor {
    pub fn new(width: u32, height: u32) -> Self {
        Self {
            readers: Readers::new(),
            canvas: Canvas::new(width, height),
        }
    }

    /// Draws `document` at `at` into the canvas, at `width` by `height`.
    pub fn draw(&mut self, document: &Document, at: f64, width: u32, height: u32) -> &Canvas {
        if (self.canvas.width, self.canvas.height) != (width, height) {
            self.canvas = Canvas::new(width, height);
        } else {
            self.canvas.clear();
        }
        for layer in timeline::layers(document, at) {
            let Some(source) = self.readers.get(layer.track, layer.path, VideoSource::open) else {
                continue;
            };
            let (source_width, source_height) = source.size();
            let rect = fit(source_width, source_height, width, height);
            match source.rgba_at(layer.source, rect.width, rect.height) {
                Ok(Some(frame)) => {
                    self.canvas
                        .lay(rect, frame.data(0), frame.stride(0), layer.opacity)
                },
                Ok(None) => {},
                Err(error) => eprintln!("{}: {error}", layer.path),
            }
        }
        self.readers.done();
        &self.canvas
    }

    pub fn retry(&mut self) {
        self.readers.retry();
    }
}

/// Mixes a document's sound.
pub struct Mixer {
    readers: Readers<AudioSource>,
    rate: u32,
    channels: u16,
    scratch: Vec<f32>,
}

impl Mixer {
    pub fn new(rate: u32, channels: u16) -> Self {
        Self {
            readers: Readers::new(),
            rate,
            channels,
            scratch: Vec::new(),
        }
    }

    /// `frames` frames of `document`'s sound from `at`, interleaved.
    pub fn mix(&mut self, document: &Document, at: f64, frames: usize) -> Vec<f32> {
        let channels = usize::from(self.channels);
        let mut out = vec![0f32; frames * channels];
        let rate = f64::from(self.rate);
        let to = at + frames as f64 / rate;
        let (mix_rate, mix_channels) = (self.rate, self.channels);
        for span in timeline::spans(document, at, to) {
            let first = (((span.at - at) * rate).round() as usize).min(frames);
            let last = (((span.at + span.length - at) * rate).round() as usize).min(frames);
            let count = last.saturating_sub(first);
            if count == 0 {
                continue;
            }
            let Some(source) = self.readers.get(span.track, span.path, |path| {
                AudioSource::open(path, mix_rate, mix_channels)
            }) else {
                continue;
            };
            self.scratch.clear();
            if let Err(error) = source.read(span.source, count, &mut self.scratch) {
                eprintln!("{}: {error}", span.path);
                continue;
            }
            let (from, step) = (span.gain.0, (span.gain.1 - span.gain.0) / count as f32);
            for (i, frame) in self.scratch.chunks(channels).enumerate() {
                let gain = from + step * i as f32;
                let at = (first + i) * channels;
                for (slot, sample) in out[at..at + channels].iter_mut().zip(frame) {
                    *slot += sample * gain;
                }
            }
        }
        for sample in &mut out {
            *sample = sample.clamp(-1., 1.);
        }
        self.readers.done();
        out
    }

    pub fn retry(&mut self) {
        self.readers.retry();
    }
}
