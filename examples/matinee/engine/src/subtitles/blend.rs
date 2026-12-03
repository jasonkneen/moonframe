//! Drawing into a video frame's planes: a box of pixels, each with its
//! own opacity and colour, blended into the luma rows and, a two by two
//! block at a time, the chroma rows. Colours are SDR and gamma-encoded,
//! and are encoded as the video is first, so white stays a paper white
//! over HDR rather than the brightest the screen can do.

use moonframe_frames::{Format, FrameInfo, Transform};

/// Display white for subtitles over HDR video: 203 cd/m², as BT.2408 asks.
const HDR_WHITE: f32 = 203. / 10_000.;

/// How the video's values are encoded, which subtitle colours must match.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Transfer {
    Sdr,
    Pq,
    Hlg,
}

impl Transfer {
    /// A gamma-encoded SDR value as the video encodes it.
    fn encode(self, value: f32) -> f32 {
        match self {
            Self::Sdr => value,
            Self::Hlg => value * 0.75,
            Self::Pq => pq(srgb_linear(value) * HDR_WHITE),
        }
    }
}

fn srgb_linear(value: f32) -> f32 {
    if value <= 0.04045 {
        value / 12.92
    } else {
        ((value + 0.055) / 1.055).powf(2.4)
    }
}

/// SMPTE ST 2084's encoding of a linear value, 1 being 10,000 cd/m².
fn pq(linear: f32) -> f32 {
    let (m1, m2) = (0.159_301_76, 78.843_75);
    let (c1, c2, c3) = (0.835_937_5, 18.851_563, 18.6875);
    let power = linear.max(0.).powf(m1);
    ((c1 + c2 * power) / (1. + c3 * power)).powf(m2)
}

/// A frame to draw into, and how its samples make colour.
pub struct Target<'a> {
    pub info: &'a FrameInfo,
    pub planes: &'a mut [u8],
    pub transform: Transform,
    pub transfer: Transfer,
}

impl Target<'_> {
    /// The samples (Y, Cb, Cr) of an SDR colour, 0 to 255 each.
    pub fn samples(&self, [red, green, blue]: [u8; 3]) -> [f32; 3] {
        let encode = |value: u8| self.transfer.encode(f32::from(value) / 255.);
        self.transform
            .samples([encode(red), encode(green), encode(blue)])
    }

    fn wide(&self) -> bool {
        self.info.format == Format::P010
    }

    fn read(&self, at: usize) -> f32 {
        if self.wide() {
            f32::from(u16::from_le_bytes([self.planes[at], self.planes[at + 1]])) / 65535.
        } else {
            f32::from(self.planes[at]) / 255.
        }
    }

    fn write(&mut self, at: usize, value: f32) {
        let value = value.clamp(0., 1.);
        if self.wide() {
            // Ten bits at the top of the word, as P010 keeps them.
            let code = ((value * 65535. / 64.).round() as u16) << 6;
            self.planes[at..at + 2].copy_from_slice(&code.to_le_bytes());
        } else {
            self.planes[at] = (value * 255.).round() as u8;
        }
    }

    fn mix(&mut self, at: usize, toward: f32, amount: f32) {
        let value = self.read(at);
        self.write(at, value + (toward - value) * amount);
    }

    /// Blends a `width` by `height` box at `left`, `top` (frame pixels,
    /// clipped to the frame), whose pixel `x`, `y` is `pixel(x, y)`: its
    /// opacity (0 to 1) and samples.
    pub fn blend(
        &mut self,
        (left, top): (i64, i64),
        (width, height): (i64, i64),
        pixel: impl Fn(i64, i64) -> (f32, [f32; 3]),
    ) {
        let size = self.info.format.bytes_per_pixel();
        let stride = self.info.stride as usize;
        let (frame_width, frame_height) = (i64::from(self.info.width), i64::from(self.info.height));
        let inside = |x: i64, y: i64| x >= 0 && y >= 0 && x < width && y < height;
        let (right, bottom) = (
            (left + width).min(frame_width),
            (top + height).min(frame_height),
        );
        for y in top.max(0)..bottom {
            for x in left.max(0)..right {
                let (amount, [luma, _, _]) = pixel(x - left, y - top);
                if amount > 0. {
                    self.mix(y as usize * stride + x as usize * size, luma, amount);
                }
            }
        }
        let chroma = self.info.height as usize * stride;
        for y in top.max(0) / 2..(bottom + 1) / 2 {
            for x in left.max(0) / 2..(right + 1) / 2 {
                let (mut total, mut blue, mut red) = (0., 0., 0.);
                for corner in 0..4 {
                    let (inner_x, inner_y) = (x * 2 + corner % 2 - left, y * 2 + corner / 2 - top);
                    if inside(inner_x, inner_y) {
                        let (amount, [_, cb, cr]) = pixel(inner_x, inner_y);
                        total += amount;
                        blue += amount * cb;
                        red += amount * cr;
                    }
                }
                if total > 0. {
                    let at = chroma + y as usize * stride + x as usize * 2 * size;
                    self.mix(at, blue / total, total / 4.);
                    self.mix(at + size, red / total, total / 4.);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use {
        super::*,
        moonframe_frames::{Pattern, Yuv},
    };

    #[test]
    fn hdr_white_lands_near_58_percent_pq() {
        let white = Transfer::Pq.encode(1.);
        assert!((white - 0.58).abs() < 0.01, "{white}");
        assert!(pq(1.) > 0.999);
    }

    #[test]
    fn an_opaque_white_box_turns_its_pixels_white() {
        let info = FrameInfo {
            number: 1,
            width: 4,
            height: 2,
            format: Format::P010,
            stride: 8,
            time: 0,
            pattern: Pattern::Rggb,
            yuv: Yuv::default(),
        };
        let mut planes = vec![0u8; info.bytes()];
        let transform = info.yuv.transform(info.format);
        let mut target = Target {
            info: &info,
            planes: &mut planes,
            transform,
            transfer: Transfer::Sdr,
        };
        let white = target.samples([255; 3]);
        target.blend((0, 0), (2, 2), |_, _| (1., white));
        // Luma 940 in ten bits, at the top of its word; the box's chroma
        // pair is neutral (512).
        let word = |at: usize| u16::from_le_bytes([planes[at], planes[at + 1]]) >> 6;
        assert_eq!((word(0), word(2), word(8)), (940, 940, 940));
        assert_eq!(word(4), 0);
        assert_eq!((word(16), word(18)), (512, 512));
        assert_eq!(word(20), 0);
    }
}
