//! The pointer and the keys. A press on the ruler scrubs; on a clip it
//! selects, then a drag moves it (snapping to edges, the playhead and
//! markers) or, from its ends, trims it; with the blade it splits. Letting
//! go tells the owner the operations the gesture means.

use {
    super::{
        TimelineEvent, TimelineView, Tool,
        layout::{HANDLE, HEADER, RULER, SNAP},
    },
    crate::{
        model::{Document, EPSILON, TrackKind},
        ops::{Edge, Op},
    },
    gpui_kit::*,
    serde_json::{Map, Value},
};

/// Pixels a press must travel to be a drag, not a click.
const SLOP: f32 = 3.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Zone {
    Body,
    End,
    Start,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Toggle {
    /// Hide a picture track, mute a sound track.
    Off,
    Lock,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Hit {
    // keep-sorted start
    Clip { id: String, zone: Zone },
    Header(usize),
    Lane(usize),
    Nothing,
    Ruler,
    Toggle { row: usize, which: Toggle },
    // keep-sorted end
}

pub(crate) enum Gesture {
    Scrub,
    Move {
        primary: String,
        /// The clips moving: the selection and what is linked to it.
        ids: Vec<String>,
        /// The time under the pointer at the press.
        grab: f64,
        press: (f32, f32),
        delta: f64,
        moved: bool,
        from_row: usize,
        row: usize,
        /// Times a moving edge snaps to.
        targets: Vec<f64>,
    },
    Trim {
        id: String,
        edge: Edge,
        to: f64,
        /// How far the edge may go: the media's ends and a frame's length.
        range: (f64, f64),
        ripple: bool,
        targets: Vec<f64>,
    },
}

/// The header's toggle chips in a row: which, and their box (x, y, w, h).
pub(crate) fn chips(top: f32, height: f32) -> [(Toggle, (f32, f32, f32, f32)); 2] {
    let (w, h) = (18.0, 16.0);
    let y = top + (height - h) / 2.0;
    [
        (Toggle::Off, (HEADER - 8.0 - 2.0 * w - 4.0, y, w, h)),
        (Toggle::Lock, (HEADER - 8.0 - w, y, w, h)),
    ]
}

fn local(view: &TimelineView, position: Point<Pixels>) -> (f32, f32) {
    let origin = view.bounds.get().origin;
    (
        f32::from(position.x - origin.x),
        f32::from(position.y - origin.y),
    )
}

pub(crate) fn hit(view: &TimelineView, (x, y): (f32, f32)) -> Hit {
    if y < RULER {
        return if x >= HEADER {
            Hit::Ruler
        } else {
            Hit::Nothing
        };
    }
    let Some(row) = view.rows.at(y, view.camera.top) else {
        return Hit::Nothing;
    };
    let top = view.rows.screen_top(row, view.camera.top);
    if x < HEADER {
        for (which, (cx, cy, w, h)) in chips(top, view.rows.heights[row]) {
            if x >= cx && x < cx + w && y >= cy && y < cy + h {
                return Hit::Toggle { row, which };
            }
        }
        return Hit::Header(row);
    }
    let t = view.camera.t(x);
    let reach = f64::from(HANDLE / view.camera.pps);
    let track = &view.doc.tracks[row];
    for clip in &track.clips {
        if t < clip.start - reach || t > clip.end() + reach {
            continue;
        }
        let wide = f64::from(view.camera.pps) * clip.duration > f64::from(HANDLE * 3.0);
        let zone = if wide && t <= clip.start + reach {
            Zone::Start
        } else if wide && t >= clip.end() - reach {
            Zone::End
        } else if t >= clip.start && t < clip.end() {
            Zone::Body
        } else {
            continue;
        };
        return Hit::Clip {
            id: clip.id.clone(),
            zone,
        };
    }
    Hit::Lane(row)
}

pub(crate) fn cursor(view: &TimelineView) -> CursorStyle {
    match &view.gesture {
        Some(Gesture::Trim { .. }) => return CursorStyle::ResizeLeftRight,
        Some(Gesture::Move { moved: true, .. }) => return CursorStyle::ClosedHand,
        _ => {},
    }
    match &view.hover {
        Some(Hit::Clip {
            zone: Zone::Start | Zone::End,
            ..
        }) if view.tool == Tool::Select => CursorStyle::ResizeLeftRight,
        Some(Hit::Clip { .. }) if view.tool == Tool::Blade => CursorStyle::Crosshair,
        Some(Hit::Toggle { .. }) | Some(Hit::Ruler) => CursorStyle::PointingHand,
        _ => CursorStyle::Arrow,
    }
}

/// Every time an edge may snap to, but those of `moving`.
fn targets(view: &TimelineView, moving: &[String]) -> Vec<f64> {
    let mut out = vec![0.0, view.playhead];
    out.extend(view.doc.markers.iter().map(|m| m.at));
    for track in &view.doc.tracks {
        for clip in &track.clips {
            if !moving.contains(&clip.id) {
                out.push(clip.start);
                out.push(clip.end());
            }
        }
    }
    out
}

/// How far to move `edges` so one lands on a target within reach, if any.
fn pull(view: &TimelineView, edges: &[f64], targets: &[f64]) -> f64 {
    if !view.snap {
        return 0.0;
    }
    let reach = f64::from(SNAP / view.camera.pps);
    let mut best: Option<f64> = None;
    for edge in edges {
        for target in targets {
            let d = target - edge;
            if d.abs() <= reach && best.is_none_or(|b| d.abs() < b.abs()) {
                best = Some(d);
            }
        }
    }
    best.unwrap_or(0.0)
}

pub(crate) fn down(
    view: &mut TimelineView,
    event: &MouseDownEvent,
    window: &mut Window,
    cx: &mut Context<TimelineView>,
) {
    view.focus.focus(window, cx);
    cx.stop_propagation();
    let at = local(view, event.position);
    let doc = view.doc.clone();
    match hit(view, at) {
        Hit::Ruler => {
            view.gesture = Some(Gesture::Scrub);
            seek(view, view.camera.t(at.0), cx);
        },
        Hit::Toggle { row, which } => {
            let Some(track) = doc.tracks.get(row) else {
                return;
            };
            let (key, now) = match which {
                Toggle::Lock => ("locked", track.locked),
                Toggle::Off if track.kind == TrackKind::Audio => ("muted", track.muted),
                Toggle::Off => ("hidden", track.hidden),
            };
            let mut props = Map::new();
            props.insert(key.to_owned(), Value::Bool(!now));
            let verb = match (key, now) {
                ("locked", false) => "Lock",
                ("locked", true) => "Unlock",
                ("muted", false) => "Mute",
                ("muted", true) => "Unmute",
                (_, false) => "Hide",
                (_, true) => "Show",
            };
            view.edit(
                vec![Op::SetTrack {
                    track: track.id.clone(),
                    props,
                }],
                format!("{verb} {}", track.id),
                cx,
            );
        },
        Hit::Header(_) | Hit::Nothing => {},
        Hit::Lane(_) => {
            view.select(Vec::new(), cx);
            view.gesture = Some(Gesture::Scrub);
            seek(view, view.camera.t(at.0), cx);
        },
        Hit::Clip { id, zone } => {
            if event.click_count >= 2 {
                cx.emit(TimelineEvent::Open(id));
                return;
            }
            let Some((row, clip)) = doc.clip(&id) else {
                return;
            };
            if doc.tracks.get(row).is_none_or(|t| t.locked) {
                view.select(vec![id], cx);
                return;
            }
            if view.tool == Tool::Blade {
                let mut t = doc.snap(view.camera.t(at.0));
                if view.snap && (t - view.playhead).abs() <= f64::from(SNAP / view.camera.pps) {
                    t = view.playhead;
                }
                if t > clip.start + EPSILON && t < clip.end() - EPSILON {
                    view.edit(vec![Op::Split { clip: id, at: t }], "Split".to_owned(), cx);
                }
                return;
            }
            let shift = event.modifiers.shift;
            let selection = if shift {
                let mut s = view.selected.clone();
                if let Some(i) = s.iter().position(|x| x == &id) {
                    s.remove(i);
                } else {
                    s.push(id.clone());
                }
                s
            } else if view.selected.contains(&id) {
                view.selected.clone()
            } else {
                vec![id.clone()]
            };
            view.select(selection, cx);
            match zone {
                Zone::Body => {
                    let mut ids = Vec::new();
                    for chosen in view.selected.clone() {
                        for linked in doc.linked(&chosen) {
                            if !ids.contains(&linked) {
                                ids.push(linked);
                            }
                        }
                    }
                    if !ids.contains(&id) {
                        return;
                    }
                    let targets = targets(view, &ids);
                    view.gesture = Some(Gesture::Move {
                        primary: id,
                        grab: view.camera.t(at.0),
                        press: at,
                        delta: 0.0,
                        moved: false,
                        from_row: row,
                        row,
                        targets,
                        ids,
                    });
                },
                Zone::Start | Zone::End => {
                    let edge = if zone == Zone::Start {
                        Edge::Start
                    } else {
                        Edge::End
                    };
                    let linked = doc.linked(&id);
                    let frame = doc.frame();
                    // The edge stays within the media of every linked clip
                    // and leaves each at least a frame long.
                    let (mut lo, mut hi) = (0.0f64, f64::INFINITY);
                    for other in &linked {
                        let Some((_, c)) = doc.clip(other) else {
                            continue;
                        };
                        let length = c
                            .media
                            .as_ref()
                            .and_then(|m| doc.media.get(m))
                            .and_then(|m| m.duration);
                        match edge {
                            Edge::Start => {
                                if c.media.is_some() {
                                    lo = lo.max(c.start - c.source_in());
                                }
                                hi = hi.min(c.end() - frame);
                            },
                            Edge::End => {
                                lo = lo.max(c.start + frame);
                                if let Some(length) = length {
                                    hi = hi.min(c.start + (length - c.source_in()));
                                }
                            },
                        }
                    }
                    let to = if edge == Edge::Start {
                        clip.start
                    } else {
                        clip.end()
                    };
                    view.gesture = Some(Gesture::Trim {
                        targets: targets(view, &linked),
                        id,
                        edge,
                        to,
                        range: (lo, hi),
                        ripple: event.modifiers.alt,
                    });
                },
            }
        },
    }
    cx.notify();
}

fn seek(view: &mut TimelineView, t: f64, cx: &mut Context<TimelineView>) {
    let mut t = view.doc.snap(t.max(0.0));
    if view.snap {
        let markers: Vec<f64> = view.doc.markers.iter().map(|m| m.at).collect();
        t += pull(view, &[t], &markers);
    }
    view.playhead = t;
    cx.emit(TimelineEvent::Seek(t));
    cx.notify();
}

pub(crate) fn listen_while_dragging(view: &Entity<TimelineView>, window: &mut Window) {
    let moves = view.clone();
    window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
        if phase == DispatchPhase::Bubble && moves.read(cx).gesture.is_some() {
            moves.update(cx, |view, cx| dragged(view, event, cx));
        }
    });
    let ups = view.clone();
    window.on_mouse_event(move |event: &MouseUpEvent, phase, _, cx| {
        if phase == DispatchPhase::Bubble && ups.read(cx).gesture.is_some() {
            ups.update(cx, |view, cx| released(view, event, cx));
        }
    });
}

