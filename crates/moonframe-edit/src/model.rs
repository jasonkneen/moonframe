//! What an edit says: the sequence's format, the media it uses, its tracks
//! of clips and its markers. Plain data that reads and writes the JSON in
//! `plans/cutaway.md`; keys it does not know are kept, so an app can carry
//! its own beside them.
//!
//! Times are seconds. A clip occupies `start .. start + duration` of its
//! track; a media clip reads its source from `in`.

use {
    serde::{Deserialize, Serialize},
    serde_json::{Map, Value},
    std::collections::BTreeMap,
};

/// The keys a type does not name, kept as they came.
pub type Extra = Map<String, Value>;

/// A whole edit: one sequence.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Document {
    #[serde(default = "version")]
    pub version: u32,
    #[serde(default)]
    pub name: String,
    /// Frames per second; every time an operation sets is snapped to them.
    #[serde(default = "fps")]
    pub fps: f64,
    #[serde(default = "width")]
    pub width: u32,
    #[serde(default = "height")]
    pub height: u32,
    #[serde(default = "sample_rate")]
    pub sample_rate: u32,
    /// The sources clips read, by id.
    #[serde(default)]
    pub media: BTreeMap<String, Media>,
    /// Top to bottom as drawn. Video composites bottom up (V1 under V2),
    /// titles and captions over all of it.
    #[serde(default)]
    pub tracks: Vec<Track>,
    #[serde(default)]
    pub markers: Vec<Marker>,
    #[serde(flatten)]
    pub extra: Extra,
}

fn version() -> u32 {
    1
}
fn fps() -> f64 {
    25.0
}
fn width() -> u32 {
    1920
}
fn height() -> u32 {
    1080
}
fn sample_rate() -> u32 {
    48_000
}

impl Default for Document {
    fn default() -> Self {
        Self {
            version: version(),
            name: String::new(),
            fps: fps(),
            width: width(),
            height: height(),
            sample_rate: sample_rate(),
            media: BTreeMap::new(),
            tracks: Vec::new(),
            markers: Vec::new(),
            extra: Extra::new(),
        }
    }
}

impl Document {
    /// Reads a document from JSON.
    pub fn from_json(text: &str) -> Result<Self, String> {
        serde_json::from_str(text).map_err(|e| format!("not an edit document: {e}"))
    }

    /// Reads a document from a JSON value (a Luau table, as the host hands
    /// it over). Luau has one kind of table, so an empty one comes as a
    /// list; where the document has a map, an empty list reads as one.
    pub fn from_value(mut value: Value) -> Result<Self, String> {
        loosen(&mut value);
        serde_json::from_value(value).map_err(|e| format!("not an edit document: {e}"))
    }

    pub fn to_value(&self) -> Value {
        serde_json::to_value(self).unwrap_or(Value::Null)
    }

    pub fn to_json_pretty(&self) -> String {
        serde_json::to_string_pretty(self).unwrap_or_default()
    }

    /// Where the last clip ends: the sequence's length.
    pub fn duration(&self) -> f64 {
        self.tracks
            .iter()
            .flat_map(|track| track.clips.iter().map(Clip::end))
            .fold(0.0, f64::max)
    }

    pub fn track(&self, id: &str) -> Option<&Track> {
        self.tracks.iter().find(|track| track.id == id)
    }

    pub fn track_index(&self, id: &str) -> Option<usize> {
        self.tracks.iter().position(|track| track.id == id)
    }

    /// A clip and the index of its track, by the clip's id.
    pub fn clip(&self, id: &str) -> Option<(usize, &Clip)> {
        self.tracks.iter().enumerate().find_map(|(t, track)| {
            track
                .clips
                .iter()
                .find(|clip| clip.id == id)
                .map(|clip| (t, clip))
        })
    }

    /// Where a clip is: its track's index and its own.
    pub fn locate(&self, id: &str) -> Option<(usize, usize)> {
        self.tracks.iter().enumerate().find_map(|(t, track)| {
            track
                .clips
                .iter()
                .position(|clip| clip.id == id)
                .map(|c| (t, c))
        })
    }

    /// The clips that share `link` with the clip `id`, itself included.
    pub fn linked(&self, id: &str) -> Vec<String> {
        let Some((_, clip)) = self.clip(id) else {
            return Vec::new();
        };
        let Some(link) = clip.link.as_deref() else {
            return vec![clip.id.clone()];
        };
        self.tracks
            .iter()
            .flat_map(|track| track.clips.iter())
            .filter(|c| c.link.as_deref() == Some(link))
            .map(|c| c.id.clone())
            .collect()
    }

