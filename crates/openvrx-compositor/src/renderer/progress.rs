//! How far the graphics card is with the compositor's own work, and how long
//! that takes.
//!
//! The work of every refresh has a number.  A fence says up to which number
//! the card has finished: only then may programs draw into images that the
//! work has read.

use std::collections::VecDeque;
use std::time::Duration;

use super::backend::Result;
use crate::gpu::Gpu;

#[cfg_attr(windows, path = "progress/windows.rs")]
#[cfg_attr(target_os = "linux", path = "progress/linux.rs")]
mod system;

/// Measurements that can be under way at the same time.
const METERS: usize = 6;

/// The compositor's work on one graphics device.
pub struct Progress {
    card: system::Card,
    /// Number of the last work handed over.
    submitted: u64,
    /// Those of the work under way that is no picture for the headset.
    besides: VecDeque<u64>,
}

impl Progress {
    /// Nothing has been done yet.
    pub fn new(gpu: &Gpu) -> Result<Self> {
        Ok(Self { card: system::Card::new(gpu)?, submitted: 0, besides: VecDeque::new() })
    }

    /// Number of the last work handed over.
    pub fn submitted(&self) -> u64 {
        self.submitted
    }

    /// Number up to which the card has finished.
    pub fn done(&self) -> u64 {
        // A lost device reads as "everything": its textures are gone anyway,
        // but nobody must take that for a number.
        self.card.done().min(self.submitted)
    }

    /// How many pictures for the headset the card hasn't finished.
    pub fn pictures_pending(&mut self) -> u64 {
        let done = self.done();
        while self.besides.front().is_some_and(|work| *work <= done) {
            self.besides.pop_front();
        }
        self.submitted - done - self.besides.len() as u64
    }

    /// Something else than a picture for the headset goes to the card.  It isn't
    /// measured, but what it reads has to stay until it is done.
    pub fn besides(&mut self) -> Result<()> {
        let work = self.end()?;
        self.besides.push_back(work);
        Ok(())
    }

    /// The work of a refresh begins.
    pub fn begin(&mut self) {
        self.card.begin();
    }

    /// It is complete and goes to the card.  Returns its number.
    pub fn end(&mut self) -> Result<u64> {
        let work = self.submitted + 1;
        self.card.end(work)?;
        self.submitted = work;
        Ok(work)
    }

    /// The next measurement that has come in: the work and the time the card
    /// needed for it.  `None` while there isn't any.
    pub fn measured(&mut self) -> Option<(u64, Option<Duration>)> {
        self.card.measured()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gpu::AdapterChoice;
    use crate::renderer::backend::hand_over;
    use std::time::Instant;

    #[test]
    fn work_is_numbered_finished_and_measured() {
        let gpu = Gpu::new(AdapterChoice::Software, true).expect("the software renderer works everywhere");
        let mut progress = Progress::new(&gpu).expect("a fence and queries");
        assert_eq!((progress.submitted(), progress.done()), (0, 0));
        // More at once than there are meters: the rest isn't measured.
        for expected in 1..=10 {
            progress.begin();
            assert_eq!(progress.end().expect("signalling works"), expected);
        }
        hand_over(&gpu).expect("it goes to the card");
        let start = Instant::now();
        let mut measured = Vec::new();
        while progress.done() < 10 || measured.len() < METERS {
            measured.extend(progress.measured().map(|(work, _)| work));
            assert!(start.elapsed().as_secs() < 5, "{measured:?}");
            std::thread::yield_now();
        }
        assert_eq!(measured, [1, 2, 3, 4, 5, 6]);
        assert_eq!(progress.pictures_pending(), 0);
        assert!(progress.measured().is_none());
        // Now there is room again.
        progress.begin();
        progress.end().expect("signalling works");
        hand_over(&gpu).expect("it goes to the card");
        while progress.measured().is_none() {
            assert!(start.elapsed().as_secs() < 10);
            std::thread::yield_now();
        }
    }

    #[test]
    fn what_is_drawn_besides_counts_as_work_but_not_as_a_picture() {
        let gpu = Gpu::new(AdapterChoice::Software, true).expect("the software renderer works everywhere");
        let mut progress = Progress::new(&gpu).expect("a fence and queries");
        progress.begin();
        assert_eq!(progress.end().expect("signalling works"), 1);
        for work in 2..=4 {
            progress.besides().expect("signalling works");
            assert_eq!(progress.submitted(), work, "what it reads stays until then");
            assert!(progress.pictures_pending() <= 1);
        }
        hand_over(&gpu).expect("it goes to the card");
        let start = Instant::now();
        while progress.done() < 4 {
            assert!(start.elapsed().as_secs() < 5);
            std::thread::yield_now();
        }
        assert!(progress.pictures_pending() == 0 && progress.besides.is_empty());
    }

    /// Work that couldn't be done isn't counted, and what comes after it is.
    #[cfg(target_os = "linux")]
    #[test]
    fn work_that_was_dropped_has_no_number() {
        let gpu = Gpu::new(AdapterChoice::Software, true).expect("the software renderer works everywhere");
        let mut progress = Progress::new(&gpu).expect("a clock");
        progress.begin();
        gpu.context.fail(openvrx_vulkan::Error::refused("something"));
        assert!(progress.end().is_err());
        assert_eq!((progress.submitted(), progress.done()), (0, 0));
        // Others may hand things over in between.
        for expected in 1..=2 * METERS as u64 {
            progress.begin();
            hand_over(&gpu).expect("it goes to the card");
            assert_eq!(progress.end().expect("it goes to the card"), expected);
            gpu.context.finish().expect("the card finishes");
            assert_eq!(progress.done(), expected);
            let (work, time) = progress.measured().expect("it was measured");
            assert!(work == expected && time.is_some(), "{work} {time:?}");
        }
    }
}
