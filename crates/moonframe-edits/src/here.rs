//! Requests about where the user is, which the provider turns into
//! operations because it knows the playhead and the selection: a menu item
//! or a key can say "split here" without reading the document.

use moonframe_edit::{Document, EPSILON, Marker, Op};

/// Splits at `at` the chosen clips under it, else every clip under it, a
/// linked group once.
pub(crate) fn split(doc: &Document, at: f64, selected: &[String]) -> Vec<Op> {
    let under = |id: &str| {
        doc.clip(id).is_some_and(|(t, c)| {
            !doc.tracks[t].locked && c.start + EPSILON < at && at < c.end() - EPSILON
        })
    };
    let mut chosen: Vec<String> = selected.iter().filter(|id| under(id)).cloned().collect();
    if selected.is_empty() {
        chosen = doc
            .tracks
            .iter()
            .flat_map(|t| t.clips.iter().map(|c| c.id.clone()))
            .filter(|id| under(id))
            .collect();
    }
    let mut covered: Vec<String> = Vec::new();
    let mut ops = Vec::new();
    for id in chosen {
        if covered.contains(&id) {
            continue;
        }
        covered.extend(doc.linked(&id));
        ops.push(Op::Split { clip: id, at });
    }
    ops
}

/// Removes the chosen clips, a linked group once.
pub(crate) fn remove(doc: &Document, selected: &[String], ripple: bool) -> Vec<Op> {
    let mut covered: Vec<String> = Vec::new();
    let mut ops = Vec::new();
    for id in selected {
        if covered.contains(id) || doc.clip(id).is_none() {
            continue;
        }
        covered.extend(doc.linked(id));
        ops.push(Op::Remove {
            clip: id.clone(),
            ripple,
        });
    }
    ops
}

pub(crate) fn mark(at: f64, label: &str) -> Op {
    Op::Mark {
        marker: Marker {
            at,
            label: label.to_owned(),
            ..Marker::default()
        },
    }
}

/// The clip edge or marker before or after `at`, else the start or end.
pub(crate) fn edge(doc: &Document, at: f64, forward: bool) -> f64 {
    let mut times: Vec<f64> = vec![0.0, doc.duration()];
    for clip in doc.tracks.iter().flat_map(|t| &t.clips) {
        times.push(clip.start);
        times.push(clip.end());
    }
    times.extend(doc.markers.iter().map(|m| m.at));
    let step = doc.frame() / 2.0;
    if forward {
        times
            .into_iter()
            .filter(|t| *t > at + step)
            .fold(doc.duration(), f64::min)
    } else {
        times
            .into_iter()
            .filter(|t| *t < at - step)
            .fold(0.0, f64::max)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use {
        super::*,
        moonframe_edit::{Clip, Track, TrackKind},
    };

    fn doc() -> Document {
        let mut v1 = Track::new("V1", TrackKind::Video, "");
        let mut a1 = Track::new("A1", TrackKind::Audio, "");
        for (id, start) in [("1", 0.0), ("2", 4.0)] {
            let mut c = Clip::text(format!("v{id}"), "x", start, 4.0);
            c.link = Some(format!("l{id}"));
            let mut a = c.clone();
            a.id = format!("a{id}");
            v1.clips.push(c);
            a1.clips.push(a);
        }
        Document {
            tracks: vec![v1, a1],
            ..Document::default()
        }
    }

    #[test]
    fn split_takes_a_linked_group_once() {
        let ops = split(&doc(), 2.0, &[]);
        assert_eq!(ops, vec![Op::Split {
            clip: "v1".into(),
            at: 2.0
        }]);
        assert!(split(&doc(), 2.0, &["v2".into()]).is_empty());
    }

    #[test]
    fn edges_step_between_clips() {
        assert_eq!(edge(&doc(), 2.0, true), 4.0);
        assert_eq!(edge(&doc(), 4.0, false), 0.0);
        assert_eq!(edge(&doc(), 8.0, true), 8.0);
    }
}