fn dragged(view: &mut TimelineView, event: &MouseMoveEvent, cx: &mut Context<TimelineView>) {
    let at = local(view, event.position);
    let t = view.camera.t(at.0);
    let doc = view.doc.clone();
    let pps = view.camera.pps;
    let probe_row = view.rows.at(at.1, view.camera.top);
    let snapping = view.snap;
    let pull_by = |edges: &[f64], targets: &[f64]| {
        if !snapping {
            return 0.0;
        }
        let reach = f64::from(SNAP / pps);
        let mut best: Option<f64> = None;
        for e in edges {
            for target in targets {
                let d = target - e;
                if d.abs() <= reach && best.is_none_or(|b| d.abs() < b.abs()) {
                    best = Some(d);
                }
            }
        }
        best.unwrap_or(0.0)
    };
    match &mut view.gesture {
        Some(Gesture::Scrub) => {
            seek(view, t, cx);
            return;
        },
        Some(Gesture::Move {
            primary,
            ids,
            grab,
            press,
            delta,
            moved,
            from_row,
            row,
            targets,
        }) => {
            if !*moved && (at.0 - press.0).hypot(at.1 - press.1) < SLOP {
                return;
            }
            *moved = true;
            let mut d = doc.snap(t - *grab);
            let mut edges = Vec::new();
            let mut earliest = f64::INFINITY;
            for id in ids.iter() {
                if let Some((_, c)) = doc.clip(id) {
                    edges.push(c.start + d);
                    edges.push(c.end() + d);
                    earliest = earliest.min(c.start);
                }
            }
            d += pull_by(&edges, targets);
            *delta = d.max(-earliest);
            // Only a clip moving alone changes track, to one of its kind.
            let alone = ids.len() == 1;
            if let (true, Some(r)) = (alone, probe_row)
                && let (Some(to), Some(from)) = (doc.tracks.get(r), doc.tracks.get(*from_row))
                && to.kind == from.kind
                && !to.locked
            {
                *row = r;
            }
            let _ = primary;
        },
        Some(Gesture::Trim {
            to, range, targets, ..
        }) => {
            let raw = doc.snap(t);
            let snapped = raw + pull_by(&[raw], targets);
            *to = snapped.clamp(range.0, range.1.max(range.0));
        },
        None => return,
    }
    cx.notify();
}

