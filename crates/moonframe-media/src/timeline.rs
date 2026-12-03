//! What a document shows and sounds at a moment, for an engine to decode
//! and draw: no media is read here.
//!
//! - Video tracks composite bottom up: the last video track listed is at
//!   the bottom (V1 under V2, as the timeline draws V2 above V1). Hidden
//!   ones show nothing. A clip's fades are its opacity.
//! - Audio tracks sound; muted ones don't. A clip's level is its track's
//!   `gain_db`, its own `gain_db`, its `gain` points (clip-relative
//!   seconds, interpolated in dB) and its fades. Video tracks carry no
//!   sound: a take's sound is the linked clip on an audio track.
//! - Titles and captions are not drawn yet.

use moonframe_edit::{Clip, Document, TrackKind, model::GainPoint};

/// A clip's picture at a moment: what to decode and how to lay it.
#[derive(Clone, Debug, PartialEq)]
pub struct Layer<'a> {
    pub track: &'a str,
    pub clip: &'a str,
    /// The file to read.
    pub path: &'a str,
    /// Where in the file, seconds.
    pub source: f64,
    /// 0 to 1, from the clip's fades.
    pub opacity: f32,
}

/// The pictures at `at`, bottom first.
pub fn layers(document: &Document, at: f64) -> Vec<Layer<'_>> {
    document
        .tracks
        .iter()
        .rev()
        .filter(|track| track.kind == TrackKind::Video && !track.hidden)
        .filter_map(|track| {
            let clip = track
                .clips
                .iter()
                .find(|clip| clip.start <= at && at < clip.end())?;
            let path = path(document, clip)?;
            let opacity = fade(clip, at - clip.start) as f32;
            (opacity > 0.).then(|| Layer {
                track: &track.id,
                clip: &clip.id,
                path,
                source: clip.source_in() + (at - clip.start),
                opacity,
            })
        })
        .collect()
}

/// A stretch of one clip's sound within a span of the timeline.
#[derive(Clone, Debug, PartialEq)]
pub struct Span<'a> {
    pub track: &'a str,
    pub clip: &'a str,
    pub path: &'a str,
    /// Where it begins on the timeline, seconds (within the span asked).
    pub at: f64,
    /// How long it lasts, seconds.
    pub length: f64,
    /// Where in the file it begins, seconds.
    pub source: f64,
    /// The linear gain at its start and its end; in between, a straight
    /// line is close enough over the few milliseconds a span lasts.
    pub gain: (f32, f32),
}

/// The sound to mix for `from .. to` of the timeline.
pub fn spans(document: &Document, from: f64, to: f64) -> Vec<Span<'_>> {
    let mut spans = Vec::new();
    for track in &document.tracks {
        if track.kind != TrackKind::Audio || track.muted {
            continue;
        }
        let track_db = track.gain_db.unwrap_or(0.);
        for clip in &track.clips {
            let (start, end) = (clip.start.max(from), clip.end().min(to));
            if end <= start {
                continue;
            }
            let Some(path) = path(document, clip) else {
                continue;
            };
            let level = |t: f64| gain(clip, track_db, t - clip.start) as f32;
            spans.push(Span {
                track: &track.id,
                clip: &clip.id,
                path,
                at: start,
                length: end - start,
                source: clip.source_in() + (start - clip.start),
                gain: (level(start), level(end)),
            });
        }
    }
    spans
}

/// The file a media clip reads, if the document has its media.
fn path<'a>(document: &'a Document, clip: &Clip) -> Option<&'a str> {
    let media = document.media.get(clip.media.as_deref()?)?;
    (!media.path.is_empty()).then_some(media.path.as_str())
}

/// The linear gain of `clip` at `offset` seconds into it.
pub fn gain(clip: &Clip, track_db: f64, offset: f64) -> f64 {
    let db = track_db + clip.gain_db.unwrap_or(0.) + envelope(&clip.gain, offset);
    decibels(db) * fade(clip, offset)
}

/// `db` as a linear amplitude.
pub fn decibels(db: f64) -> f64 {
    10f64.powf(db / 20.)
}

/// The dB the `points` give at `offset`: the nearest point's before the
/// first and after the last, a straight line in dB between two.
pub fn envelope(points: &[GainPoint], offset: f64) -> f64 {
    let mut sorted: Vec<GainPoint> = points.to_vec();
    sorted.sort_by(|a, b| a.at.total_cmp(&b.at));
    let (Some(first), Some(last)) = (sorted.first(), sorted.last()) else {
        return 0.;
    };
    if offset <= first.at {
        return first.db;
    }
    if offset >= last.at {
        return last.db;
    }
    sorted
        .windows(2)
        .find_map(|pair| match pair {
            [a, b] if a.at <= offset && offset <= b.at => {
                let span = b.at - a.at;
                Some(if span <= 0. {
                    b.db
                } else {
                    a.db + (b.db - a.db) * (offset - a.at) / span
                })
            },
            _ => None,
        })
        .unwrap_or(last.db)
}

