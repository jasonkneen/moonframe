//! A file's sound, by time: decoded, resampled to the rate and channels it
//! is mixed at (interleaved `f32`), and handed out a stretch at a time.
//! Reading on from where the last stretch ended is cheap; anywhere else
//! seeks, then drops what comes before the time asked.

use {
    crate::video::origin,
    ffmpeg_next::{
        self as ffmpeg, ChannelLayout,
        format::{Sample, sample},
        media::Type,
        software::resampling,
        util::frame::Audio as Frame,
    },
    std::collections::VecDeque,
};

/// Closer than this to where reading stands, a stretch carries on from it.
const CONTINUOUS: f64 = 0.03;

pub struct AudioSource {
    input: ffmpeg::format::context::Input,
    stream: usize,
    base: f64,
    origin: f64,
    decoder: ffmpeg::decoder::Audio,
    resampler: Option<resampling::Context>,
    rate: u32,
    channels: u16,
    /// Samples decoded and not handed out yet; the first plays at `at`.
    buffer: VecDeque<f32>,
    at: Option<f64>,
    /// After a seek: the next decoded frame is lined up with `at`.
    aligning: bool,
    drained: bool,
}

impl AudioSource {
    /// `path`'s sound, to be read at `rate` with `channels`.
    pub fn open(path: &str, rate: u32, channels: u16) -> Result<Self, String> {
        let input = ffmpeg::format::input(&path).map_err(|error| format!("{path}: {error}"))?;
        let stream = input
            .streams()
            .best(Type::Audio)
            .ok_or_else(|| format!("{path}: no sound"))?;
        let (index, base) = (stream.index(), f64::from(stream.time_base()));
        let decoder = ffmpeg::codec::context::Context::from_parameters(stream.parameters())
            .and_then(|context| context.decoder().audio())
            .map_err(|error| format!("audio decoder: {error}"))?;
        let origin = origin(&input);
        Ok(Self {
            input,
            stream: index,
            base,
            origin,
            decoder,
            resampler: None,
            rate,
            channels,
            buffer: VecDeque::new(),
            at: None,
            aligning: false,
            drained: false,
        })
    }

    /// `frames` frames of sound from `at` seconds into the file, appended
    /// to `out`; silence past its end.
    pub fn read(&mut self, at: f64, frames: usize, out: &mut Vec<f32>) -> Result<(), String> {
        if self
            .at
            .is_none_or(|stands| (at - stands).abs() > CONTINUOUS)
        {
            self.seek(at);
        }
        let channels = usize::from(self.channels);
        let wanted = frames * channels;
        while self.buffer.len() < wanted && !self.drained {
            self.decode()?;
        }
        let take = wanted.min(self.buffer.len());
        out.extend(self.buffer.drain(..take));
        out.resize(out.len() + wanted - take, 0.);
        self.at = Some(at + frames as f64 / f64::from(self.rate));
        Ok(())
    }

    /// Whether everything in the file was handed out.
    pub fn ended(&self) -> bool {
        self.drained && self.buffer.is_empty()
    }

    fn seek(&mut self, at: f64) {
        let stamp = ((at + self.origin).max(0.) * f64::from(ffmpeg::ffi::AV_TIME_BASE)) as i64;
        if let Err(error) = self.input.seek(stamp, ..stamp) {
            eprintln!("seek to {at:.3}: {error}");
        }
        self.decoder.flush();
        self.resampler = None;
        self.buffer.clear();
        self.at = Some(at);
        self.aligning = true;
        self.drained = false;
    }

    /// Decodes one more frame into the buffer.
    fn decode(&mut self) -> Result<(), String> {
        let mut frame = Frame::empty();
        while self.decoder.receive_frame(&mut frame).is_err() {
            if self.drained {
                return Ok(());
            }
            self.feed()?;
        }
        if frame.channel_layout().is_empty() {
            frame.set_channel_layout(ChannelLayout::default(i32::from(frame.channels())));
        }
        let time = frame
            .timestamp()
            .or(frame.pts())
            .map(|stamp| stamp as f64 * self.base - self.origin);
        let samples = self.resample(&frame)?;
        let channels = usize::from(self.channels);
        if self.aligning {
            self.aligning = false;
            if let (Some(time), Some(want)) = (time, self.at) {
                // Frames to drop (decoded from before the time asked) or
                // silence to add (the sound starts after it).
                let off = ((want - time) * f64::from(self.rate)).round() as i64;
                if off > 0 {
                    let skip = (off as usize * channels).min(samples.len());
                    self.buffer.extend(&samples[skip..]);
                    // Still before it: line up the next frame too.
                    self.aligning = skip == samples.len();
                    return Ok(());
                }
                self.buffer
                    .extend(std::iter::repeat_n(0., (-off) as usize * channels));
            }
        }
        self.buffer.extend(samples);
        Ok(())
    }

    fn resample(&mut self, frame: &Frame) -> Result<Vec<f32>, String> {
        let resampler = match &mut self.resampler {
            Some(resampler) => resampler,
            None => self.resampler.insert(
                resampling::Context::get(
                    frame.format(),
                    frame.channel_layout(),
                    frame.rate(),
                    Sample::F32(sample::Type::Packed),
                    ChannelLayout::default(i32::from(self.channels)),
                    self.rate,
                )
                .map_err(|error| format!("resampler: {error}"))?,
            ),
        };
        let mut out = Frame::empty();
        resampler
            .run(frame, &mut out)
            .map_err(|error| format!("resampler: {error}"))?;
        let count = out.samples() * usize::from(self.channels);
        Ok(out.data(0)[..count * 4]
            .as_chunks::<4>()
            .0
            .iter()
            .map(|word| f32::from_le_bytes(*word))
            .collect())
    }

    fn feed(&mut self) -> Result<(), String> {
        let mut packet = ffmpeg::Packet::empty();
        loop {
            match packet.read(&mut self.input) {
                Ok(()) if packet.stream() == self.stream => {
                    if let Err(error) = self.decoder.send_packet(&packet) {
                        eprintln!("audio decode: {error}");
                    }
                    return Ok(());
                },
                Ok(()) => {},
                Err(ffmpeg::Error::Eof) => {
                    let _ = self.decoder.send_eof();
                    self.drained = true;
                    return Ok(());
                },
                Err(error) => return Err(format!("reading: {error}")),
            }
        }
    }
}