fn released(view: &mut TimelineView, _: &MouseUpEvent, cx: &mut Context<TimelineView>) {
    let Some(gesture) = view.gesture.take() else {
        return;
    };
    let doc = view.doc.clone();
    match gesture {
        Gesture::Scrub => {},
        Gesture::Move {
            primary,
            ids,
            delta,
            moved,
            from_row,
            row,
            ..
        } => {
            if !moved || (delta.abs() < EPSILON && row == from_row) {
                cx.notify();
                return;
            }
            let track = if row == from_row {
                None
            } else {
                doc.tracks.get(row).map(|t| t.id.clone())
            };
            let ops = moves(&doc, &primary, &ids, delta, track);
            let label = if ops.len() > 1 {
                "Move clips"
            } else {
                "Move clip"
            };
            view.edit(ops, label.to_owned(), cx);
        },
        Gesture::Trim {
            id,
            edge,
            to,
            ripple,
            ..
        } => {
            let Some((_, clip)) = doc.clip(&id) else {
                return;
            };
            let now = if edge == Edge::Start {
                clip.start
            } else {
                clip.end()
            };
            if (to - now).abs() > EPSILON {
                let label = if ripple {
                    "Ripple trim"
                } else {
                    "Trim"
                };
                view.edit(
                    vec![Op::Trim {
                        clip: id,
                        edge,
                        to,
                        ripple,
                    }],
                    label.to_owned(),
                    cx,
                );
            }
        },
    }
    cx.notify();
}

