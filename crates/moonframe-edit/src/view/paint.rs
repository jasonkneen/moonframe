//! One frame: the rows, the clips in them (waveforms in sound), a drag's
//! clips where it puts them, markers, the header column, the ruler, and
//! the playhead over all. Only what falls in view is painted.

use {
    super::{
        Peaks, TimelineView, Tool,
        input::{Gesture, Hit, Toggle, chips},
        layout::{Camera, HEADER, RULER, Rows, ruler_label, ruler_step, timecode},
        palette::Palette,
    },
    crate::{
        model::{Clip, Document, TrackKind},
        ops::Edge,
    },
    gpui_kit::{component::ActiveTheme as _, *},
    std::{collections::HashMap, sync::Arc},
};

/// What a frame needs from the view, owned so the paint closure can keep
/// it.
pub(crate) struct Shown {
    doc: Arc<Document>,
    rows: Rows,
    camera: Camera,
    playhead: f64,
    selected: Vec<String>,
    peaks: Arc<HashMap<String, Peaks>>,
    hover: Option<String>,
    /// Clips a drag is moving or trimming: where they would go
    /// (start, duration, row).
    preview: HashMap<String, (f64, f64, usize)>,
    blade: bool,
}

impl Shown {
    pub(crate) fn of(view: &TimelineView) -> Self {
        let doc = view.doc.clone();
        let mut preview = HashMap::new();
        match &view.gesture {
            Some(Gesture::Move {
                primary,
                ids,
                delta,
                moved: true,
                row,
                ..
            }) => {
                for id in ids {
                    if let Some((r, c)) = doc.clip(id) {
                        let r = if id == primary {
                            *row
                        } else {
                            r
                        };
                        preview.insert(id.clone(), (c.start + delta, c.duration, r));
                    }
                }
            },
            Some(Gesture::Trim { id, edge, to, .. }) => {
                if let Some((_, c)) = doc.clip(id) {
                    let delta = match edge {
                        Edge::Start => to - c.start,
                        Edge::End => to - c.end(),
                    };
                    for linked in doc.linked(id) {
                        if let Some((r, l)) = doc.clip(&linked) {
                            let (start, duration) = match edge {
                                Edge::Start => (l.start + delta, l.duration - delta),
                                Edge::End => (l.start, l.duration + delta),
                            };
                            preview.insert(linked, (start, duration, r));
                        }
                    }
                }
            },
            _ => {},
        }
        let hover = match &view.hover {
            Some(Hit::Clip { id, .. }) => Some(id.clone()),
            _ => None,
        };
        Self {
            doc,
            rows: view.rows.clone(),
            camera: view.camera,
            playhead: view.playhead,
            selected: view.selected.clone(),
            peaks: view.peaks.clone(),
            hover,
            preview,
            blade: view.tool == Tool::Blade,
        }
    }
}

fn rect(origin: Point<Pixels>, x: f32, y: f32, w: f32, h: f32) -> Bounds<Pixels> {
    Bounds::new(
        point(origin.x + px(x), origin.y + px(y)),
        size(px(w.max(0.0)), px(h.max(0.0))),
    )
}

