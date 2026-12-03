//! The playback clock: the sound being played. A mixer queues samples, each
//! batch marked with the timeline time of its first sample; the speakers
//! (or, without any, a thread that plays at their pace) take them. Where
//! playback is, is the mark before the next sample to play, plus what was
//! played since. A loop or a seek is only a new mark, so the clock never
//! drifts from what is heard.
//!
//! While paused the speakers play silence and take nothing, so the clock
//! stands still. A seek empties the queue and starts a new generation;
//! samples mixed for an older one are refused.

use std::{
    collections::VecDeque,
    sync::{
        Mutex, MutexGuard, PoisonError,
        atomic::{AtomicBool, AtomicU32, Ordering},
    },
};

struct Queue {
    samples: VecDeque<f32>,
    /// Frames (a sample per channel) played since the clock began.
    played: u64,
    /// Frames queued since the clock began, `played` included.
    queued: u64,
    /// `(frame, time)`: the timeline time of a queued frame, in order.
    marks: VecDeque<(u64, f64)>,
    generation: u64,
}

pub struct Clock {
    rate: u32,
    channels: u16,
    paused: AtomicBool,
    /// `f32` bits, 0 to 1.
    volume: AtomicU32,
    queue: Mutex<Queue>,
}

impl Clock {
    /// A paused clock at 0, for sound of `rate` frames a second of
    /// `channels` interleaved samples.
    pub fn new(rate: u32, channels: u16) -> Self {
        Self {
            rate: rate.max(1),
            channels: channels.max(1),
            paused: AtomicBool::new(true),
            volume: AtomicU32::new(1f32.to_bits()),
            queue: Mutex::new(Queue {
                samples: VecDeque::new(),
                played: 0,
                queued: 0,
                marks: VecDeque::from([(0, 0.)]),
                generation: 0,
            }),
        }
    }

    pub fn rate(&self) -> u32 {
        self.rate
    }

    pub fn channels(&self) -> u16 {
        self.channels
    }

    fn lock(&self) -> MutexGuard<'_, Queue> {
        self.queue.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Where playback is on the timeline, seconds.
    pub fn now(&self) -> f64 {
        self.position().1
    }

    /// The generation and where playback is, read together: a mixer
    /// starting from there queues for that generation.
    pub fn position(&self) -> (u64, f64) {
        let queue = self.lock();
        (queue.generation, self.time(&queue, queue.played))
    }

    fn time(&self, queue: &Queue, frame: u64) -> f64 {
        let (at, time) = queue
            .marks
            .iter()
            .rev()
            .find(|(at, _)| *at <= frame)
            .or(queue.marks.front())
            .copied()
            .unwrap_or((0, 0.));
        time + frame.saturating_sub(at) as f64 / f64::from(self.rate)
    }

    /// Seconds queued and not played yet.
    pub fn queued(&self) -> f64 {
        let queue = self.lock();
        (queue.queued - queue.played) as f64 / f64::from(self.rate)
    }

    /// Queues `samples` (interleaved), the first at timeline time `at`,
    /// unless a seek has started a newer generation since the mixer read
    /// it. Whether they were taken.
    pub fn push(&self, generation: u64, at: f64, samples: &[f32]) -> bool {
        let mut queue = self.lock();
        if queue.generation != generation {
            return false;
        }
        let frame = queue.queued;
        queue.marks.push_back((frame, at));
        queue.samples.extend(samples);
        queue.queued += (samples.len() / usize::from(self.channels)) as u64;
        true
    }

    /// Moves playback to `at`: what was queued goes, and a new generation
    /// begins, which it returns.
    pub fn jump(&self, at: f64) -> u64 {
        let mut queue = self.lock();
        queue.samples.clear();
        queue.queued = queue.played;
        let frame = queue.played;
        queue.marks.clear();
        queue.marks.push_back((frame, at));
        queue.generation += 1;
        queue.generation
    }

    /// Fills `out` (interleaved) with what plays next, silence while
    /// paused or when nothing is queued.
    pub fn play(&self, out: &mut [f32]) {
        out.fill(0.);
        if self.is_paused() {
            return;
        }
        let volume = self.volume();
        let mut queue = self.lock();
        let channels = usize::from(self.channels);
        let take = out.len().min(queue.samples.len()) / channels * channels;
        for (slot, sample) in out.iter_mut().zip(queue.samples.drain(..take)) {
            *slot = sample * volume;
        }
        queue.played += (take / channels) as u64;
        // Marks behind the one playing now are done with.
        while queue.marks.len() > 1
            && queue
                .marks
                .get(1)
                .is_some_and(|(at, _)| *at <= queue.played)
        {
            queue.marks.pop_front();
        }
    }

    pub fn pause(&self, paused: bool) {
        self.paused.store(paused, Ordering::Release);
    }

    pub fn is_paused(&self) -> bool {
        self.paused.load(Ordering::Acquire)
    }

    pub fn volume(&self) -> f32 {
        f32::from_bits(self.volume.load(Ordering::Relaxed))
    }

    pub fn set_volume(&self, volume: f32) {
        self.volume
            .store(volume.clamp(0., 1.).to_bits(), Ordering::Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-9
    }

    #[test]
    fn the_clock_is_what_was_played() {
        let clock = Clock::new(100, 2);
        let generation = clock.jump(10.);
        assert!(clock.push(generation, 10., &[0.5; 200]));
        assert!(close(clock.now(), 10.), "nothing played while paused");
        let mut out = [0.; 100];
        clock.play(&mut out);
        assert!(out.iter().all(|s| *s == 0.), "paused plays silence");
        clock.pause(false);
        clock.play(&mut out);
        assert!(out.iter().all(|s| *s == 0.5));
        assert!(close(clock.now(), 10.5));
        assert!(close(clock.queued(), 0.5));
    }

    #[test]
    fn a_loop_is_a_new_mark_heard_when_it_plays() {
        let clock = Clock::new(10, 1);
        let generation = clock.jump(4.);
        clock.push(generation, 4., &[0.; 10]);
        clock.push(generation, 1., &[0.; 10]);
        clock.pause(false);
        let mut out = [0.; 5];
        clock.play(&mut out);
        assert!(close(clock.now(), 4.5));
        clock.play(&mut out);
        assert!(close(clock.now(), 1.), "the wrap plays as it comes");
        clock.play(&mut out);
        assert!(close(clock.now(), 1.5));
    }

    #[test]
    fn a_seek_refuses_what_was_mixed_before_it() {
        let clock = Clock::new(10, 1);
        let (old, _) = clock.position();
        let new = clock.jump(7.);
        assert!(!clock.push(old, 0., &[0.; 10]));
        assert!(clock.push(new, 7., &[0.; 10]));
        assert_eq!(clock.position(), (new, 7.));
    }

    #[test]
    fn a_dry_queue_stops_the_clock() {
        let clock = Clock::new(10, 1);
        let generation = clock.jump(0.);
        clock.push(generation, 0., &[0.; 5]);
        clock.pause(false);
        let mut out = [1.; 20];
        clock.play(&mut out);
        assert!(close(clock.now(), 0.5));
        clock.play(&mut out);
        assert!(close(clock.now(), 0.5));
    }
}