/// One `Move` per moving clip not linked to one already moved (the
/// operation takes linked clips along).
fn moves(
    doc: &Document,
    primary: &str,
    ids: &[String],
    delta: f64,
    track: Option<String>,
) -> Vec<Op> {
    let mut covered: Vec<String> = Vec::new();
    let mut ops = Vec::new();
    let mut order: Vec<&String> = ids.iter().collect();
    order.sort_by_key(|id| id.as_str() != primary);
    for id in order {
        if covered.contains(id) {
            continue;
        }
        let Some((_, clip)) = doc.clip(id) else {
            continue;
        };
        covered.extend(doc.linked(id));
        ops.push(Op::Move {
            clip: id.clone(),
            start: clip.start + delta,
            track: if id == primary {
                track.clone()
            } else {
                None
            },
        });
    }
    ops
}

pub(crate) fn hover(
    view: &mut TimelineView,
    event: &MouseMoveEvent,
    _: &mut Window,
    cx: &mut Context<TimelineView>,
) {
    if view.gesture.is_some() || event.pressed_button.is_some() {
        return;
    }
    let found = hit(view, local(view, event.position));
    if view.hover.as_ref() != Some(&found) {
        view.hover = Some(found);
        cx.notify();
    }
}

pub(crate) fn scroll(
    view: &mut TimelineView,
    event: &ScrollEvent,
    window: &mut Window,
    cx: &mut Context<TimelineView>,
) {
    if view.scroll_needs_focus && !view.focus.is_focused(window) {
        return;
    }
    cx.stop_propagation();
    let (dx, dy) = match event.delta {
        ScrollDelta::Pixels(p) => (f32::from(p.x), f32::from(p.y)),
        ScrollDelta::Lines(l) => (l.x * 20.0, l.y * 20.0),
    };
    let at = local(view, event.position);
    if event.modifiers.platform || event.modifiers.control {
        let pps = view.camera.pps * (dy * 0.006).exp();
        view.camera.zoom_at(pps, at.0.max(HEADER));
        cx.emit(TimelineEvent::Zoom(view.camera.pps));
    } else {
        let height = f32::from(view.bounds.get().size.height) - RULER;
        let tall = view.rows.total > height;
        let (pan, lift) = if event.modifiers.shift || !tall {
            (
                dx + if tall {
                    0.0
                } else {
                    dy
                },
                0.0,
            )
        } else {
            (dx, dy)
        };
        view.camera.left = (view.camera.left - f64::from(pan / view.camera.pps)).max(0.0);
        view.camera.top = (view.camera.top - lift).clamp(0.0, (view.rows.total - height).max(0.0));
    }
    cx.notify();
}

