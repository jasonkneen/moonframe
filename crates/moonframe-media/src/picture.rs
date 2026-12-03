//! Frames as RGBA8 rows, top to bottom: fitting a source into the sequence's
//! frame and laying it over what is below.

/// A rectangle of a frame, in pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rect {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

/// Where a `width` by `height` picture goes in a `into_width` by
/// `into_height` frame: as large as fits whole, centred. Sizes are even,
/// which scalers and encoders of 4:2:0 prefer.
pub fn fit(width: u32, height: u32, into_width: u32, into_height: u32) -> Rect {
    if width == 0 || height == 0 || into_width == 0 || into_height == 0 {
        return Rect {
            x: 0,
            y: 0,
            width: 0,
            height: 0,
        };
    }
    let scale =
        (f64::from(into_width) / f64::from(width)).min(f64::from(into_height) / f64::from(height));
    let even = |value: f64, most: u32| ((value.round() as u32) & !1).clamp(2.min(most), most);
    let (fitted_width, fitted_height) = (
        even(f64::from(width) * scale, into_width),
        even(f64::from(height) * scale, into_height),
    );
    Rect {
        x: (into_width - fitted_width) / 2,
        y: (into_height - fitted_height) / 2,
        width: fitted_width,
        height: fitted_height,
    }
}

/// A frame the size of the sequence's, scaled to at most `longest` pixels
/// on its longer side, even.
pub fn preview_size(width: u32, height: u32, longest: u32) -> (u32, u32) {
    let scale = f64::from(longest) / f64::from(width.max(height).max(1));
    if scale >= 1. {
        return ((width & !1).max(2), (height & !1).max(2));
    }
    let even = |value: u32| ((f64::from(value) * scale).round() as u32 & !1).max(2);
    (even(width), even(height))
}

/// A frame of RGBA8 pixels.
pub struct Canvas {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

impl Canvas {
    /// A black frame.
    pub fn new(width: u32, height: u32) -> Self {
        let mut canvas = Self {
            width,
            height,
            pixels: Vec::new(),
        };
        canvas.clear();
        canvas
    }

    /// Back to opaque black.
    pub fn clear(&mut self) {
        let size = self.width as usize * self.height as usize * 4;
        self.pixels.clear();
        self.pixels.resize(size, 0);
        for alpha in self.pixels.iter_mut().skip(3).step_by(4) {
            *alpha = 255;
        }
    }

    /// Lays `pixels` (`rect`'s size, RGBA8 rows of `stride` bytes) over
    /// `rect`, at `opacity`.
    pub fn lay(&mut self, rect: Rect, pixels: &[u8], stride: usize, opacity: f32) {
        let width = rect.width.min(self.width.saturating_sub(rect.x)) as usize;
        let height = rect.height.min(self.height.saturating_sub(rect.y)) as usize;
        let row_bytes = width * 4;
        let canvas_stride = self.width as usize * 4;
        let opacity = opacity.clamp(0., 1.);
        if opacity <= 0. {
            return;
        }
        let keep = (opacity * 256.).round() as u32;
        for row in 0..height {
            let Some(from) = pixels.get(row * stride..row * stride + row_bytes) else {
                return;
            };
            let at = (rect.y as usize + row) * canvas_stride + rect.x as usize * 4;
            let to = &mut self.pixels[at..at + row_bytes];
            if keep >= 256 {
                to.copy_from_slice(from);
                continue;
            }
            for (over, under) in from.iter().zip(to.iter_mut()) {
                let mixed = (u32::from(*over) * keep + u32::from(*under) * (256 - keep)) >> 8;
                *under = mixed as u8;
            }
        }
    }

