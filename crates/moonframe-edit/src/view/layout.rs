//! Where things go: the header column, the ruler, each track's row, and
//! the mapping between time and pixels.

use crate::model::{Document, TrackKind};

/// The track headers' width.
pub const HEADER: f32 = 150.0;
/// The ruler's height, over the rows.
pub const RULER: f32 = 26.0;
/// Pixels within which an edge, the playhead or a marker pulls a drag.
pub const SNAP: f32 = 8.0;
/// Pixels of a clip's ends that trim rather than move it.
pub const HANDLE: f32 = 6.0;

pub fn row_height(kind: TrackKind) -> f32 {
    match kind {
        TrackKind::Video => 46.0,
        TrackKind::Audio => 42.0,
        TrackKind::Caption | TrackKind::Title => 28.0,
    }
}

/// How the timeline is seen: seconds per pixel, and how far it is
/// scrolled each way.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Camera {
    /// Pixels per second.
    pub pps: f32,
    /// The time at the rows' left edge.
    pub left: f64,
    /// Pixels the rows are scrolled up.
    pub top: f32,
}

impl Default for Camera {
    fn default() -> Self {
        Self {
            pps: 60.0,
            left: 0.0,
            top: 0.0,
        }
    }
}

/// The least and most pixels a second may take.
pub const MIN_PPS: f32 = 0.5;
pub const MAX_PPS: f32 = 2400.0;

impl Camera {
    pub fn x(&self, t: f64) -> f32 {
        if !t.is_finite() {
            return -1.0e6;
        }
        HEADER + ((t - self.left) as f32) * self.pps
    }

    pub fn t(&self, x: f32) -> f64 {
        self.left + f64::from((x - HEADER) / self.pps)
    }

    /// Zooms to `pps`, keeping the time under `x` where it is.
    pub fn zoom_at(&mut self, pps: f32, x: f32) {
        let at = self.t(x);
        self.pps = pps.clamp(MIN_PPS, MAX_PPS);
        self.left = (at - f64::from((x - HEADER) / self.pps)).max(0.0);
    }

    /// Shows `0 .. duration` across `width` pixels of rows, with a margin.
    pub fn fit(&mut self, duration: f64, width: f32) {
        let room = (width - HEADER - 24.0).max(40.0);
        let duration = duration.max(1.0) as f32;
        self.pps = (room / duration).clamp(MIN_PPS, MAX_PPS);
        self.left = 0.0;
    }

    /// Scrolls the least that brings `t` into rows `width` wide.
    pub fn reveal(&mut self, t: f64, width: f32) {
        let span = f64::from((width - HEADER).max(1.0) / self.pps);
        if t < self.left {
            self.left = (t - span * 0.1).max(0.0);
        } else if t > self.left + span * 0.95 {
            self.left = t - span * 0.1;
        }
    }
}

/// Each track's row: its top below the ruler (before scrolling) and height.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Rows {
    pub tops: Vec<f32>,
    pub heights: Vec<f32>,
    pub total: f32,
}

impl Rows {
    pub fn of(doc: &Document) -> Self {
        let mut rows = Self::default();
        for track in &doc.tracks {
            rows.tops.push(rows.total);
            let h = row_height(track.kind);
            rows.heights.push(h);
            rows.total += h;
        }
        rows
    }

    /// The row under `y` (window-local, scrolled by `top`).
    pub fn at(&self, y: f32, top: f32) -> Option<usize> {
        let y = y - RULER + top;
        self.tops
            .iter()
            .zip(&self.heights)
            .position(|(t, h)| y >= *t && y < t + h)
    }

    /// A row's top on screen.
    pub fn screen_top(&self, row: usize, top: f32) -> f32 {
        RULER + self.tops.get(row).copied().unwrap_or(0.0) - top
    }
}

/// The ruler's step between labelled ticks for `pps`: the least of a
/// fixed set that leaves room for a label, and how many minor ticks
/// between them.
pub fn ruler_step(pps: f32, fps: f64) -> (f64, u32) {
    let frame = if fps > 0.0 {
        1.0 / fps
    } else {
        0.04
    };
    let steps = [
        (frame, 1),
        (frame * 5.0, 5),
        (0.5, 5),
        (1.0, 4),
        (2.0, 4),
        (5.0, 5),
        (10.0, 5),
        (30.0, 6),
        (60.0, 4),
        (120.0, 4),
        (300.0, 5),
        (600.0, 5),
        (1800.0, 6),
        (3600.0, 4),
    ];
    steps
        .iter()
        .copied()
        .find(|(step, _)| (*step as f32) * pps >= 64.0)
        .unwrap_or((3600.0, 4))
}

/// A ruler label for `t`: `m:ss`, with frames once a step is under a
/// second.
pub fn ruler_label(t: f64, step: f64, fps: f64) -> String {
    let t = t.max(0.0);
    let whole = t.floor();
    let minutes = (whole / 60.0).floor() as u64;
    let seconds = (whole as u64) % 60;
    if step < 1.0 - 1e-9 {
        let frames = ((t - whole) * fps).round() as u64;
        format!("{minutes}:{seconds:02}:{frames:02}")
    } else if minutes >= 60 {
        format!("{}:{:02}:{seconds:02}", minutes / 60, minutes % 60)
    } else {
        format!("{minutes}:{seconds:02}")
    }
}

/// `t` as a timecode, `hh:mm:ss:ff`.
pub fn timecode(t: f64, fps: f64) -> String {
    let fps = if fps > 0.0 {
        fps
    } else {
        25.0
    };
    let frames_total = (t.max(0.0) * fps).round() as u64;
    let per = fps.round().max(1.0) as u64;
    let frames = frames_total % per;
    let secs = frames_total / per;
    format!(
        "{:02}:{:02}:{:02}:{frames:02}",
        secs / 3600,
        (secs / 60) % 60,
        secs % 60
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn time_and_pixels_round_trip() {
        let mut cam = Camera {
            pps: 50.0,
            left: 2.0,
            top: 0.0,
        };
        assert_eq!(cam.x(2.0), HEADER);
        assert!((cam.t(cam.x(7.5)) - 7.5).abs() < 1e-6);
        cam.zoom_at(100.0, HEADER + 250.0);
        assert!((cam.t(HEADER + 250.0) - 7.0).abs() < 1e-6);
    }

    #[test]
    fn ruler_steps_leave_room_for_labels() {
        assert_eq!(ruler_step(60.0, 25.0).0, 2.0);
        assert_eq!(ruler_step(2000.0, 25.0).0, 0.04);
        assert_eq!(ruler_label(83.0, 1.0, 25.0), "1:23");
        assert_eq!(ruler_label(1.48, 0.2, 25.0), "0:01:12");
        assert_eq!(timecode(15.2, 25.0), "00:00:15:05");
    }
}
