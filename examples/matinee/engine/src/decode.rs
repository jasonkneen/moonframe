//! The decoding threads. Video waits for its time on the clock, has the
//! subtitles drawn into it, and goes to the ring; sound is resampled for
//! the speakers and queued about half a second ahead.

use {
    crate::{
        clock::Queue,
        player::{Shared, lock},
        video::Sink,
    },
    ffmpeg_next::{
        self as ffmpeg, ChannelLayout, Rational,
        format::{Sample, sample},
        util::frame::{Audio as AudioFrame, Video as VideoFrame},
    },
    std::{
        sync::{atomic::Ordering, mpsc::Receiver},
        thread,
        time::{Duration, SystemTime, UNIX_EPOCH},
    },
};

/// Sound queued ahead, seconds.
const AHEAD: f64 = 0.5;
/// A frame this late is dropped rather than shown.
const TOO_LATE: f64 = 0.08;

pub enum Item {
    Packet(ffmpeg::Packet, u64),
    /// A seek happened: flush, and drop anything before `at`.
    Flush {
        generation: u64,
        at: f64,
    },
    End(u64),
}

/// What the speakers take.
#[derive(Clone, Copy)]
pub struct Sound {
    pub rate: u32,
    pub channels: u16,
}

fn seconds(timestamp: Option<i64>, base: Rational) -> Option<f64> {
    timestamp.map(|at| at as f64 * f64::from(base))
}

fn epoch_nanos() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_nanos() as u64)
}

/// Where a decoder is: the generation it works for, and the seek's point
/// before which what it decodes is only on the way there.
struct Place {
    generation: u64,
    from: f64,
}

impl Place {
    /// Takes `item`: the packet to decode, `None` to skip it, and
    /// whether the stream ended. A flush calls `flush` first.
    fn take(&mut self, item: Item, flush: impl FnOnce()) -> Option<Option<ffmpeg::Packet>> {
        match item {
            Item::Flush { generation, at } => {
                flush();
                self.generation = generation;
                self.from = at;
                None
            },
            Item::Packet(_, of) | Item::End(of) if of != self.generation => None,
            Item::Packet(packet, _) => Some(Some(packet)),
            Item::End(_) => Some(None),
        }
    }
}

pub fn video(
    mut decoder: ffmpeg::decoder::Video,
    base: Rational,
    packets: &Receiver<Item>,
    shared: &Shared,
) -> Result<(), String> {
    let mut sink = Sink::new();
    let mut frame = VideoFrame::empty();
    let mut place = Place {
        generation: shared.generation.load(Ordering::Acquire),
        from: 0.,
    };
    // The first frame after a start or seek shows at once, even paused.
    let mut first = true;
    while let Ok(item) = packets.recv() {
        if shared.stop.load(Ordering::Acquire) {
            break;
        }
        let flushed = matches!(item, Item::Flush { .. });
        match place.take(item, || decoder.flush()) {
            None => {
                first |= flushed;
                continue;
            },
            Some(Some(packet)) => {
                if let Err(error) = decoder.send_packet(&packet) {
                    eprintln!("video decode: {error}");
                }
            },
            Some(None) => {
                let _ = decoder.send_eof();
            },
        }
        while decoder.receive_frame(&mut frame).is_ok() {
            let Some(at) =
                seconds(frame.timestamp().or(frame.pts()), base).map(|at| at - shared.origin())
            else {
                continue;
            };
            // Decoded only to reach the seek's point.
            if at + 0.001 < place.from {
                continue;
            }
            if !first {
                // Wait for the frame's time, unless a seek or stop
                // overtakes it.
                while shared.current(place.generation) {
                    let wait = at - shared.clock.now();
                    if !shared.clock.is_paused() && wait <= 0.002 {
                        break;
                    }
                    thread::sleep(Duration::from_secs_f64(wait.clamp(0.001, 0.01)));
                }
                if !shared.current(place.generation) {
                    continue;
                }
                if shared.clock.now() - at > TOO_LATE {
                    shared.dropped.fetch_add(1, Ordering::Relaxed);
                    continue;
                }
            }
            let mut subtitles = lock(&shared.subtitles);
            sink.write(&frame, epoch_nanos(), &mut |info, planes| {
                if let Some(subtitles) = subtitles.as_mut() {
                    subtitles.blend(info, planes, at);
                }
            })?;
            drop(subtitles);
            *lock(&shared.format) = sink.format;
            shared.written.fetch_add(1, Ordering::Relaxed);
            if first {
                first = false;
                if shared.autoplay.swap(false, Ordering::AcqRel) {
                    shared.clock.pause(false);
                }
            }
        }
    }
    Ok(())
}

