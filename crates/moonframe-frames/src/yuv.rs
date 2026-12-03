//! How a video frame's luma and chroma make colour: the matrix and the
//! range its decoder says it uses. `ui.video`'s shader and its probes use
//! the same sums, from [`Yuv::transform`].

use crate::Format;

/// The colour matrix a video frame's samples were made with.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Matrix {
    /// HD video, and the default.
    #[default]
    Bt709,
    /// Standard definition.
    Bt601,
    /// UHD and HDR video (non-constant luminance).
    Bt2020,
}

impl Matrix {
    /// The matrix stored as `value` in a slot.
    pub fn from_raw(value: u32) -> Self {
        match value {
            1 => Self::Bt601,
            2 => Self::Bt2020,
            _ => Self::Bt709,
        }
    }

    /// What a slot stores for it.
    pub fn raw(self) -> u32 {
        match self {
            Self::Bt709 => 0,
            Self::Bt601 => 1,
            Self::Bt2020 => 2,
        }
    }

    /// Red's and blue's share of luma.
    fn weights(self) -> (f32, f32) {
        match self {
            Self::Bt709 => (0.2126, 0.0722),
            Self::Bt601 => (0.299, 0.114),
            Self::Bt2020 => (0.2627, 0.0593),
        }
    }
}

/// A video frame's matrix and range.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Yuv {
    pub matrix: Matrix,
    /// Code values span the whole range (JPEG-style) rather than video's
    /// 16 to 235.
    pub full_range: bool,
}

/// From samples as a texture reads them (0 to 1 over the word) to
/// gamma-encoded RGB: `y * y_scale - y_offset`, likewise for the chroma
/// pair, then `rows` times that.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Transform {
    pub y_scale: f32,
    pub y_offset: f32,
    pub c_scale: f32,
    pub c_offset: f32,
    pub rows: [[f32; 3]; 3],
}

impl Yuv {
    /// How samples of `format` turn into colour.
    pub fn transform(self, format: Format) -> Transform {
        // A sample read as 0 to 1 times this is its code value: 10-bit
        // samples sit at the top of their 16-bit word.
        let (unit, bits) = match format {
            Format::P010 => (65535. / 64., 10),
            _ => (255., 8),
        };
        let step = (1u32 << (bits - 8)) as f32;
        let (y_low, y_span, c_mid, c_span) = if self.full_range {
            let top = ((1u32 << bits) - 1) as f32;
            (0., top, 128. * step, top)
        } else {
            (16. * step, 219. * step, 128. * step, 224. * step)
        };
        let (red, blue) = self.matrix.weights();
        let green = 1. - red - blue;
        Transform {
            y_scale: unit / y_span,
            y_offset: y_low / y_span,
            c_scale: unit / c_span,
            c_offset: c_mid / c_span,
            rows: [
                [1., 0., 2. * (1. - red)],
                [
                    1.,
                    -2. * blue * (1. - blue) / green,
                    -2. * red * (1. - red) / green,
                ],
                [1., 2. * (1. - blue), 0.],
            ],
        }
    }
}

impl Transform {
    /// The colour of samples `y`, `cb`, `cr`, each read as 0 to 1.
    pub fn rgb(&self, y: f32, cb: f32, cr: f32) -> [f32; 3] {
        let luma = y * self.y_scale - self.y_offset;
        let blue = cb * self.c_scale - self.c_offset;
        let red = cr * self.c_scale - self.c_offset;
        self.rows
            .map(|row| row[0] * luma + row[1] * blue + row[2] * red)
    }

    /// The other way: the samples (Y, Cb, Cr, each as a texture reads it)
    /// that make `rgb`, for drawing into a video frame, such as subtitles.
    pub fn samples(&self, [red, green, blue]: [f32; 3]) -> [f32; 3] {
        // The rows hold 2 (1 - Kr) and 2 (1 - Kb), which give the weights.
        let red_weight = 1. - self.rows[0][2] / 2.;
        let blue_weight = 1. - self.rows[2][1] / 2.;
        let luma = red_weight * red + (1. - red_weight - blue_weight) * green + blue_weight * blue;
        let cb = (blue - luma) / self.rows[2][1];
        let cr = (red - luma) / self.rows[0][2];
        [
            (luma + self.y_offset) / self.y_scale,
            (cb + self.c_offset) / self.c_scale,
            (cr + self.c_offset) / self.c_scale,
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn near(got: [f32; 3], wanted: [f32; 3]) {
        for (got, wanted) in got.into_iter().zip(wanted) {
            assert!((got - wanted).abs() < 0.003, "{got} is not {wanted}");
        }
    }

    #[test]
    fn video_black_and_white_are_16_and_235() {
        let transform = Yuv::default().transform(Format::Nv12);
        near(transform.rgb(16. / 255., 128. / 255., 128. / 255.), [0.; 3]);
        near(
            transform.rgb(235. / 255., 128. / 255., 128. / 255.),
            [1.; 3],
        );
    }

    #[test]
    fn ten_bit_white_sits_at_the_top_of_its_word() {
        let transform = Yuv {
            matrix: Matrix::Bt2020,
            full_range: false,
        }
        .transform(Format::P010);
        let word = |code: f32| code * 64. / 65535.;
        near(transform.rgb(word(940.), word(512.), word(512.)), [1.; 3]);
        near(transform.rgb(word(64.), word(512.), word(512.)), [0.; 3]);
    }

    #[test]
    fn bt709_red_comes_back_red() {
        // Pure red in BT.709 video range: Y 63, Cb 102, Cr 240.
        let transform = Yuv::default().transform(Format::Nv12);
        near(transform.rgb(63. / 255., 102. / 255., 240. / 255.), [
            1., 0., 0.,
        ]);
    }

    #[test]
    fn colour_to_samples_and_back_is_the_same_colour() {
        for matrix in [Matrix::Bt709, Matrix::Bt601, Matrix::Bt2020] {
            for (format, full_range) in [(Format::Nv12, false), (Format::P010, true)] {
                let transform = Yuv { matrix, full_range }.transform(format);
                let colour = [0.9, 0.3, 0.1];
                let [y, cb, cr] = transform.samples(colour);
                near(transform.rgb(y, cb, cr), colour);
            }
        }
    }

    #[test]
    fn matrices_survive_the_trip_through_a_slot() {
        for matrix in [Matrix::Bt709, Matrix::Bt601, Matrix::Bt2020] {
            assert_eq!(Matrix::from_raw(matrix.raw()), matrix);
        }
    }
}