    /// The clip on `track` under time `at`, if any.
    pub fn clip_at(&self, track: &str, at: f64) -> Option<&Clip> {
        self.track(track)?
            .clips
            .iter()
            .find(|clip| clip.start <= at && at < clip.end())
    }

    /// `t` on the nearest frame.
    pub fn snap(&self, t: f64) -> f64 {
        if self.fps > 0.0 {
            (t * self.fps).round() / self.fps
        } else {
            t
        }
    }

    /// One frame, in seconds.
    pub fn frame(&self) -> f64 {
        if self.fps > 0.0 {
            1.0 / self.fps
        } else {
            0.04
        }
    }

    /// An id no clip, track or marker has yet, starting with `prefix`.
    pub fn fresh_id(&self, prefix: &str) -> String {
        let taken = |id: &str| {
            self.tracks
                .iter()
                .any(|track| track.id == id || track.clips.iter().any(|clip| clip.id == id))
                || self.markers.iter().any(|marker| marker.id == id)
        };
        (1..)
            .map(|n| format!("{prefix}{n}"))
            .find(|id| !taken(id))
            .unwrap_or_else(|| prefix.to_owned())
    }

    /// What is wrong with the document, if anything: ids not unique, clips
    /// overlapping on a track, lengths not positive, a clip naming media
    /// the document does not have or reading past its end.
    pub fn problems(&self) -> Vec<String> {
        let mut problems = Vec::new();
        let mut ids = std::collections::HashSet::new();
        for track in &self.tracks {
            if !ids.insert(track.id.as_str()) {
                problems.push(format!("two tracks or clips are called `{}`", track.id));
            }
            let mut clips: Vec<&Clip> = track.clips.iter().collect();
            clips.sort_by(|a, b| a.start.total_cmp(&b.start));
            for pair in clips.windows(2) {
                if let [a, b] = pair
                    && b.start < a.end() - EPSILON
                {
                    problems.push(format!(
                        "on {}, `{}` ({:.2}–{:.2}) overlaps `{}` from {:.2}",
                        track.id,
                        a.id,
                        a.start,
                        a.end(),
                        b.id,
                        b.start
                    ));
                }
            }
            for clip in &track.clips {
                if !ids.insert(clip.id.as_str()) {
                    problems.push(format!("two tracks or clips are called `{}`", clip.id));
                }
                if !clip.start.is_finite() || !clip.duration.is_finite() {
                    problems.push(format!("`{}` has a time that is not a number", clip.id));
                } else if clip.duration <= 0.0 {
                    problems.push(format!("`{}` has no length", clip.id));
                }
                if clip.start < -EPSILON {
                    problems.push(format!("`{}` starts before 0", clip.id));
                }
                if let Some(media) = &clip.media {
                    match self.media.get(media) {
                        None => problems.push(format!(
                            "`{}` reads `{media}`, which is not in media",
                            clip.id
                        )),
                        Some(m) => {
                            let from = clip.source_in();
                            if from < -EPSILON {
                                problems.push(format!(
                                    "`{}` reads `{media}` before its start",
                                    clip.id
                                ));
                            }
                            if let Some(length) = m.duration
                                && from + clip.duration > length + EPSILON
                            {
                                problems.push(format!(
                                    "`{}` reads `{media}` to {:.2}, past its end at {length:.2}",
                                    clip.id,
                                    from + clip.duration
                                ));
                            }
                        },
                    }
                }
            }
        }
        problems
    }
}

/// Empty lists where the document has maps (`media`, a clip's `color`,
/// an operation's `props`) made maps, as Luau sends `{}` as a list.
pub(crate) fn loosen(value: &mut Value) {
    let empty_list = |v: &Value| v.as_array().is_some_and(Vec::is_empty);
    if let Value::Object(map) = value {
        for key in ["media", "color", "props"] {
            if map.get(key).is_some_and(empty_list) {
                map.insert(key.to_owned(), Value::Object(Map::new()));
            }
        }
        for (_, child) in map.iter_mut() {
            loosen(child);
        }
    } else if let Value::Array(items) = value {
        for item in items {
            loosen(item);
        }
    }
}

/// How close two times may be and still count as the same.
pub const EPSILON: f64 = 1e-6;