pub(crate) fn paint(
    shown: &Shown,
    b: Bounds<Pixels>,
    palette: Palette,
    window: &mut Window,
    cx: &mut App,
) {
    let o = b.origin;
    let (width, height) = (f32::from(b.size.width), f32::from(b.size.height));
    let cam = shown.camera;
    window.paint_quad(fill(b, palette.background));

    // Rows and their clips, under the ruler and right of the headers.
    let lanes = rect(o, HEADER, RULER, width - HEADER, height - RULER);
    window.with_content_mask(Some(ContentMask { bounds: lanes }), |window| {
        for row in 0..shown.doc.tracks.len() {
            let top = shown.rows.screen_top(row, cam.top);
            let h = shown.rows.heights[row];
            if top > height || top + h < RULER {
                continue;
            }
            if row % 2 == 1 {
                window.paint_quad(fill(
                    rect(o, HEADER, top, width - HEADER, h),
                    palette.stripe,
                ));
            }
            window.paint_quad(fill(
                rect(o, HEADER, top + h - 1.0, width - HEADER, 1.0),
                palette.border.opacity(0.5),
            ));
        }
        let visible = (cam.t(HEADER), cam.t(width));
        for (row, track) in shown.doc.tracks.iter().enumerate() {
            for clip in &track.clips {
                let moving = shown.preview.contains_key(&clip.id);
                if (clip.end() < visible.0 || clip.start > visible.1) && !moving {
                    continue;
                }
                let look = Look {
                    selected: shown.selected.contains(&clip.id),
                    hover: shown.hover.as_deref() == Some(clip.id.as_str()) && !shown.blade,
                    ghost: moving,
                    off: track.muted || track.hidden,
                };
                clip_at(
                    shown,
                    clip,
                    track.kind,
                    row,
                    clip.start,
                    clip.duration,
                    look,
                    o,
                    palette,
                    window,
                    cx,
                );
            }
        }
        // A drag's clips where they would land, over the rest.
        for (id, (start, duration, row)) in &shown.preview {
            let Some((_, clip)) = shown.doc.clip(id) else {
                continue;
            };
            let Some(kind) = shown.doc.tracks.get(*row).map(|t| t.kind) else {
                continue;
            };
            let look = Look {
                selected: true,
                hover: false,
                ghost: false,
                off: false,
            };
            clip_at(
                shown, clip, kind, *row, *start, *duration, look, o, palette, window, cx,
            );
        }
        for marker in &shown.doc.markers {
            let x = cam.x(marker.at);
            let color = tone(marker.tone.as_deref(), palette, cx);
            window.paint_quad(fill(
                rect(o, x, RULER, 1.0, height - RULER),
                color.opacity(0.45),
            ));
        }
    });

    // Headers.
    window.paint_quad(fill(
        rect(o, 0.0, RULER, HEADER, height - RULER),
        palette.header,
    ));
    window.with_content_mask(
        Some(ContentMask {
            bounds: rect(o, 0.0, RULER, HEADER, height - RULER),
        }),
        |window| {
            for (row, track) in shown.doc.tracks.iter().enumerate() {
                let top = shown.rows.screen_top(row, cam.top);
                let h = shown.rows.heights[row];
                if top > height || top + h < RULER {
                    continue;
                }
                let mid = top + h / 2.0;
                text(
                    &track.id,
                    10.0,
                    mid,
                    11.0,
                    28.0,
                    palette.quiet,
                    true,
                    true,
                    o,
                    window,
                    cx,
                );
                let name = if track.name.is_empty() {
                    kind_name(track.kind)
                } else {
                    &track.name
                };
                text(
                    name,
                    38.0,
                    mid,
                    12.0,
                    HEADER - 38.0 - 50.0,
                    palette.text,
                    false,
                    false,
                    o,
                    window,
                    cx,
                );
                for (which, (x, y, w, hh)) in chips(top, h) {
                    let (letter, on, color) = match which {
                        Toggle::Off if track.kind == TrackKind::Audio => {
                            ("M", track.muted, palette.danger)
                        },
                        Toggle::Off => ("H", track.hidden, palette.danger),
                        Toggle::Lock => ("L", track.locked, palette.accent),
                    };
                    let (bg, ink) = if on {
                        (color.opacity(0.85), palette.background)
                    } else {
                        (palette.border.opacity(0.6), palette.quiet)
                    };
                    window.paint_quad(quad(
                        rect(o, x, y, w, hh),
                        px(4.0),
                        bg,
                        px(0.0),
                        transparent_black(),
                        BorderStyle::Solid,
                    ));
                    text(
                        letter,
                        x + w / 2.0 - 3.5,
                        y + hh / 2.0,
                        10.0,
                        w,
                        ink,
                        true,
                        false,
                        o,
                        window,
                        cx,
                    );
                }
                window.paint_quad(fill(
                    rect(o, 0.0, top + h - 1.0, HEADER, 1.0),
                    palette.border.opacity(0.5),
                ));
            }
        },
    );
    window.paint_quad(fill(
        rect(o, HEADER - 1.0, 0.0, 1.0, height),
        palette.border,
    ));

    // Ruler.
    window.paint_quad(fill(rect(o, 0.0, 0.0, width, RULER), palette.header));
    window.paint_quad(fill(rect(o, 0.0, RULER - 1.0, width, 1.0), palette.border));
    text(
        &timecode(shown.playhead, shown.doc.fps),
        10.0,
        RULER / 2.0,
        11.0,
        HEADER - 12.0,
        palette.playhead,
        false,
        true,
        o,
        window,
        cx,
    );
    window.with_content_mask(
        Some(ContentMask {
            bounds: rect(o, HEADER, 0.0, width - HEADER, RULER),
        }),
        |window| {
            let (step, minors) = ruler_step(cam.pps, shown.doc.fps);
            let first = (cam.left / step).floor() * step;
            let end = cam.t(width);
            // At most a tick per few pixels of the width, whatever the times.
            let ticks = if first.is_finite() && end.is_finite() {
                ((end - first) / step).ceil().clamp(0.0, 2000.0) as u32 + 1
            } else {
                0
            };
            for n in 0..ticks {
                let t = first + step * f64::from(n);
                let x = cam.x(t);
                window.paint_quad(fill(
                    rect(o, x, RULER - 9.0, 1.0, 8.0),
                    palette.quiet.opacity(0.7),
                ));
                text(
                    &ruler_label(t, step, shown.doc.fps),
                    x + 4.0,
                    9.0,
                    10.0,
                    80.0,
                    palette.quiet,
                    false,
                    true,
                    o,
                    window,
                    cx,
                );
                for m in 1..minors {
                    let mx = cam.x(t + step * f64::from(m) / f64::from(minors));
                    window.paint_quad(fill(
                        rect(o, mx, RULER - 5.0, 1.0, 4.0),
                        palette.quiet.opacity(0.4),
                    ));
                }
            }
            for marker in &shown.doc.markers {
                let x = cam.x(marker.at);
                let color = tone(marker.tone.as_deref(), palette, cx);
                window.paint_quad(quad(
                    rect(o, x - 4.0, RULER - 12.0, 9.0, 9.0),
                    px(2.0),
                    color,
                    px(0.0),
                    transparent_black(),
                    BorderStyle::Solid,
                ));
                if !marker.label.is_empty() {
                    text(
                        &marker.label,
                        x + 8.0,
                        RULER - 7.5,
                        10.0,
                        120.0,
                        color,
                        true,
                        false,
                        o,
                        window,
                        cx,
                    );
                }
            }
        },
    );

    // Playhead.
    let x = cam.x(shown.playhead);
    if x >= HEADER - 1.0 && x <= width + 1.0 {
        window.paint_quad(fill(
            rect(o, x - 0.5, RULER - 2.0, 2.0, height - RULER + 2.0),
            palette.playhead,
        ));
        window.paint_quad(quad(
            rect(o, x - 5.0, RULER - 10.0, 11.0, 9.0),
            px(2.0),
            palette.playhead,
            px(0.0),
            transparent_black(),
            BorderStyle::Solid,
        ));
    }
}

