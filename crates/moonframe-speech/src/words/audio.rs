//! A media file's sound as engines want it, 16 kHz mono 16-bit WAV, and
//! that WAV cut into pieces at quiet moments for an engine that takes a
//! minute at a time.
//!
//! On macOS `afconvert` (Core Audio, part of the system) reads .mov, .mp4,
//! .m4a, .wav, .aiff and .mp3; anything else, or any other system, needs
//! `ffmpeg`.

// Only Apple's recognizer, on macOS, hears a file in pieces.
#![cfg_attr(not(target_os = "macos"), allow(dead_code))]

use {
    crate::{engine::Cancel, run},
    moonframe_providers::program,
    std::{
        fs::File,
        io::{BufReader, BufWriter, Read, Seek, SeekFrom, Write},
        ops::Range,
        path::{Path, PathBuf},
        time::Duration,
    },
};

/// Converting is quick; a file this slow to convert is stuck.
const CONVERT: Duration = Duration::from_secs(1800);
/// How finely loudness is measured to find a quiet moment, in seconds.
const WINDOW: f64 = 0.02;
/// How far back from a piece's longest end a cut may go, as a share of it.
const LOOK_BACK: f64 = 0.3;

/// Writes the sound of `media` to `out` as 16 kHz mono 16-bit WAV.
pub(crate) fn extract(media: &Path, out: &Path, cancel: &Cancel) -> Result<(), String> {
    // Already as engines want it: nothing to convert.
    if Wav::open(media).is_ok_and(|wav| wav.rate == crate::audio::RATE) {
        return std::fs::copy(media, out)
            .map(drop)
            .map_err(|error| format!("Could not read {}: {error}", media.display()));
    }
    let (input, output) = (media.as_os_str(), out.as_os_str());
    let mut tried = Vec::new();
    if cfg!(target_os = "macos")
        && let Some(afconvert) = find("afconvert")
    {
        let arguments = [
            "-f".as_ref(),
            "WAVE".as_ref(),
            "-d".as_ref(),
            "LEI16@16000".as_ref(),
            "-c".as_ref(),
            "1".as_ref(),
            input,
            output,
        ];
        match run::run("afconvert", &afconvert, arguments, cancel, CONVERT, &|_| {})?
            .ok("afconvert")
        {
            Ok(_) => return Ok(()),
            Err(problem) => tried.push(problem),
        }
    }
    if let Some(ffmpeg) = find("ffmpeg") {
        let arguments = [
            "-nostdin".as_ref(),
            "-loglevel".as_ref(),
            "error".as_ref(),
            "-y".as_ref(),
            "-i".as_ref(),
            input,
            "-vn".as_ref(),
            "-ac".as_ref(),
            "1".as_ref(),
            "-ar".as_ref(),
            "16000".as_ref(),
            "-c:a".as_ref(),
            "pcm_s16le".as_ref(),
            output,
        ];
        match run::run("ffmpeg", &ffmpeg, arguments, cancel, CONVERT, &|_| {})?.ok("ffmpeg") {
            Ok(_) => return Ok(()),
            Err(problem) => tried.push(problem),
        }
    } else {
        tried.push("Install ffmpeg to read this file's sound".into());
    }
    Err(format!(
        "Could not read the sound of {}. {}",
        media.display(),
        tried.join(" ")
    ))
}

fn find(name: &str) -> Option<PathBuf> {
    ["/usr/bin", "/opt/homebrew/bin", "/usr/local/bin"]
        .iter()
        .map(|dir| Path::new(dir).join(name))
        .find(|path| path.is_file())
        .or_else(|| program::find(name, &program::default_search_path()))
}

/// A 16-bit mono WAV file: where its samples are.
#[derive(Clone, Debug)]
pub(crate) struct Wav {
    path: PathBuf,
    rate: u32,
    /// Where the samples start in the file.
    offset: u64,
    /// How many there are.
    samples: u64,
}

impl Wav {
    /// Reads the header of the WAV at `path`, skipping chunks other than
    /// `fmt ` and `data` (afconvert adds `FLLR`).
    pub(crate) fn open(path: &Path) -> Result<Self, String> {
        let broken = |why: &str| format!("{} isn't a WAV file we can read: {why}", path.display());
        let mut file =
            BufReader::new(File::open(path).map_err(|error| broken(&error.to_string()))?);
        let mut riff = [0u8; 12];
        file.read_exact(&mut riff)
            .map_err(|error| broken(&error.to_string()))?;
        if &riff[0..4] != b"RIFF" || &riff[8..12] != b"WAVE" {
            return Err(broken("no RIFF header"));
        }
        let mut rate = None;
        let mut at = 12u64;
        loop {
            let mut head = [0u8; 8];
            if file.read_exact(&mut head).is_err() {
                return Err(broken("no data"));
            }
            let size = u64::from(u32::from_le_bytes([head[4], head[5], head[6], head[7]]));
            at += 8;
            match &head[0..4] {
                b"fmt " => {
                    let mut format = [0u8; 16];
                    file.read_exact(&mut format)
                        .map_err(|error| broken(&error.to_string()))?;
                    let channels = u16::from_le_bytes([format[2], format[3]]);
                    let bits = u16::from_le_bytes([format[14], format[15]]);
                    if channels != 1 || bits != 16 {
                        return Err(broken("not 16-bit mono"));
                    }
                    rate = Some(u32::from_le_bytes([
                        format[4], format[5], format[6], format[7],
                    ]));
                    file.seek(SeekFrom::Start(at + size + size % 2))
                        .map_err(|error| broken(&error.to_string()))?;
                },
                b"data" => {
                    let length = file
                        .get_ref()
                        .metadata()
                        .map_err(|error| broken(&error.to_string()))?
                        .len();
                    // A writer that never went back to fill in the size
                    // leaves it zero or past the end.
                    let size = if size == 0 || at + size > length {
                        length.saturating_sub(at)
                    } else {
                        size
                    };
                    return Ok(Self {
                        path: path.to_owned(),
                        rate: rate.ok_or_else(|| broken("data before its format"))?,
                        offset: at,
                        samples: size / 2,
                    });
                },
                _ => {
                    file.seek(SeekFrom::Start(at + size + size % 2))
                        .map_err(|error| broken(&error.to_string()))?;
                },
            }
            at += size + size % 2;
        }
    }