/// A source file clips read.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Media {
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Seconds; unknown until the engine has probed it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fps: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub height: Option<u32>,
    #[serde(default)]
    pub video: bool,
    #[serde(default)]
    pub audio: bool,
    #[serde(flatten)]
    pub extra: Extra,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TrackKind {
    // keep-sorted start
    Audio,
    Caption,
    Title,
    #[default]
    Video,
    // keep-sorted end
}

impl TrackKind {
    /// Whether its clips are made here from text rather than read from
    /// media.
    pub fn generated(self) -> bool {
        matches!(self, Self::Caption | Self::Title)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Track {
    pub id: String,
    #[serde(default)]
    pub kind: TrackKind,
    #[serde(default)]
    pub name: String,
    #[serde(default, skip_serializing_if = "is_false")]
    pub muted: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub hidden: bool,
    /// Operations leave a locked track alone, ripples included.
    #[serde(default, skip_serializing_if = "is_false")]
    pub locked: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gain_db: Option<f64>,
    /// In time order once an operation has touched the track.
    #[serde(default)]
    pub clips: Vec<Clip>,
    #[serde(flatten)]
    pub extra: Extra,
}

impl Track {
    pub fn new(id: impl Into<String>, kind: TrackKind, name: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            kind,
            name: name.into(),
            ..Self::default()
        }
    }

    pub(crate) fn sort(&mut self) {
        self.clips.sort_by(|a, b| a.start.total_cmp(&b.start));
    }

    /// The first clip other than `except` that overlaps `from .. to`.
    pub fn overlapping(&self, from: f64, to: f64, except: &[String]) -> Option<&Clip> {
        self.clips.iter().find(|clip| {
            !except.contains(&clip.id) && clip.start < to - EPSILON && from < clip.end() - EPSILON
        })
    }
}

fn is_false(value: &bool) -> bool {
    !*value
}

/// A piece of a track: a stretch of media, or a title or caption's text.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Clip {
    pub id: String,
    /// Where it begins on its track.
    pub start: f64,
    pub duration: f64,
    /// The media it reads; none for titles and captions.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub media: Option<String>,
    /// Where in its media it reads from.
    #[serde(default, rename = "in", skip_serializing_if = "Option::is_none")]
    pub source: Option<f64>,
    /// A title's or caption's words.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    /// What the timeline labels it with; else its media's name or text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Clips sharing a link move, trim and split together.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub link: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gain_db: Option<f64>,
    /// Gain over the clip, for ducking: points at clip-relative seconds.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub gain: Vec<GainPoint>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fade_in: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fade_out: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<Color>,
    #[serde(flatten)]
    pub extra: Extra,
}

impl Clip {
    /// A stretch of `media` from `source`, at `start` on its track.
    pub fn media(
        id: impl Into<String>,
        media: impl Into<String>,
        start: f64,
        source: f64,
        duration: f64,
    ) -> Self {
        Self {
            id: id.into(),
            start,
            duration,
            media: Some(media.into()),
            source: Some(source),
            ..Self::default()
        }
    }

    /// A title or caption of `text`.
    pub fn text(id: impl Into<String>, text: impl Into<String>, start: f64, duration: f64) -> Self {
        Self {
            id: id.into(),
            start,
            duration,
            text: Some(text.into()),
            ..Self::default()
        }
    }

    pub fn end(&self) -> f64 {
        self.start + self.duration
    }

    /// Where in its media it reads from (0 when unset).
    pub fn source_in(&self) -> f64 {
        self.source.unwrap_or(0.0)
    }

    /// What to call it: its name, its text, or its media's id.
    pub fn label(&self) -> &str {
        self.name
            .as_deref()
            .or(self.text.as_deref())
            .or(self.media.as_deref())
            .unwrap_or(&self.id)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct GainPoint {
    pub at: f64,
    pub db: f64,
}

/// A grade, in the units an engine applies: kelvin offset for
/// `temperature`, stops for `exposure`, the rest -100 to 100.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Color {
    // keep-sorted start
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub contrast: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exposure: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub highlights: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub saturation: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shadows: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub temperature: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tint: Option<f64>,
    // keep-sorted end
    #[serde(flatten)]
    pub extra: Extra,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Marker {
    pub id: String,
    pub at: f64,
    #[serde(default)]
    pub label: String,
    /// A theme tone: accent, success, warning or danger.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tone: Option<String>,
    #[serde(flatten)]
    pub extra: Extra,
}
