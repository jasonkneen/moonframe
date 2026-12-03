//! Splitting a clip, and taking a stretch of time out of the sequence.

use {
    super::{time, track_index, unlocked},
    crate::model::{Clip, Document, EPSILON},
};

pub(super) fn split(doc: &mut Document, clip: &str, at: f64) -> Result<(), String> {
    let (t, c) = unlocked(doc, clip)?;
    let at = doc.snap(at);
    let target = &doc.tracks[t].clips[c];
    if at <= target.start + EPSILON || at >= target.end() - EPSILON {
        return Err(format!(
            "{} runs {}–{}; {} is not inside it",
            clip,
            time(target.start),
            time(target.end()),
            time(at)
        ));
    }
    let new_link = target.link.as_ref().map(|_| fresh_link(doc));
    for id in doc.linked(clip) {
        let (lt, lc) = unlocked(doc, &id)?;
        let piece = &doc.tracks[lt].clips[lc];
        if at <= piece.start + EPSILON || at >= piece.end() - EPSILON {
            continue;
        }
        let fresh = doc.fresh_id(&format!("{id}-"));
        let (first, second) = halves(&doc.tracks[lt].clips[lc], at, fresh, new_link.clone());
        doc.tracks[lt].clips[lc] = first;
        doc.tracks[lt].clips.push(second);
    }
    Ok(())
}

/// A clip cut at sequence time `at`: the part before keeps its id, the
/// part after takes `id` (and `link`, so the halves of linked clips pair
/// up again).
fn halves(clip: &Clip, at: f64, id: String, link: Option<String>) -> (Clip, Clip) {
    let into = at - clip.start;
    let mut first = clip.clone();
    first.duration = into;
    first.fade_out = None;
    first.gain.retain(|p| p.at <= into + EPSILON);
    let mut second = clip.clone();
    second.id = id;
    second.start = at;
    second.duration = clip.duration - into;
    second.fade_in = None;
    second.link = link;
    if second.media.is_some() {
        second.source = Some(clip.source_in() + into);
    }
    second.gain = clip
        .gain
        .iter()
        .filter(|p| p.at >= into - EPSILON)
        .map(|p| crate::model::GainPoint {
            at: p.at - into,
            db: p.db,
        })
        .collect();
    (first, second)
}

fn fresh_link(doc: &Document) -> String {
    let taken = |id: &str| {
        doc.tracks
            .iter()
            .flat_map(|t| &t.clips)
            .any(|c| c.link.as_deref() == Some(id))
    };
    (1..)
        .map(|n| format!("l{n}"))
        .find(|id| !taken(id))
        .unwrap_or_else(|| "l".to_owned())
}

pub(super) fn cut_range(
    doc: &mut Document,
    from: f64,
    to: f64,
    only: Option<&[String]>,
) -> Result<(), String> {
    let (from, to) = (doc.snap(from.max(0.0)), doc.snap(to));
    if to <= from + EPSILON {
        return Err(format!("{} is not after {}", time(to), time(from)));
    }
    if let Some(only) = only {
        for id in only {
            track_index(doc, id)?;
        }
    }
    let gap = to - from;
    for t in 0..doc.tracks.len() {
        let track = &doc.tracks[t];
        if track.locked || only.is_some_and(|only| !only.contains(&track.id)) {
            continue;
        }
        let mut kept = Vec::with_capacity(track.clips.len());
        let mut tails = Vec::new();
        for clip in &track.clips {
            let end = clip.end();
            if end <= from + EPSILON {
                kept.push(clip.clone());
            } else if clip.start >= to - EPSILON {
                let mut moved = clip.clone();
                moved.start -= gap;
                kept.push(moved);
            } else if clip.start >= from - EPSILON && end <= to + EPSILON {
                // Inside the cut: gone.
            } else if clip.start < from && end <= to + EPSILON {
                let mut head = clip.clone();
                head.duration = from - clip.start;
                head.fade_out = None;
                kept.push(head);
            } else if clip.start >= from - EPSILON {
                let mut tail = clip.clone();
                let skipped = to - clip.start;
                tail.start = from;
                tail.duration = end - to;
                tail.fade_in = None;
                if tail.media.is_some() {
                    tail.source = Some(clip.source_in() + skipped);
                }
                kept.push(tail);
            } else {
                // Spans the whole cut: a head before it and a tail after,
                // as one clip cannot read two stretches of its media.
                let mut head = clip.clone();
                head.duration = from - clip.start;
                head.fade_out = None;
                kept.push(head);
                tails.push((clip.clone(), to - clip.start));
            }
        }
        for (clip, skipped) in tails {
            let id = doc.fresh_id(&format!("{}-", clip.id));
            let mut tail = clip.clone();
            tail.id = id;
            tail.start = from;
            tail.duration = clip.end() - to;
            tail.fade_in = None;
            if tail.media.is_some() {
                tail.source = Some(clip.source_in() + skipped);
            } else if tail.text.is_some() {
                // A title or caption across the cut stays one: lengthen
                // the head instead of making a second.
                if let Some(head) = kept.iter_mut().find(|c| c.id == clip.id) {
                    head.duration += tail.duration;
                }
                continue;
            }
            kept.push(tail);
        }
        doc.tracks[t].clips = kept;
    }
    doc.markers
        .retain(|m| m.at < from - EPSILON || m.at >= to - EPSILON);
    for marker in &mut doc.markers {
        if marker.at >= to - EPSILON {
            marker.at -= gap;
        }
    }
    Ok(())
}
