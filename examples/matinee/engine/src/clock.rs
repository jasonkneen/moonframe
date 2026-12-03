//! The playback clock. With sound, it is the sound: the time of the last
//! sample queued, less what is still waiting to be played. Without, it is
//! the wall clock, stopped while paused.

use std::{
    collections::VecDeque,
    sync::{
        Mutex, PoisonError,
        atomic::{AtomicBool, AtomicU32, Ordering},
    },
    time::Instant,
};

/// Samples waiting for the speakers, and where they end on the timeline.
pub struct Queue {
    pub samples: VecDeque<f32>,
    /// The presentation time just past the last queued sample, seconds.
    pub end: f64,
}

pub struct Clock {
    pub paused: AtomicBool,
    /// `f32` bits, 0 to 1.
    volume: AtomicU32,
    /// Interleaved samples, `channels` per frame, at `rate`; `None` while
    /// there is no sound.
    audio: Mutex<Option<(Queue, u32, u16)>>,
    /// Without sound: where the timeline was at `since`.
    wall: Mutex<(f64, Instant)>,
}

impl Clock {
    pub fn new() -> Self {
        Self {
            paused: AtomicBool::new(true),
            volume: AtomicU32::new(1f32.to_bits()),
            audio: Mutex::new(None),
            wall: Mutex::new((0., Instant::now())),
        }
    }

    pub fn volume(&self) -> f32 {
        f32::from_bits(self.volume.load(Ordering::Relaxed))
    }

    pub fn set_volume(&self, volume: f32) {
        self.volume
            .store(volume.clamp(0., 1.).to_bits(), Ordering::Relaxed);
    }

    /// Sound at `rate` with `channels` from now on, its queue empty.
    pub fn use_audio(&self, rate: u32, channels: u16, at: f64) {
        *self.lock_audio() = Some((
            Queue {
                samples: VecDeque::new(),
                end: at,
            },
            rate,
            channels,
        ));
    }

    pub fn no_audio(&self) {
        *self.lock_audio() = None;
    }

    pub fn has_audio(&self) -> bool {
        self.lock_audio().is_some()
    }

    /// The sound ended: the wall clock carries on from where it was.
    pub fn finish_audio(&self) {
        let at = self.now();
        *self.lock_audio() = None;
        *self.wall.lock().unwrap_or_else(PoisonError::into_inner) = (at, Instant::now());
    }

    pub fn lock_audio(&self) -> std::sync::MutexGuard<'_, Option<(Queue, u32, u16)>> {
        self.audio.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Seconds of sound queued; `None` without sound.
    pub fn queued(&self) -> Option<f64> {
        self.lock_audio().as_ref().map(|(queue, rate, channels)| {
            queue.samples.len() as f64 / f64::from(*rate) / f64::from(*channels)
        })
    }

    /// Where playback is on the timeline, seconds.
    pub fn now(&self) -> f64 {
        if let Some((queue, rate, channels)) = self.lock_audio().as_ref() {
            let waiting = queue.samples.len() as f64 / f64::from(*rate) / f64::from(*channels);
            return queue.end - waiting;
        }
        let (at, since) = *self.wall.lock().unwrap_or_else(PoisonError::into_inner);
        if self.paused.load(Ordering::Acquire) {
            at
        } else {
            at + since.elapsed().as_secs_f64()
        }
    }

    /// Moves the timeline to `at`, as a seek does: queued sound goes.
    pub fn jump(&self, at: f64) {
        if let Some((queue, ..)) = self.lock_audio().as_mut() {
            queue.samples.clear();
            queue.end = at;
        }
        *self.wall.lock().unwrap_or_else(PoisonError::into_inner) = (at, Instant::now());
    }

    pub fn pause(&self, paused: bool) {
        let now = self.now();
        self.paused.store(paused, Ordering::Release);
        *self.wall.lock().unwrap_or_else(PoisonError::into_inner) = (now, Instant::now());
    }

    pub fn is_paused(&self) -> bool {
        self.paused.load(Ordering::Acquire)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn with_sound_the_clock_is_what_is_left_to_play() {
        let clock = Clock::new();
        clock.use_audio(1000, 2, 10.);
        {
            let mut audio = clock.lock_audio();
            let (queue, ..) = audio.as_mut().unwrap();
            queue.samples.extend([0.; 1000]);
            queue.end = 10.5;
        }
        assert!((clock.now() - 10.).abs() < 1e-9);
        clock.lock_audio().as_mut().unwrap().0.samples.drain(..500);
        assert!((clock.now() - 10.25).abs() < 1e-9);
        clock.jump(3.);
        assert!((clock.now() - 3.).abs() < 1e-9);
    }

    #[test]
    fn when_the_sound_ends_the_wall_clock_carries_on() {
        let clock = Clock::new();
        clock.use_audio(1000, 1, 10.);
        clock.pause(false);
        clock.finish_audio();
        assert!(!clock.has_audio());
        std::thread::sleep(std::time::Duration::from_millis(20));
        assert!(clock.now() > 10.01);
    }

    #[test]
    fn without_sound_a_paused_clock_stands_still() {
        let clock = Clock::new();
        clock.jump(5.);
        assert!((clock.now() - 5.).abs() < 1e-9);
        clock.pause(false);
        std::thread::sleep(std::time::Duration::from_millis(20));
        assert!(clock.now() > 5.01);
        clock.pause(true);
        let stopped = clock.now();
        std::thread::sleep(std::time::Duration::from_millis(20));
        assert!((clock.now() - stopped).abs() < 1e-9);
    }
}
