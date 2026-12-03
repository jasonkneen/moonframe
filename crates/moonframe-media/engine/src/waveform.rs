//! A file's waveform: [`moonframe_media::peaks`] over all its sound, kept
//! as `peaks.json` (`{ "rate": 100, "peaks": [...] }`) in its cache folder.

use {
    crate::{audio::AudioSource, cache},
    moonframe_media::peaks::{PER_SECOND, Peaks},
    serde_json::{Value, json},
    std::path::{Path, PathBuf},
};

/// The rate sound is read at to find peaks: high enough to keep them.
const RATE: u32 = 24_000;
/// A stretch read at a time, frames.
const STRETCH: usize = RATE as usize;

/// Where `path`'s peaks are, made unless they are there already, and how
/// many there are.
pub fn peaks(path: &str, dir: &Path, duration: f64) -> Result<(PathBuf, usize), String> {
    let file = dir.join("peaks.json");
    if let Some(peaks) = read(&file) {
        return Ok((file, peaks.len()));
    }
    let mut source = AudioSource::open(path, RATE, 1)?;
    let mut peaks = Peaks::new(RATE, PER_SECOND);
    let mut samples = Vec::with_capacity(STRETCH);
    let mut at = 0.;
    // Read to the end the container gives, or a little past it.
    let end = if duration > 0. {
        duration + 1.
    } else {
        f64::INFINITY
    };
    while at < end {
        samples.clear();
        source.read(at, STRETCH, &mut samples)?;
        peaks.feed(&samples, 1);
        at += STRETCH as f64 / f64::from(RATE);
        if source.ended() {
            break;
        }
    }
    let mut peaks = peaks.finish();
    // The stretch past the end is silence: not the file's.
    if duration > 0. {
        peaks.truncate((duration * f64::from(PER_SECOND)).ceil() as usize);
    }
    let rounded: Vec<f64> = peaks
        .iter()
        .map(|peak| (f64::from(*peak) * 1000.).round() / 1000.)
        .collect();
    cache::write(
        &file,
        json!({ "rate": PER_SECOND, "peaks": rounded })
            .to_string()
            .as_bytes(),
    )?;
    Ok((file, rounded.len()))
}

/// The peaks kept in `file`, if it is there and whole.
pub fn read(file: &Path) -> Option<Vec<f32>> {
    let value: Value = serde_json::from_str(&std::fs::read_to_string(file).ok()?).ok()?;
    Some(
        value
            .get("peaks")?
            .as_array()?
            .iter()
            .map(|peak| peak.as_f64().unwrap_or(0.) as f32)
            .collect(),
    )
}