    /// How long it is.
    pub(crate) fn seconds(&self) -> f64 {
        self.seconds_at(self.samples)
    }

    /// Where `sample` is, in seconds.
    pub(crate) fn seconds_at(&self, sample: u64) -> f64 {
        if self.rate == 0 {
            return 0.0;
        }
        sample as f64 / f64::from(self.rate)
    }

    /// Its samples in pieces of at most `longest` seconds, each ending at the
    /// quietest moment of its last stretch so no word is cut in two.
    pub(crate) fn pieces(&self, longest: f64) -> Result<Vec<Range<u64>>, String> {
        let window = ((WINDOW * f64::from(self.rate)) as u64).max(1);
        let levels = self.levels(window)?;
        let per_piece = ((longest / WINDOW) as usize).max(1);
        Ok(cuts(&levels, per_piece)
            .windows(2)
            .map(|pair| {
                (pair[0] as u64 * window).min(self.samples)
                    ..(pair[1] as u64 * window).min(self.samples)
            })
            .filter(|range| !range.is_empty())
            .collect())
    }

    /// How loud each `window` of samples is.
    fn levels(&self, window: u64) -> Result<Vec<f32>, String> {
        let mut file = self.reader(0)?;
        let mut levels = Vec::with_capacity((self.samples / window + 1) as usize);
        let mut bytes = vec![0u8; window as usize * 2];
        let mut left = self.samples;
        while left > 0 {
            let take = left.min(window) as usize;
            file.read_exact(&mut bytes[..take * 2])
                .map_err(|error| format!("Could not read the audio: {error}"))?;
            let power = bytes[..take * 2]
                .as_chunks::<2>()
                .0
                .iter()
                .map(|pair| f32::from(i16::from_le_bytes(*pair)).powi(2))
                .sum::<f32>()
                / take as f32;
            levels.push(power);
            left -= take as u64;
        }
        Ok(levels)
    }

    fn reader(&self, sample: u64) -> Result<BufReader<File>, String> {
        let mut file =
            File::open(&self.path).map_err(|error| format!("Could not read the audio: {error}"))?;
        file.seek(SeekFrom::Start(self.offset + sample * 2))
            .map_err(|error| format!("Could not read the audio: {error}"))?;
        Ok(BufReader::new(file))
    }

    /// Writes the samples `piece` as a WAV file of their own at `out`.
    pub(crate) fn write_piece(&self, piece: &Range<u64>, out: &Path) -> Result<(), String> {
        let failed = |error: std::io::Error| format!("Could not cut the audio: {error}");
        let mut bytes = vec![0u8; ((piece.end - piece.start) * 2) as usize];
        self.reader(piece.start)?
            .read_exact(&mut bytes)
            .map_err(failed)?;
        let mut file = BufWriter::new(File::create(out).map_err(failed)?);
        file.write_all(&header(self.rate, bytes.len() as u32))
            .and_then(|()| file.write_all(&bytes))
            .and_then(|()| file.flush())
            .map_err(failed)
    }
}

/// A 16-bit mono WAV header for `data` bytes at `rate`.
fn header(rate: u32, data: u32) -> Vec<u8> {
    let mut out = crate::audio::wav(&[], rate);
    out[4..8].copy_from_slice(&(36 + data).to_le_bytes());
    out[40..44].copy_from_slice(&data.to_le_bytes());
    out
}

/// Where to cut a run of `levels` so no piece is longer than `longest` of
/// them: at the quietest level in the last stretch of each. Starts with 0
/// and ends with `levels.len()`.
pub(crate) fn cuts(levels: &[f32], longest: usize) -> Vec<usize> {
    let mut cuts = vec![0];
    let mut start = 0;
    while levels.len() - start > longest {
        let end = start + longest;
        let from = end - ((longest as f64 * LOOK_BACK) as usize).max(1);
        let quietest = (from..end)
            .min_by(|a, b| levels[*a].total_cmp(&levels[*b]))
            .unwrap_or(end);
        // Cut just after the quiet window, never where the piece began.
        start = (quietest + 1).max(start + 1);
        cuts.push(start);
    }
    cuts.push(levels.len());
    cuts
}