    /// The frame as NV12, BT.709 limited range, as encoders take it: a
    /// luma plane (`width` bytes a row) and a half-height plane of Cb, Cr
    /// pairs. The size must be even. Rows are shared among threads.
    pub fn to_nv12(&self) -> (Vec<u8>, Vec<u8>) {
        let (width, height) = (self.width as usize, self.height as usize);
        let mut luma = vec![0u8; width * height];
        let mut chroma = vec![128u8; width * height.div_ceil(2)];
        if width == 0 || height < 2 {
            return (luma, chroma);
        }
        let threads = std::thread::available_parallelism().map_or(1, |count| count.get().min(8));
        // Pairs of rows a thread takes.
        let pairs = (height / 2).div_ceil(threads).max(1);
        std::thread::scope(|scope| {
            let bands = luma
                .chunks_mut(pairs * 2 * width)
                .zip(chroma.chunks_mut(pairs * width))
                .zip(self.pixels.chunks(pairs * 2 * width * 4));
            for ((luma, chroma), rgba) in bands {
                scope.spawn(move || nv12_band(rgba, width, luma, chroma));
            }
        });
        (luma, chroma)
    }
}

/// Converts rows of RGBA, two at a time, into NV12 planes.
fn nv12_band(rgba: &[u8], width: usize, luma: &mut [u8], chroma: &mut [u8]) {
    let y = |r: i32, g: i32, b: i32| {
        (16 + ((11_966 * r + 40_254 * g + 4_064 * b + 32_768) >> 16)) as u8
    };
    for (pair, (rows, uv)) in rgba
        .chunks(width * 8)
        .zip(chroma.chunks_mut(width))
        .enumerate()
    {
        let (top, bottom) = rows.split_at(rows.len().min(width * 4));
        for x in (0..width).step_by(2) {
            let mut sum = [0i32; 3];
            for (row, line) in [top, bottom].into_iter().enumerate() {
                for dx in 0..2 {
                    let Some(pixel) = line.get((x + dx) * 4..(x + dx) * 4 + 3) else {
                        continue;
                    };
                    let (r, g, b) = (
                        i32::from(pixel[0]),
                        i32::from(pixel[1]),
                        i32::from(pixel[2]),
                    );
                    if let Some(slot) = luma.get_mut((pair * 2 + row) * width + x + dx) {
                        *slot = y(r, g, b);
                    }
                    sum[0] += r;
                    sum[1] += g;
                    sum[2] += b;
                }
            }
            let [r, g, b] = sum.map(|channel| (channel + 2) / 4);
            let cb = 128 + ((-6_596 * r - 22_189 * g + 28_784 * b + 32_768) >> 16);
            let cr = 128 + ((28_784 * r - 26_145 * g - 2_639 * b + 32_768) >> 16);
            if let Some(slot) = uv.get_mut(x..x + 2) {
                slot[0] = cb.clamp(16, 240) as u8;
                slot[1] = cr.clamp(16, 240) as u8;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nv12_follows_bt709_limited_range() {
        let mut canvas = Canvas::new(4, 4);
        assert_eq!(canvas.to_nv12().0[0], 16, "black");
        for (i, pixel) in canvas.pixels.chunks_mut(4).enumerate() {
            let colour: [u8; 3] = if i % 4 < 2 {
                [255, 255, 255]
            } else {
                [255, 0, 0]
            };
            pixel[..3].copy_from_slice(&colour);
        }
        let (luma, chroma) = canvas.to_nv12();
        assert_eq!(luma.len(), 16);
        assert_eq!(chroma.len(), 8);
        assert_eq!(luma[0], 235, "white");
        assert_eq!((chroma[0], chroma[1]), (128, 128), "white has no colour");
        // Red, by BT.709: Y 63, Cb 102, Cr 240.
        assert_eq!(luma[2], 63);
        assert_eq!((chroma[2], chroma[3]), (102, 240));
        assert_eq!(luma[15], 63, "every band is converted");
    }

    #[test]
    fn a_picture_fits_whole_and_centred() {
        assert_eq!(fit(1920, 1080, 1280, 720), Rect {
            x: 0,
            y: 0,
            width: 1280,
            height: 720
        });
        assert_eq!(fit(1080, 1920, 1280, 720), Rect {
            x: 438,
            y: 0,
            width: 404,
            height: 720
        });
        assert_eq!(fit(4000, 1000, 400, 400), Rect {
            x: 0,
            y: 150,
            width: 400,
            height: 100
        });
        assert_eq!(fit(0, 10, 100, 100).width, 0);
    }

    #[test]
    fn previews_shrink_to_the_longest_side_and_never_grow() {
        assert_eq!(preview_size(1920, 1080, 1280), (1280, 720));
        assert_eq!(preview_size(1080, 1920, 1280), (720, 1280));
        assert_eq!(preview_size(640, 360, 1280), (640, 360));
    }

    #[test]
    fn layers_cover_or_blend_what_is_below() {
        let mut canvas = Canvas::new(4, 2);
        assert_eq!(&canvas.pixels[..4], &[0, 0, 0, 255]);
        let white = [255u8; 2 * 2 * 4];
        canvas.lay(
            Rect {
                x: 1,
                y: 0,
                width: 2,
                height: 2,
            },
            &white,
            8,
            1.,
        );
        assert_eq!(&canvas.pixels[..8], &[0, 0, 0, 255, 255, 255, 255, 255]);
        canvas.clear();
        canvas.lay(
            Rect {
                x: 0,
                y: 0,
                width: 2,
                height: 2,
            },
            &white,
            8,
            0.5,
        );
        assert_eq!(canvas.pixels[0], 127);
        assert_eq!(canvas.pixels[3], 255);
        canvas.lay(
            Rect {
                x: 3,
                y: 1,
                width: 2,
                height: 2,
            },
            &white,
            8,
            1.,
        );
        assert_eq!(
            canvas.pixels[canvas.pixels.len() - 4],
            255,
            "clipped at the edge"
        );
    }
}