pub fn audio(
    mut decoder: ffmpeg::decoder::Audio,
    base: Rational,
    packets: &Receiver<Item>,
    shared: &Shared,
    Sound { rate, channels }: Sound,
) -> Result<(), String> {
    let layout = ChannelLayout::default(i32::from(channels));
    let mut resampler: Option<ffmpeg::software::resampling::Context> = None;
    let mut frame = AudioFrame::empty();
    let mut out = AudioFrame::empty();
    // Told the stream ended (it may carry on after a gap).
    let mut drained = false;
    let mut place = Place {
        generation: shared.generation.load(Ordering::Acquire),
        from: 0.,
    };
    while let Ok(item) = packets.recv() {
        if shared.stop.load(Ordering::Acquire) {
            break;
        }
        let flushed = matches!(item, Item::Flush { .. });
        let mut ending = false;
        if flushed {
            drained = false;
        } else {
            let _ = shared
                .audio_waiting
                .try_update(Ordering::AcqRel, Ordering::Acquire, |count| {
                    count.checked_sub(1)
                });
        }
        match place.take(item, || {
            decoder.flush();
            resampler = None;
        }) {
            None => {
                // After a seek the sound is the clock again, even if it
                // had ended.
                if flushed && !shared.clock.has_audio() {
                    shared.clock.use_audio(rate, channels, place.from);
                }
                continue;
            },
            Some(Some(packet)) => {
                // Sound again after it was ended (a gap): start afresh.
                if drained {
                    decoder.flush();
                    resampler = None;
                    drained = false;
                }
                if let Err(error) = decoder.send_packet(&packet) {
                    eprintln!("audio decode: {error}");
                }
            },
            Some(None) => {
                let _ = decoder.send_eof();
                ending = true;
                drained = true;
            },
        }
        while decoder.receive_frame(&mut frame).is_ok() {
            let Some(at) =
                seconds(frame.timestamp().or(frame.pts()), base).map(|at| at - shared.origin())
            else {
                continue;
            };
            if at + 0.05 < place.from {
                continue;
            }
            if frame.channel_layout().is_empty() {
                frame.set_channel_layout(ChannelLayout::default(frame.channels() as i32));
            }
            let resampler = match &mut resampler {
                Some(resampler) => resampler,
                None => resampler.insert(
                    ffmpeg::software::resampling::Context::get(
                        frame.format(),
                        frame.channel_layout(),
                        frame.rate(),
                        Sample::F32(sample::Type::Packed),
                        layout,
                        rate,
                    )
                    .map_err(|error| format!("resampler: {error}"))?,
                ),
            };
            if resampler.run(&frame, &mut out).is_err() {
                continue;
            }
            let count = out.samples() * usize::from(channels);
            let bytes = &out.data(0)[..count * 4];
            let samples = bytes
                .as_chunks::<4>()
                .0
                .iter()
                .map(|word| f32::from_le_bytes(*word));
            // Keep about AHEAD seconds queued.
            while shared.clock.queued().is_some_and(|queued| queued > AHEAD)
                && shared.current(place.generation)
            {
                thread::sleep(Duration::from_millis(5));
            }
            if !shared.current(place.generation) {
                break;
            }
            // The sound came back after it ended: it is the clock again.
            if !shared.clock.has_audio() {
                shared.clock.use_audio(rate, channels, at);
            }
            let mut audio = shared.clock.lock_audio();
            if let Some((
                Queue {
                    samples: queue,
                    end,
                },
                ..,
            )) = audio.as_mut()
            {
                // The first sound after a seek sets where the clock is.
                if queue.is_empty() {
                    *end = at;
                }
                queue.extend(samples);
                *end += out.samples() as f64 / f64::from(rate);
            }
        }
        if ending {
            // The sound ended before the picture may: once what is queued
            // has played, the wall clock carries on from there.
            while shared.clock.queued().is_some_and(|queued| queued > 0.)
                && shared.current(place.generation)
            {
                thread::sleep(Duration::from_millis(10));
            }
            if shared.current(place.generation) {
                shared.clock.finish_audio();
            }
        }
    }
    Ok(())
}