#[derive(Clone, Copy)]
struct Look {
    selected: bool,
    hover: bool,
    /// Where a moving clip was: drawn faint.
    ghost: bool,
    /// On a muted or hidden track.
    off: bool,
}

#[allow(clippy::too_many_arguments)]
fn clip_at(
    shown: &Shown,
    clip: &Clip,
    kind: TrackKind,
    row: usize,
    start: f64,
    duration: f64,
    look: Look,
    o: Point<Pixels>,
    palette: Palette,
    window: &mut Window,
    cx: &mut App,
) {
    let cam = shown.camera;
    let top = shown.rows.screen_top(row, cam.top) + 3.0;
    let h = shown.rows.heights[row] - 6.0;
    let x0 = cam.x(start);
    let x1 = cam.x(start + duration);
    let w = (x1 - x0).max(2.0);
    let (fill_c, line, ink) = palette.clip(kind, look.off);
    let alpha = if look.ghost {
        0.35
    } else {
        1.0
    };
    let (border, border_w) = if look.selected && !look.ghost {
        (palette.accent, 2.0)
    } else if look.hover {
        (line.opacity(1.0), 1.5)
    } else {
        (line.opacity(0.8 * alpha), 1.0)
    };
    window.paint_quad(quad(
        rect(o, x0, top, w, h),
        px(4.0),
        fill_c.opacity(fill_c.a * alpha),
        px(border_w),
        border,
        BorderStyle::Solid,
    ));
    if look.ghost || w < 8.0 {
        return;
    }
    let inner = rect(o, x0 + 1.0, top + 1.0, w - 2.0, h - 2.0);
    window.with_content_mask(Some(ContentMask { bounds: inner }), |window| {
        let wave = kind == TrackKind::Audio
            && clip
                .media
                .as_ref()
                .and_then(|m| shown.peaks.get(m))
                .is_some_and(|p| p.rate > 0.0 && !p.values.is_empty());
        if wave && let Some(peaks) = clip.media.as_ref().and_then(|m| shown.peaks.get(m)) {
            let width = f32::from(window.viewport_size().width);
            waveform(
                peaks,
                clip.source_in(),
                start,
                duration,
                (x0, top + 14.0, w, h - 16.0),
                width,
                cam,
                ink,
                o,
                window,
            );
        }
        // A media clip without a name of its own goes by its media's.
        let media_name = clip
            .name
            .is_none()
            .then(|| clip.media.as_ref().and_then(|m| shown.doc.media.get(m)))
            .flatten()
            .and_then(|m| m.name.as_deref());
        let label = media_name.unwrap_or_else(|| clip.label());
        if w > 24.0 {
            let room = w - 12.0;
            let y = if kind == TrackKind::Audio {
                top + 9.0
            } else {
                top + h / 2.0
            };
            let left = x0.max(HEADER) + 6.0;
            text(
                label,
                left,
                y,
                11.0,
                room.min(x1 - left - 4.0),
                palette.text,
                false,
                false,
                o,
                window,
                cx,
            );
        }
    });
}

