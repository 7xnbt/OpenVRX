//! How far the graphics card is with the compositor's own work, and how long
//! that takes.
//!
//! The work of every refresh has a number.  A fence says up to which number
//! the card has finished: only then may programs draw into images that the
//! work has read.

use std::collections::VecDeque;
use std::time::Duration;

use windows::core::{Interface, Result};
use windows::Win32::Graphics::Direct3D11::{
    ID3D11Fence, ID3D11Query, D3D11_ASYNC_GETDATA_DONOTFLUSH, D3D11_FENCE_FLAG_NONE, D3D11_QUERY, D3D11_QUERY_DATA_TIMESTAMP_DISJOINT,
    D3D11_QUERY_DESC, D3D11_QUERY_TIMESTAMP, D3D11_QUERY_TIMESTAMP_DISJOINT,
};

use super::paint::tools::missing;
use crate::gpu::Gpu;

/// Measurements that can be under way at the same time.
const METERS: usize = 6;

/// Two time stamps, and whether they can be compared.
struct Meter {
    disjoint: ID3D11Query,
    begin: ID3D11Query,
    end: ID3D11Query,
    /// The work that is measured; 0 for none.
    work: u64,
}

/// The compositor's work on one graphics device.
pub struct Progress {
    gpu: Gpu,
    fence: ID3D11Fence,
    /// Number of the last work handed over.
    submitted: u64,
    /// Those of the work under way that is no picture for the headset.
    besides: VecDeque<u64>,
    meters: Vec<Meter>,
    measuring: Option<usize>,
    next: usize,
    oldest: usize,
}

fn query(gpu: &Gpu, kind: D3D11_QUERY) -> Result<ID3D11Query> {
    let mut query = None;
    // SAFETY: plain COM call; the result is checked.
    unsafe { gpu.device.CreateQuery(&D3D11_QUERY_DESC { Query: kind, MiscFlags: 0 }, Some(&mut query))? };
    query.ok_or_else(missing)
}

impl Progress {
    /// Nothing has been done yet.
    pub fn new(gpu: &Gpu) -> Result<Self> {
        let mut fence: Option<ID3D11Fence> = None;
        // SAFETY: plain COM call; the result is checked.
        unsafe { gpu.device.CreateFence(0, D3D11_FENCE_FLAG_NONE, &mut fence)? };
        let meters = (0..METERS)
            .map(|_| {
                Ok(Meter {
                    disjoint: query(gpu, D3D11_QUERY_TIMESTAMP_DISJOINT)?,
                    begin: query(gpu, D3D11_QUERY_TIMESTAMP)?,
                    end: query(gpu, D3D11_QUERY_TIMESTAMP)?,
                    work: 0,
                })
            })
            .collect::<Result<Vec<_>>>()?;
        Ok(Self { gpu: gpu.clone(), fence: fence.ok_or_else(missing)?, submitted: 0, besides: VecDeque::new(), meters, measuring: None, next: 0, oldest: 0 })
    }

    /// Number of the last work handed over.
    pub fn submitted(&self) -> u64 {
        self.submitted
    }

    /// Number up to which the card has finished.
    pub fn done(&self) -> u64 {
        // SAFETY: plain COM call.
        let value = unsafe { self.fence.GetCompletedValue() };
        // A lost device reads as "everything": its textures are gone anyway,
        // but nobody must take that for a number.
        value.min(self.submitted)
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
        let meter = &mut self.meters[self.next];
        // Not even the oldest measurement has ended; this work isn't
        // measured.
        if meter.work == 0 {
            // SAFETY: plain COM calls on the context of this thread.
            unsafe {
                self.gpu.context.Begin(&meter.disjoint);
                self.gpu.context.End(&meter.begin);
            }
            self.measuring = Some(self.next);
            self.next = (self.next + 1) % METERS;
        }
    }

    /// It is complete and goes to the card.  Returns its number.
    pub fn end(&mut self) -> Result<u64> {
        let work = self.submitted + 1;
        // SAFETY: plain COM calls on the context of this thread.
        unsafe {
            if let Some(index) = self.measuring.take() {
                let meter = &mut self.meters[index];
                self.gpu.context.End(&meter.end);
                self.gpu.context.End(&meter.disjoint);
                meter.work = work;
            }
            self.gpu.context.Signal(&self.fence, work)?;
        }
        self.submitted = work;
        Ok(work)
    }

    /// Read a 64-bit or larger result if it is there already.
    fn read<T: Default>(&self, query: &ID3D11Query) -> Option<T> {
        let mut data = T::default();
        // SAFETY: `data` has the size that is passed, and the callers ask for
        // the type the query has.
        let hr = unsafe {
            (Interface::vtable(&self.gpu.context).base__.base__.base__.base__.GetData)(
                Interface::as_raw(&self.gpu.context),
                Interface::as_raw(query),
                (&mut data as *mut T).cast(),
                std::mem::size_of::<T>() as u32,
                D3D11_ASYNC_GETDATA_DONOTFLUSH.0 as u32,
            )
        };
        // `S_FALSE` says that it isn't there yet.
        (hr.0 == 0).then_some(data)
    }

    /// The next measurement that has come in: the work and the time the card
    /// needed for it.  `None` while there isn't any.
    pub fn measured(&mut self) -> Option<(u64, Option<Duration>)> {
        let work = self.meters[self.oldest].work;
        if work == 0 {
            return None;
        }
        let meter = &self.meters[self.oldest];
        let scale: D3D11_QUERY_DATA_TIMESTAMP_DISJOINT = self.read(&meter.disjoint)?;
        let (begin, end): (u64, u64) = (self.read(&meter.begin)?, self.read(&meter.end)?);
        self.meters[self.oldest].work = 0;
        self.oldest = (self.oldest + 1) % METERS;
        // The card changed its speed in between: the stamps mean nothing.
        let usable = !scale.Disjoint.as_bool() && scale.Frequency != 0 && end >= begin;
        Some((work, usable.then(|| Duration::from_secs_f64((end - begin) as f64 / scale.Frequency as f64))))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gpu::AdapterChoice;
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
        // SAFETY: plain COM call on this thread's context.
        unsafe { gpu.context.Flush() };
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
        // SAFETY: as above.
        unsafe { gpu.context.Flush() };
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
        // SAFETY: plain COM call on this thread's context.
        unsafe { gpu.context.Flush() };
        let start = Instant::now();
        while progress.done() < 4 {
            assert!(start.elapsed().as_secs() < 5);
            std::thread::yield_now();
        }
        assert!(progress.pictures_pending() == 0 && progress.besides.is_empty());
    }
}