pub(crate) fn pinch(
    view: &mut TimelineView,
    event: &PinchEvent,
    window: &mut Window,
    cx: &mut Context<TimelineView>,
) {
    if view.scroll_needs_focus && !view.focus.is_focused(window) {
        return;
    }
    cx.stop_propagation();
    let at = local(view, event.position);
    view.camera
        .zoom_at(view.camera.pps * (1.0 + event.delta), at.0.max(HEADER));
    cx.emit(TimelineEvent::Zoom(view.camera.pps));
    cx.notify();
}

pub(crate) fn key(
    view: &mut TimelineView,
    event: &KeyDownEvent,
    _: &mut Window,
    cx: &mut Context<TimelineView>,
) {
    let keys = &event.keystroke;
    let secondary = keys.modifiers.platform || keys.modifiers.control;
    let doc = view.doc.clone();
    let frame = doc.frame();
    let step = if keys.modifiers.shift {
        1.0
    } else {
        frame
    };
    match keys.key.as_str() {
        "space" => cx.emit(TimelineEvent::Play),
        "left" => seek(view, view.playhead - step, cx),
        "right" => seek(view, view.playhead + step, cx),
        "home" => seek(view, 0.0, cx),
        "end" => seek(view, doc.duration(), cx),
        "escape" if view.gesture.is_some() => view.gesture = None,
        "escape" => view.select(Vec::new(), cx),
        "a" if secondary => {
            let all = doc
                .tracks
                .iter()
                .flat_map(|t| t.clips.iter().map(|c| c.id.clone()))
                .collect();
            view.select(all, cx);
        },
        "backspace" | "delete" if !view.selected.is_empty() => {
            let ripple = keys.modifiers.shift;
            let mut covered: Vec<String> = Vec::new();
            let mut ops = Vec::new();
            for id in &view.selected {
                if covered.contains(id) {
                    continue;
                }
                covered.extend(doc.linked(id));
                ops.push(Op::Remove {
                    clip: id.clone(),
                    ripple,
                });
            }
            let label = if ripple {
                "Ripple delete"
            } else {
                "Delete"
            };
            view.edit(ops, label.to_owned(), cx);
        },
        "s" if !secondary => {
            let at = view.playhead;
            let under = |id: &String| {
                doc.clip(id).is_some_and(|(t, c)| {
                    !doc.tracks[t].locked && c.start + EPSILON < at && at < c.end() - EPSILON
                })
            };
            let mut chosen: Vec<String> = view
                .selected
                .iter()
                .filter(|id| under(id))
                .cloned()
                .collect();
            if chosen.is_empty() && view.selected.is_empty() {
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
            view.edit(ops, "Split at playhead".to_owned(), cx);
        },
        "b" if !secondary => {
            view.tool = Tool::Blade;
            cx.emit(TimelineEvent::Tool(Tool::Blade));
        },
        "a" | "v" if !secondary => {
            view.tool = Tool::Select;
            cx.emit(TimelineEvent::Tool(Tool::Select));
        },
        "m" if !secondary => {
            let marker = crate::model::Marker {
                at: view.playhead,
                ..Default::default()
            };
            view.edit(vec![Op::Mark { marker }], "Add marker".to_owned(), cx);
        },
        "=" | "+" => view.zoom_by(1.5, cx),
        "-" => view.zoom_by(1.0 / 1.5, cx),
        "0" if secondary => view.fit(cx),
        _ => return,
    }
    cx.stop_propagation();
    cx.notify();
}
