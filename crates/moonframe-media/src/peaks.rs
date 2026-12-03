//! A waveform's peaks: the loudest sample of each slice of a second, 0 to
//! 1, every channel together.

/// Slices a second, by default.
pub const PER_SECOND: u32 = 100;

/// Peaks gathered from samples as they are decoded.
pub struct Peaks {
    rate: u32,
    per_second: u32,
    /// Frames seen so far.
    frames: u64,
    peaks: Vec<f32>,
}

impl Peaks {
    /// For sound of `rate` frames a second, `per_second` peaks a second.
    pub fn new(rate: u32, per_second: u32) -> Self {
        Self {
            rate: rate.max(1),
            per_second: per_second.max(1),
            frames: 0,
            peaks: Vec::new(),
        }
    }

    /// Takes the next `samples`, `channels` interleaved.
    pub fn feed(&mut self, samples: &[f32], channels: usize) {
        for frame in samples.chunks(channels.max(1)) {
            let slice = (self.frames * u64::from(self.per_second) / u64::from(self.rate)) as usize;
            if self.peaks.len() <= slice {
                self.peaks.resize(slice + 1, 0.);
            }
            let loudest = frame
                .iter()
                .fold(0f32, |most, sample| most.max(sample.abs()));
            if let Some(peak) = self.peaks.get_mut(slice) {
                *peak = peak.max(loudest.min(1.));
            }
            self.frames += 1;
        }
    }

    pub fn finish(self) -> Vec<f32> {
        self.peaks
    }
}

/// `peaks` at `per_second`, taken down to at most `most` values by keeping
/// the loudest of each group; also the rate they end up at.
pub fn reduce(peaks: &[f32], per_second: f64, most: usize) -> (Vec<f32>, f64) {
    if peaks.len() <= most || most == 0 {
        return (peaks.to_vec(), per_second);
    }
    let group = peaks.len().div_ceil(most);
    let reduced = peaks
        .chunks(group)
        .map(|chunk| chunk.iter().copied().fold(0., f32::max))
        .collect();
    (reduced, per_second / group as f64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_slice_keeps_its_loudest_sample() {
        let mut peaks = Peaks::new(1000, 100);
        let mut samples = vec![0.1f32; 2 * 25];
        samples[3] = -0.8;
        peaks.feed(&samples, 2);
        peaks.feed(&[0.3, 0.0, 2.0, 0.0], 2);
        let peaks = peaks.finish();
        assert_eq!(peaks.len(), 3);
        assert!((peaks[0] - 0.8).abs() < 1e-6);
        assert!((peaks[1] - 0.1).abs() < 1e-6);
        assert!((peaks[2] - 1.).abs() < 1e-6, "clipped to 1");
    }

    #[test]
    fn reducing_keeps_the_loudest_of_each_group() {
        let (values, rate) = reduce(&[0.1, 0.5, 0.2, 0.9, 0.3], 100., 3);
        assert_eq!(values, [0.5, 0.9, 0.3]);
        assert!((rate - 50.).abs() < 1e-9);
        assert_eq!(reduce(&[0.1], 100., 3).0, [0.1]);
    }
}