/// Bars of `peaks` over the clip, one per two pixels, each the loudest of
/// what it covers.
#[allow(clippy::too_many_arguments)]
fn waveform(
    peaks: &Peaks,
    source_in: f64,
    start: f64,
    duration: f64,
    (x0, top, w, h): (f32, f32, f32, f32),
    width: f32,
    cam: Camera,
    ink: Hsla,
    o: Point<Pixels>,
    window: &mut Window,
) {
    let rate = f64::from(peaks.rate);
    let values = &peaks.values;
    let mid = top + h / 2.0;
    // Only the part on screen, a bar every two pixels.
    let mut x = x0.max(HEADER - 2.0);
    let end = (x0 + w).min(width);
    if !x.is_finite() || !end.is_finite() {
        return;
    }
    while x < end {
        let t0 = cam.t(x).max(start) - start + source_in;
        let t1 = cam.t(x + 2.0).min(start + duration) - start + source_in;
        let (i0, i1) = (
            (t0 * rate) as usize,
            ((t1 * rate).ceil() as usize).max((t0 * rate) as usize + 1),
        );
        let level = values
            .get(i0..i1.min(values.len()))
            .map_or(0.0, |s| s.iter().copied().fold(0.0, f32::max));
        let bar = (level.clamp(0.0, 1.0) * h).max(1.0);
        window.paint_quad(fill(rect(o, x, mid - bar / 2.0, 1.2, bar), ink));
        x += 2.0;
    }
}

fn kind_name(kind: TrackKind) -> &'static str {
    match kind {
        TrackKind::Video => "Video",
        TrackKind::Audio => "Audio",
        TrackKind::Title => "Titles",
        TrackKind::Caption => "Captions",
    }
}

fn tone(name: Option<&str>, palette: Palette, cx: &App) -> Hsla {
    let theme = cx.theme();
    match name {
        Some("success") => theme.success,
        Some("warning") => theme.warning,
        Some("danger") => theme.danger,
        Some("muted") => theme.muted_foreground,
        _ => palette.accent,
    }
}

/// `words` on one line from `left`, centred on `mid`, cut with an
/// ellipsis to fit `room`.
#[allow(clippy::too_many_arguments)]
fn text(
    words: &str,
    left: f32,
    mid: f32,
    size: f32,
    room: f32,
    color: Hsla,
    bold: bool,
    mono: bool,
    o: Point<Pixels>,
    window: &mut Window,
    cx: &mut App,
) {
    if words.is_empty() || room < 8.0 {
        return;
    }
    let theme = cx.theme();
    let mut f = font(if mono {
        theme.mono_font_family.clone()
    } else {
        theme.font_family.clone()
    });
    if bold {
        f.weight = FontWeight::MEDIUM;
    }
    let shape = |s: &str, window: &mut Window| {
        let run = TextRun {
            len: s.len(),
            font: f.clone(),
            color,
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        window
            .text_system()
            .shape_line(s.to_owned().into(), px(size), &[run], None)
    };
    let mut line = shape(words, window);
    if f32::from(line.width) > room {
        let chars: Vec<char> = words.chars().collect();
        let (mut lo, mut hi) = (0, chars.len());
        while lo < hi {
            let mid = (lo + hi).div_ceil(2);
            let cut: String = chars[..mid].iter().collect::<String>() + "…";
            if f32::from(shape(&cut, window).width) <= room {
                lo = mid;
            } else {
                hi = mid - 1;
            }
        }
        if lo == 0 {
            return;
        }
        let cut: String = chars[..lo].iter().collect::<String>() + "…";
        line = shape(&cut, window);
    }
    let height = size * 1.3;
    let _ = line.paint(
        point(o.x + px(left), o.y + px(mid - height / 2.0)),
        px(height),
        TextAlign::Left,
        None,
        window,
        cx,
    );
}
