//! The speakers: a CoreAudio stream (through cpal, as in Matinee's engine)
//! that plays the clock's queue. Without a sound device, or with
//! `MOONFRAME_MEDIA_SILENT` set (tests), a thread takes the queue at the
//! speakers' pace instead, so the clock runs the same either way.

use {
    cpal::traits::{DeviceTrait, HostTrait, StreamTrait},
    moonframe_media::clock::Clock,
    std::{
        sync::{
            Arc,
            atomic::{AtomicBool, Ordering},
        },
        thread,
        time::{Duration, Instant},
    },
};

/// What plays when there are no speakers: a rate and channels to mix at.
const SILENT_RATE: u32 = 48_000;
const SILENT_CHANNELS: u16 = 2;

/// What plays the clock's queue, until dropped.
pub struct Output {
    _speakers: Option<cpal::Stream>,
    /// Stops the silent player's thread.
    silent: Option<Arc<AtomicBool>>,
}

impl Drop for Output {
    fn drop(&mut self) {
        if let Some(stop) = &self.silent {
            stop.store(true, Ordering::Release);
        }
    }
}

/// The clock for what plays, and what plays it.
pub fn open() -> (Arc<Clock>, Output) {
    if std::env::var_os("MOONFRAME_MEDIA_SILENT").is_none() {
        match speakers() {
            Ok(opened) => return opened,
            Err(error) => eprintln!("{error}; playing without sound"),
        }
    }
    let clock = Arc::new(Clock::new(SILENT_RATE, SILENT_CHANNELS));
    let stop = Arc::new(AtomicBool::new(false));
    let (taker, stopped) = (clock.clone(), stop.clone());
    let spawned = thread::Builder::new().name("silent".into()).spawn(move || {
        let began = Instant::now();
        let mut taken = 0u64;
        let mut out = Vec::new();
        while !stopped.load(Ordering::Acquire) {
            thread::sleep(Duration::from_millis(5));
            let due = (began.elapsed().as_secs_f64() * f64::from(SILENT_RATE)) as u64;
            out.resize((due - taken) as usize * usize::from(SILENT_CHANNELS), 0.);
            taker.play(&mut out);
            taken = due;
        }
    });
    if let Err(error) = spawned {
        eprintln!("silent output: {error}");
    }
    (clock, Output {
        _speakers: None,
        silent: Some(stop),
    })
}

fn speakers() -> Result<(Arc<Clock>, Output), String> {
    let device = cpal::default_host()
        .default_output_device()
        .ok_or("no sound output")?;
    let config = device
        .default_output_config()
        .map_err(|error| format!("sound output: {error}"))?;
    let rate = config.sample_rate();
    let channels = config.channels().min(2);
    let clock = Arc::new(Clock::new(rate, channels));
    let stream_config = cpal::StreamConfig {
        channels,
        sample_rate: rate,
        buffer_size: cpal::BufferSize::Default,
    };
    let player = clock.clone();
    let stream = device
        .build_output_stream(
            stream_config,
            move |out: &mut [f32], _| player.play(out),
            |error| eprintln!("sound output: {error}"),
            None,
        )
        .map_err(|error| format!("sound output: {error}"))?;
    stream
        .play()
        .map_err(|error| format!("sound output: {error}"))?;
    Ok((clock, Output {
        _speakers: Some(stream),
        silent: None,
    }))
}
