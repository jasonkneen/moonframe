//! The speakers: a CoreAudio stream (through cpal) that drains the clock's
//! queue. While paused, or when the queue runs dry, it plays silence and
//! the clock stands still.

use {
    crate::{clock::Clock, player::Shared},
    cpal::traits::{DeviceTrait, HostTrait, StreamTrait},
    std::sync::Arc,
};

pub struct Output {
    _stream: cpal::Stream,
    pub rate: u32,
    pub channels: u16,
}

impl Output {
    pub fn open(shared: Arc<Shared>) -> Result<Self, String> {
        let device = cpal::default_host()
            .default_output_device()
            .ok_or("no sound output")?;
        let config = device
            .default_output_config()
            .map_err(|error| format!("sound output: {error}"))?;
        let rate = config.sample_rate();
        let channels = config.channels().min(2);
        let stream_config = cpal::StreamConfig {
            channels,
            sample_rate: rate,
            buffer_size: cpal::BufferSize::Default,
        };
        let stream = device
            .build_output_stream(
                stream_config,
                move |out: &mut [f32], _| fill(&shared.clock, out),
                |error| eprintln!("sound output: {error}"),
                None,
            )
            .map_err(|error| format!("sound output: {error}"))?;
        stream
            .play()
            .map_err(|error| format!("sound output: {error}"))?;
        Ok(Self {
            _stream: stream,
            rate,
            channels,
        })
    }
}

fn fill(clock: &Clock, out: &mut [f32]) {
    out.fill(0.);
    if clock.is_paused() {
        return;
    }
    let volume = clock.volume();
    let mut audio = clock.lock_audio();
    let Some((queue, ..)) = audio.as_mut() else {
        return;
    };
    let take = out.len().min(queue.samples.len());
    for (slot, sample) in out.iter_mut().zip(queue.samples.drain(..take)) {
        *slot = sample * volume;
    }
}
