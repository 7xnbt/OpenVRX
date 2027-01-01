//! With the numbers of a Vulkan context and time stamps.

use std::collections::VecDeque;
use std::sync::Arc;
use std::time::Duration;

use openvrx_vulkan::{Clock, Result};

use super::METERS;
use crate::gpu::Gpu;

/// What one device has been given to do.
///
/// The context counts what it hands over, for whatever reason; the work of the
/// renderer has numbers of its own, so both are written down.
pub struct Card {
    gpu: Gpu,
    /// Numbers of the renderer's work and of the context's that ends it, as far
    /// as the card hadn't finished it when it was looked last.
    given: VecDeque<(u64, u64)>,
    /// Number up to which it had finished then.
    done: u64,
    /// Two stamps for each measurement.  `None` when the card has no clock.
    clock: Option<Arc<Clock>>,
    /// The work each measures; 0 for none.
    meters: [u64; METERS],
    measuring: Option<usize>,
    next: usize,
    oldest: usize,
}

impl Card {
    /// Nothing has been done yet.
    pub fn new(gpu: &Gpu) -> Result<Self> {
        let clock = Clock::new(&gpu.device, 2 * METERS as u32)?;
        if clock.is_none() {
            tracing::info!("{} can't tell how long it takes for a picture", gpu.name);
        }
        Ok(Self { gpu: gpu.clone(), given: VecDeque::new(), done: 0, clock, meters: [0; METERS], measuring: None, next: 0, oldest: 0 })
    }

    /// Number up to which the card has finished.
    pub fn done(&self) -> u64 {
        if self.given.is_empty() {
            return self.done;
        }
        let done = self.gpu.context.done();
        self.given.iter().take_while(|(_, given)| *given <= done).last().map_or(self.done, |(work, _)| *work)
    }

    /// The work of a refresh begins.
    pub fn begin(&mut self) {
        // Not even the oldest measurement has ended; this work isn't
        // measured.
        if self.meters[self.next] == 0 {
            if let Some(clock) = &self.clock {
                self.gpu.context.stamp(clock, 2 * self.next as u32);
            }
            self.measuring = Some(self.next);
            self.next = (self.next + 1) % METERS;
        }
    }

    /// It is complete and goes to the card with this number.  If something in it
    /// couldn't be done the card gets none of it, and that is the error.
    pub fn end(&mut self, work: u64) -> Result<()> {
        self.done = self.done();
        while self.given.front().is_some_and(|(work, _)| *work <= self.done) {
            self.given.pop_front();
        }
        let measured = self.measuring.take();
        if let (Some(meter), Some(clock)) = (measured, &self.clock) {
            self.gpu.context.stamp(clock, 2 * meter as u32 + 1);
        }
        match self.gpu.context.flush() {
            Ok(given) => {
                if let Some(meter) = measured {
                    self.meters[meter] = work;
                }
                self.given.push_back((work, given));
                Ok(())
            }
            Err(error) => {
                // Its place is the next one again.
                self.next = measured.unwrap_or(self.next);
                Err(error)
            }
        }
    }

    /// The next measurement that has come in.  Its time is `None` when the card
    /// didn't tell.
    pub fn measured(&mut self) -> Option<(u64, Option<Duration>)> {
        let work = self.meters[self.oldest];
        if work == 0 || self.done() < work {
            return None;
        }
        let first = 2 * self.oldest as u32;
        self.meters[self.oldest] = 0;
        self.oldest = (self.oldest + 1) % METERS;
        Some((work, self.clock.as_ref().and_then(|clock| clock.between(first, first + 1))))
    }
}