/// 0 to 1: how far in from its fades the clip is at `offset`.
pub fn fade(clip: &Clip, offset: f64) -> f64 {
    let ramp = |length: Option<f64>, distance: f64| match length {
        Some(length) if length > 0. => (distance / length).clamp(0., 1.),
        _ => 1.,
    };
    ramp(clip.fade_in, offset).min(ramp(clip.fade_out, clip.duration - offset))
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use {
        super::*,
        moonframe_edit::{Media, Track},
    };

    fn document() -> Document {
        let mut document = Document::default();
        for (id, path) in [("m1", "/a.mov"), ("m2", "/b.mov")] {
            document.media.insert(id.into(), Media {
                path: path.into(),
                ..Media::default()
            });
        }
        let mut v2 = Track::new("V2", TrackKind::Video, "Overlay");
        v2.clips.push(Clip::media("o1", "m2", 2., 0., 2.));
        let mut v1 = Track::new("V1", TrackKind::Video, "Camera");
        v1.clips.push(Clip::media("v1", "m1", 0., 10., 5.));
        let mut a1 = Track::new("A1", TrackKind::Audio, "Voice");
        a1.clips.push(Clip::media("a1", "m1", 0., 10., 5.));
        document.tracks = vec![v2, v1, a1];
        document
    }

    #[test]
    fn video_composites_bottom_up_from_the_last_track_listed() {
        let document = document();
        let at = |t| {
            layers(&document, t)
                .iter()
                .map(|l| l.clip.to_owned())
                .collect::<Vec<_>>()
        };
        assert_eq!(at(1.), ["v1"]);
        assert_eq!(at(3.), ["v1", "o1"]);
        assert_eq!(at(4.), ["v1"], "a clip ends where the next moment starts");
        assert!(at(6.).is_empty());
        let layer = &layers(&document, 3.)[0];
        assert_eq!((layer.path, layer.source), ("/a.mov", 13.));
    }

    #[test]
    fn hidden_tracks_show_nothing_and_fades_are_opacity() {
        let mut document = document();
        document.tracks[1].clips[0].fade_in = Some(1.);
        assert!((layers(&document, 0.5)[0].opacity - 0.5).abs() < 1e-6);
        document.tracks[1].hidden = true;
        assert!(layers(&document, 1.).is_empty());
    }

    #[test]
    fn spans_cut_at_clip_edges_and_skip_muted_tracks() {
        let mut document = document();
        let spans_at = |document: &Document| {
            spans(document, 4.9, 5.1)
                .iter()
                .map(|s| (s.clip.to_owned(), s.at, s.length, s.source))
                .collect::<Vec<_>>()
        };
        let found = spans_at(&document);
        assert_eq!(found.len(), 1);
        let (clip, at, length, source) = &found[0];
        assert_eq!(clip, "a1");
        assert!((at - 4.9).abs() < 1e-9 && (length - 0.1).abs() < 1e-9);
        assert!((source - 14.9).abs() < 1e-9);
        document.tracks[2].muted = true;
        assert!(spans_at(&document).is_empty());
    }

    #[test]
    fn gain_adds_track_clip_and_points_in_db() {
        let mut document = document();
        document.tracks[2].gain_db = Some(-6.);
        let clip = &mut document.tracks[2].clips[0];
        clip.gain_db = Some(6.);
        clip.gain = vec![GainPoint { at: 1., db: 0. }, GainPoint { at: 3., db: -20. }];
        let span = &spans(&document, 0., 0.5)[0];
        assert!((span.gain.0 - 1.).abs() < 1e-6, "{:?}", span.gain);
        let middle = gain(&document.tracks[2].clips[0], -6., 2.);
        assert!((middle - decibels(-10.)).abs() < 1e-9);
        let after = gain(&document.tracks[2].clips[0], -6., 4.);
        assert!((after - decibels(-20.)).abs() < 1e-9);
    }

    #[test]
    fn fades_reach_silence_at_the_clip_edges() {
        let mut clip = Clip::media("a", "m", 0., 0., 4.);
        clip.fade_in = Some(1.);
        clip.fade_out = Some(2.);
        assert_eq!(fade(&clip, 0.), 0.);
        assert!((fade(&clip, 0.5) - 0.5).abs() < 1e-9);
        assert_eq!(fade(&clip, 2.), 1.);
        assert!((fade(&clip, 3.) - 0.5).abs() < 1e-9);
        assert_eq!(fade(&clip, 4.), 0.);
    }

    #[test]
    fn clips_reading_unknown_media_are_left_out() {
        let mut document = document();
        document.media.clear();
        assert!(layers(&document, 1.).is_empty());
        assert!(spans(&document, 0., 1.).is_empty());
    }
}
