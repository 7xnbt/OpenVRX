//! How regularly the housekeeping loop runs, for the performance graph.

use std::collections::VecDeque;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use openvrx_ipc::TimingSample;

/// Samples kept (about 16 s at 250 Hz).
const CAPACITY: usize = 4096;
/// Samples handed out at a time.
const BATCH: usize = 2048;

/// The last few thousand rounds of the housekeeping loop.
#[derive(Debug)]
pub struct LoopTiming {
    started: Instant,
    inner: Mutex<Inner>,
}

#[derive(Debug, Default)]
struct Inner {
    samples: VecDeque<TimingSample>,
    next: u64,
    previous: Option<Instant>,
    rate: f32,
    window_start: Option<Instant>,
    window_rounds: u32,
}

impl LoopTiming {
    /// For a loop of a runtime that started at `started`.
    pub fn new(started: Instant) -> Self {
        Self { started, inner: Mutex::default() }
    }

    /// Note a round that began at `began` and worked for `work`.
    pub fn record(&self, began: Instant, work: Duration) {
        let mut inner = openvrx_sessions::lock(&self.inner);
        if let Some(previous) = inner.previous.replace(began) {
            let sample = TimingSample {
                seq: inner.next,
                at_ms: began.duration_since(self.started).as_secs_f64() * 1000.0,
                interval_ms: began.duration_since(previous).as_secs_f32() * 1000.0,
                work_ms: work.as_secs_f32() * 1000.0,
            };
            inner.next += 1;
            if inner.samples.len() == CAPACITY {
                inner.samples.pop_front();
            }
            inner.samples.push_back(sample);
        }
        inner.window_rounds += 1;
        let window = began.duration_since(*inner.window_start.get_or_insert(began));
        if window >= Duration::from_secs(1) {
            inner.rate = inner.window_rounds as f32 / window.as_secs_f32();
            inner.window_rounds = 0;
            inner.window_start = Some(began);
        }
    }

    /// Rounds per second, measured once a second.
    pub fn rate(&self) -> f32 {
        openvrx_sessions::lock(&self.inner).rate
    }

    /// Samples from number `since` on, at most the newest 2048, and the
    /// number to ask for next.
    pub fn since(&self, since: u64) -> (Vec<TimingSample>, u64) {
        let inner = openvrx_sessions::lock(&self.inner);
        let mut samples: Vec<TimingSample> = inner.samples.iter().filter(|s| s.seq >= since).copied().collect();
        let surplus = samples.len().saturating_sub(BATCH);
        samples.drain(..surplus);
        (samples, inner.next)
    }

    /// The newest `count` samples.
    pub fn recent(&self, count: usize) -> Vec<TimingSample> {
        let inner = openvrx_sessions::lock(&self.inner);
        let skip = inner.samples.len().saturating_sub(count);
        inner.samples.iter().skip(skip).copied().collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rounds_are_numbered_and_old_ones_forgotten() {
        let start = Instant::now();
        let timing = LoopTiming::new(start);
        for round in 0..5000u32 {
            timing.record(start + Duration::from_millis(4) * round, Duration::from_micros(100));
        }
        let (samples, next) = timing.since(0);
        assert_eq!((samples.len(), next), (BATCH, 4999));
        assert_eq!(samples.last().unwrap().seq, 4998);
        assert!((samples[0].interval_ms - 4.0).abs() < 1e-3);
        assert!((timing.rate() - 250.0).abs() < 2.0, "{}", timing.rate());
        let (samples, next) = timing.since(next);
        assert_eq!((samples.len(), next), (0, 4999));
        assert_eq!(timing.recent(3).len(), 3);
    }
}
