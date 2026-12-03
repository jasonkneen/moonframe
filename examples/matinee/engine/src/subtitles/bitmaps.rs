//! Picture subtitles (PGS from Blu-ray, VobSub from DVD, DVB): FFmpeg
//! decodes each into palette pictures with a place, and they show until
//! their end, or until the next one (an empty one clears the screen).

#![allow(unsafe_code, reason = "FFmpeg's subtitle rectangles")]

use {
    super::blend::Target,
    ffmpeg_next::codec::subtitle::{Rect, RectIter},
};

/// The most events kept: a film's worth of PGS is a few thousand.
const KEEP: usize = 4096;

/// A picture: palette indices, and the palette as RGBA.
struct Picture {
    x: i64,
    y: i64,
    width: i64,
    height: i64,
    pixels: Vec<u8>,
    palette: Vec<[u8; 4]>,
}

struct Event {
    start: f64,
    end: Option<f64>,
    pictures: Vec<Picture>,
}

pub struct Bitmaps {
    /// In start order.
    events: Vec<Event>,
    /// The size the pictures are placed in: the video's, unless the
    /// stream says otherwise.
    canvas: (u32, u32),
}

impl Bitmaps {
    pub fn new(canvas: (u32, u32)) -> Self {
        Self {
            events: Vec::new(),
            canvas,
        }
    }

    /// One decoded subtitle, shown from `start` until `end` (seconds) or
    /// the next.
    pub fn event(&mut self, start: f64, end: Option<f64>, rects: RectIter<'_>) {
        let mut pictures = Vec::new();
        for rect in rects {
            let Rect::Bitmap(bitmap) = rect else {
                continue;
            };
            let raw = unsafe { &*bitmap.as_ptr() };
            let (width, height) = (i64::from(raw.w), i64::from(raw.h));
            if width <= 0 || height <= 0 || raw.data[0].is_null() || raw.data[1].is_null() {
                continue;
            }
            let stride = raw.linesize[0] as usize;
            let mut pixels = Vec::with_capacity((width * height) as usize);
            for row in 0..height as usize {
                let line = unsafe {
                    std::slice::from_raw_parts(raw.data[0].add(row * stride), width as usize)
                };
                pixels.extend_from_slice(line);
            }
            // FFmpeg's palettes are 32-bit ARGB in the machine's order.
            let palette = (0..raw.nb_colors.clamp(0, 256) as usize)
                .map(|index| {
                    let word = unsafe { raw.data[1].cast::<u32>().add(index).read_unaligned() };
                    let [alpha, red, green, blue] = word.to_be_bytes();
                    [red, green, blue, alpha]
                })
                .collect();
            pictures.push(Picture {
                x: i64::from(raw.x),
                y: i64::from(raw.y),
                width,
                height,
                pixels,
                palette,
            });
        }
        // The one before shows until this one, if it had no end.
        let at = self.events.partition_point(|event| event.start < start);
        if at > 0 {
            let before = &mut self.events[at - 1];
            if before.end.is_none_or(|end| end > start) {
                before.end = Some(start);
            }
        }
        let event = Event {
            start,
            end,
            pictures,
        };
        // A seek reads some again: the same start replaces the old one.
        match self.events.get_mut(at) {
            Some(same) if (same.start - start).abs() < 0.001 => *same = event,
            _ => self.events.insert(at, event),
        }
        if self.events.len() > KEEP {
            self.events.drain(..self.events.len() - KEEP);
        }
    }

    /// Draws what shows at `seconds`, scaled from the canvas to the frame.
    pub fn draw(&self, target: &mut Target<'_>, seconds: f64) {
        let at = self.events.partition_point(|event| event.start <= seconds);
        let Some(event) = at.checked_sub(1).map(|index| &self.events[index]) else {
            return;
        };
        if event.end.is_some_and(|end| seconds >= end) {
            return;
        }
        let (canvas_width, canvas_height) = (
            f64::from(self.canvas.0.max(1)),
            f64::from(self.canvas.1.max(1)),
        );
        let scale_x = f64::from(target.info.width) / canvas_width;
        let scale_y = f64::from(target.info.height) / canvas_height;
        for picture in &event.pictures {
            let colors: Vec<(f32, [f32; 3])> = picture
                .palette
                .iter()
                .map(|[red, green, blue, alpha]| {
                    (
                        f32::from(*alpha) / 255.,
                        target.samples([*red, *green, *blue]),
                    )
                })
                .collect();
            let left = (picture.x as f64 * scale_x).round() as i64;
            let top = (picture.y as f64 * scale_y).round() as i64;
            let width = (picture.width as f64 * scale_x).round() as i64;
            let height = (picture.height as f64 * scale_y).round() as i64;
            target.blend((left, top), (width, height), |x, y| {
                // Nearest source pixel: PGS is drawn at the video's size.
                let source_x = ((x as f64 / scale_x) as i64).min(picture.width - 1);
                let source_y = ((y as f64 / scale_y) as i64).min(picture.height - 1);
                let index = picture.pixels[(source_y * picture.width + source_x) as usize];
                colors
                    .get(usize::from(index))
                    .copied()
                    .unwrap_or((0., [0.; 3]))
            });
        }
    }
}
