//! Operations on a document: what a user's drag, an agent's tool call and a
//! script all say to change an edit. Each is plain data (JSON with an `op`
//! key), snaps the times it sets to the sequence's frames, and either
//! applies whole or leaves the document as it was, saying why.
//!
//! Applying returns the inverse, an [`Op::Restore`] of what the operation
//! touched, so [`Editor`](crate::Editor) can undo it.

// keep-sorted start
mod cut;
mod set;
// keep-sorted end

use {
    crate::model::{Clip, Document, EPSILON, Extra, Marker, Media, Track},
    serde::{Deserialize, Serialize},
    std::collections::BTreeMap,
};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum Op {
    /// Puts `clip` on `track`. With `ripple`, the clips from its start on
    /// make room; else it must land in a gap. An empty id gets a fresh one.
    Insert {
        track: String,
        clip: Box<Clip>,
        #[serde(default)]
        ripple: bool,
    },
    /// Takes a clip and those linked to it away; with `ripple`, what
    /// follows on their tracks closes the gap.
    Remove {
        clip: String,
        #[serde(default)]
        ripple: bool,
    },
    /// Moves a clip to `start` (and to `track`, of the same kind), and
    /// those linked to it by as much.
    Move {
        clip: String,
        start: f64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        track: Option<String>,
    },
    /// Moves one edge of a clip (and of those linked to it) to the
    /// sequence time `to`. With `ripple`, what follows moves with it.
    Trim {
        clip: String,
        edge: Edge,
        to: f64,
        #[serde(default)]
        ripple: bool,
    },
    /// Cuts a clip (and those linked to it) in two at the sequence time
    /// `at`.
    Split { clip: String, at: f64 },
    /// Takes the time `from .. to` out of the sequence: what lies in it
    /// goes, what straddles it is trimmed (or cut in two), and what follows
    /// moves up. On `tracks` only, when given; locked tracks never.
    CutRange {
        from: f64,
        to: f64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tracks: Option<Vec<String>>,
    },
    /// Sets a clip's properties (`text`, `gain_db`, `color`, `name`, …);
    /// `null` removes one. Its id stays.
    Set { clip: String, props: Extra },
    /// Sets a track's properties (`name`, `muted`, `hidden`, `locked`,
    /// `gain_db`, …), its id and clips aside.
    SetTrack { track: String, props: Extra },
    /// Adds a track at `index` (else last).
    AddTrack {
        track: Box<Track>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        index: Option<usize>,
    },
    /// Removes a track and its clips.
    RemoveTrack { track: String },
    /// Adds a marker, or replaces the one with its id.
    Mark { marker: Marker },
    /// Removes a marker.
    Unmark { id: String },
    /// Adds a source clips can read, or replaces the one with its id (an
    /// empty id gets a fresh one).
    AddMedia {
        #[serde(default)]
        id: String,
        media: Box<Media>,
    },
    /// Removes a source no clip reads.
    RemoveMedia { id: String },
    /// Puts back tracks, markers and media as they were: an undo.
    Restore {
        tracks: Vec<Track>,
        markers: Vec<Marker>,
        #[serde(default)]
        media: BTreeMap<String, Media>,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Edge {
    End,
    Start,
}

impl Op {
    /// A line saying what it does, for a list of changes.
    pub fn summary(&self) -> String {
        match self {
            Self::Insert { track, clip, .. } => {
                format!(
                    "Add {} on {track} at {}",
                    quote(clip.label()),
                    time(clip.start)
                )
            },
            Self::Remove { clip, ripple } => {
                format!(
                    "Remove {clip}{}",
                    if *ripple {
                        ", closing the gap"
                    } else {
                        ""
                    }
                )
            },
            Self::Move { clip, start, track } => match track {
                Some(track) => format!("Move {clip} to {track} at {}", time(*start)),
                None => format!("Move {clip} to {}", time(*start)),
            },
            Self::Trim { clip, edge, to, .. } => {
                let edge = if *edge == Edge::Start {
                    "start"
                } else {
                    "end"
                };
                format!("Trim the {edge} of {clip} to {}", time(*to))
            },
            Self::Split { clip, at } => format!("Split {clip} at {}", time(*at)),
            Self::CutRange { from, to, .. } => {
                format!("Cut {}–{} ({:.1} s)", time(*from), time(*to), to - from)
            },
            Self::Set { clip, props } => format!("Set {} on {clip}", keys(props)),
            Self::SetTrack { track, props } => format!("Set {} on {track}", keys(props)),
            Self::AddTrack { track, .. } => format!("Add track {}", track.id),
            Self::RemoveTrack { track } => format!("Remove track {track}"),
            Self::Mark { marker } => {
                format!("Mark {} at {}", quote(&marker.label), time(marker.at))
            },
            Self::Unmark { id } => format!("Remove marker {id}"),
            Self::AddMedia { media, .. } => format!(
                "Add {}",
                quote(media.name.as_deref().unwrap_or(&media.path))
            ),
            Self::RemoveMedia { id } => format!("Remove media {id}"),
            Self::Restore { .. } => "Restore".to_owned(),
        }
    }
}

fn quote(text: &str) -> String {
    let short: String = text.chars().take(32).collect();
    if short.len() < text.len() {
        format!("“{short}…”")
    } else {
        format!("“{short}”")
    }
}

/// Seconds as `m:ss.ff`.
pub fn time(t: f64) -> String {
    let t = t.max(0.0);
    let minutes = (t / 60.0).floor();
    format!("{}:{:05.2}", minutes as u64, t - minutes * 60.0)
}

fn keys(props: &Extra) -> String {
    props
        .keys()
        .map(String::as_str)
        .collect::<Vec<_>>()
        .join(", ")
}

/// Operations from JSON: one, or a list of them, as a Luau table or an
/// agent's tool call gives them.
pub fn from_value(mut value: serde_json::Value) -> Result<Vec<Op>, String> {
    crate::model::loosen(&mut value);
    let list = match value {
        serde_json::Value::Array(items) => items,
        one => vec![one],
    };
    list.into_iter()
        .enumerate()
        .map(|(n, op)| serde_json::from_value(op).map_err(|e| format!("operation {}: {e}", n + 1)))
        .collect()
}

/// Applies `op` to `doc`, returning its inverse. On an error `doc` is as
/// it was.
pub fn apply(doc: &mut Document, op: &Op) -> Result<Op, String> {
    apply_all(doc, std::slice::from_ref(op))
}

/// Applies `ops` in order, all or none, returning one inverse for them.
pub fn apply_all(doc: &mut Document, ops: &[Op]) -> Result<Op, String> {
    let inverse = Op::Restore {
        tracks: doc.tracks.clone(),
        markers: doc.markers.clone(),
        media: doc.media.clone(),
    };
    let before = doc.problems();
    let mut work = doc.clone();
    for (n, op) in ops.iter().enumerate() {
        let said = |e: String| {
            if ops.len() > 1 {
                format!("operation {} ({}): {e}", n + 1, op.summary())
            } else {
                e
            }
        };
        one(&mut work, op).map_err(said)?;
        for track in &mut work.tracks {
            track.sort();
        }
        let new: Vec<String> = work
            .problems()
            .into_iter()
            .filter(|p| !before.contains(p))
            .collect();
        if !new.is_empty() {
            return Err(said(new.join("; ")));
        }
    }
    *doc = work;
    Ok(inverse)
}

fn one(doc: &mut Document, op: &Op) -> Result<(), String> {
    match op {
        Op::Insert {
            track,
            clip,
            ripple,
        } => insert(doc, track, clip, *ripple),
        Op::Remove { clip, ripple } => remove(doc, clip, *ripple),
        Op::Move { clip, start, track } => move_clip(doc, clip, *start, track.as_deref()),
        Op::Trim {
            clip,
            edge,
            to,
            ripple,
        } => trim(doc, clip, *edge, *to, *ripple),
        Op::Split { clip, at } => cut::split(doc, clip, *at),
        Op::CutRange { from, to, tracks } => cut::cut_range(doc, *from, *to, tracks.as_deref()),
        Op::Set { clip, props } => set::clip(doc, clip, props),
        Op::SetTrack { track, props } => set::track(doc, track, props),
        Op::AddTrack { track, index } => add_track(doc, track, *index),
        Op::RemoveTrack { track } => {
            let t = track_index(doc, track)?;
            doc.tracks.remove(t);
            Ok(())
        },
        Op::Mark { marker } => {
            let mut marker = marker.clone();
            marker.at = doc.snap(marker.at.max(0.0));
            if marker.id.is_empty() {
                marker.id = doc.fresh_id("k");
            }
            match doc.markers.iter_mut().find(|m| m.id == marker.id) {
                Some(old) => *old = marker,
                None => doc.markers.push(marker),
            }
            doc.markers.sort_by(|a, b| a.at.total_cmp(&b.at));
            Ok(())
        },
        Op::Unmark { id } => {
            let before = doc.markers.len();
            doc.markers.retain(|m| &m.id != id);
            if doc.markers.len() == before {
                Err(format!("no marker `{id}`"))
            } else {
                Ok(())
            }
        },
        Op::AddMedia { id, media } => {
            let id = if id.is_empty() {
                fresh_media(doc)
            } else {
                id.clone()
            };
            doc.media.insert(id, (**media).clone());
            Ok(())
        },
        Op::RemoveMedia { id } => {
            if let Some(clip) = doc
                .tracks
                .iter()
                .flat_map(|t| &t.clips)
                .find(|c| c.media.as_deref() == Some(id))
            {
                return Err(format!("`{}` still reads {id}", clip.id));
            }
            doc.media
                .remove(id)
                .map(|_| ())
                .ok_or_else(|| format!("no media `{id}`"))
        },
        Op::Restore {
            tracks,
            markers,
            media,
        } => {
            doc.tracks = tracks.clone();
            doc.markers = markers.clone();
            doc.media = media.clone();
            Ok(())
        },
    }
}

fn fresh_media(doc: &Document) -> String {
    (1..)
        .map(|n| format!("m{n}"))
        .find(|id| !doc.media.contains_key(id))
        .unwrap_or_else(|| "m".to_owned())
}

pub(crate) fn track_index(doc: &Document, id: &str) -> Result<usize, String> {
    doc.track_index(id)
        .ok_or_else(|| format!("no track `{id}`"))
}

/// The track a clip is on, refusing a locked one.
pub(crate) fn unlocked(doc: &Document, clip: &str) -> Result<(usize, usize), String> {
    let (t, c) = doc
        .locate(clip)
        .ok_or_else(|| format!("no clip `{clip}`"))?;
    if doc.tracks[t].locked {
        return Err(format!("{} is locked", doc.tracks[t].id));
    }
    Ok((t, c))
}

/// Moves every clip of track `t` starting at or after `from` by `delta`,
/// except those in `except`.
pub(crate) fn shift(doc: &mut Document, t: usize, from: f64, delta: f64, except: &[String]) {
    for clip in &mut doc.tracks[t].clips {
        if clip.start >= from - EPSILON && !except.contains(&clip.id) {
            clip.start += delta;
        }
    }
}

fn insert(doc: &mut Document, track: &str, clip: &Clip, ripple: bool) -> Result<(), String> {
    let t = track_index(doc, track)?;
    if doc.tracks[t].locked {
        return Err(format!("{track} is locked"));
    }
    let mut clip = clip.clone();
    if clip.id.is_empty() {
        clip.id = doc.fresh_id("c");
    }
    clip.start = doc.snap(clip.start.max(0.0));
    clip.duration = doc.snap(clip.duration);
    if clip.duration < doc.frame() - EPSILON {
        return Err(format!("{} is shorter than a frame", clip.id));
    }
    if ripple {
        if let Some(under) = doc.tracks[t]
            .clips
            .iter()
            .find(|c| c.start < clip.start - EPSILON && clip.start < c.end() - EPSILON)
        {
            return Err(format!(
                "{} would land inside `{}` ({}–{}); split it first or insert at its edge",
                clip.id,
                under.id,
                time(under.start),
                time(under.end())
            ));
        }
        let (from, delta) = (clip.start, clip.duration);
        shift(doc, t, from, delta, &[]);
    }
    doc.tracks[t].clips.push(clip);
    Ok(())
}

fn remove(doc: &mut Document, clip: &str, ripple: bool) -> Result<(), String> {
    unlocked(doc, clip)?;
    for id in doc.linked(clip) {
        let (t, c) = unlocked(doc, &id)?;
        let gone = doc.tracks[t].clips.remove(c);
        if ripple {
            shift(doc, t, gone.end(), -gone.duration, &[]);
        }
    }
    Ok(())
}

fn move_clip(
    doc: &mut Document,
    clip: &str,
    start: f64,
    to_track: Option<&str>,
) -> Result<(), String> {
    let (t, c) = unlocked(doc, clip)?;
    let delta = doc.snap(start.max(0.0)) - doc.tracks[t].clips[c].start;
    for id in doc.linked(clip) {
        let (lt, lc) = unlocked(doc, &id)?;
        doc.tracks[lt].clips[lc].start += delta;
    }
    if let Some(to) = to_track
        && to != doc.tracks[t].id
    {
        let target = track_index(doc, to)?;
        if doc.tracks[target].locked {
            return Err(format!("{to} is locked"));
        }
        if doc.tracks[target].kind != doc.tracks[t].kind {
            return Err(format!(
                "{clip} is on a {:?} track and {to} is not",
                doc.tracks[t].kind
            )
            .to_lowercase());
        }
        let (t, c) = unlocked(doc, clip)?;
        let moved = doc.tracks[t].clips.remove(c);
        doc.tracks[target].clips.push(moved);
    }
    Ok(())
}

fn trim(doc: &mut Document, clip: &str, edge: Edge, to: f64, ripple: bool) -> Result<(), String> {
    let (t, c) = unlocked(doc, clip)?;
    let to = doc.snap(to.max(0.0));
    let target = &doc.tracks[t].clips[c];
    let delta = match edge {
        Edge::End => to - target.end(),
        Edge::Start => to - target.start,
    };
    if delta.abs() < EPSILON {
        return Ok(());
    }
    let frame = doc.frame();
    for id in doc.linked(clip) {
        let (lt, lc) = unlocked(doc, &id)?;
        let old_end = doc.tracks[lt].clips[lc].end();
        let piece = &mut doc.tracks[lt].clips[lc];
        match edge {
            Edge::End => piece.duration += delta,
            Edge::Start => {
                piece.duration -= delta;
                if piece.media.is_some() {
                    piece.source = Some(piece.source_in() + delta);
                }
                if !ripple {
                    piece.start += delta;
                }
            },
        }
        if piece.duration < frame - EPSILON {
            return Err(format!(
                "trimming {} that far leaves less than a frame",
                piece.id
            ));
        }
        if ripple {
            let moved = match edge {
                Edge::End => delta,
                Edge::Start => -delta,
            };
            shift(doc, lt, old_end, moved, std::slice::from_ref(&id));
        }
    }
    Ok(())
}

fn add_track(doc: &mut Document, track: &Track, index: Option<usize>) -> Result<(), String> {
    let mut track = track.clone();
    if track.id.is_empty() {
        let prefix = match track.kind {
            crate::model::TrackKind::Audio => "A",
            crate::model::TrackKind::Caption => "CC",
            crate::model::TrackKind::Title => "T",
            crate::model::TrackKind::Video => "V",
        };
        track.id = doc.fresh_id(prefix);
    }
    if doc.track(&track.id).is_some() {
        return Err(format!("there is already a track `{}`", track.id));
    }
    let index = index.unwrap_or(doc.tracks.len()).min(doc.tracks.len());
    doc.tracks.insert(index, track);
    Ok(())
}
