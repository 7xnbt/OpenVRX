//! What became of the program's pictures, and how long everything took.
//!
//! Only what is measured is filled in.  What OpenVRX doesn't know stays 0.

use std::collections::VecDeque;

use openvrx_core::time::shared_now_ns;
use openvrx_ipc::shared::{DisplayClock, FrameStats, FrameTicket};

use crate::abi::Out;
use crate::program::{lock, Program};
use crate::types::{layouts, TrackedPose};

/// As many pictures as SteamVR remembers.
const REMEMBERED: usize = 128;

/// `VRCompositor_ReprojectionReason_Cpu`.
const REPROJECTION_REASON_CPU: u32 = 1;
/// `VRCompositor_ReprojectionAsync`: OpenVRX's compositor never waits for a
/// program.
const REPROJECTION_ASYNC: u32 = 4;

/// One picture (`Compositor_FrameTiming`).  On Linux it is packed, which only
/// takes away the empty bytes at the end.
#[cfg_attr(windows, repr(C))]
#[cfg_attr(not(windows), repr(C, packed(4)))]
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FrameTiming {
    /// Size of the structure, set by the program.
    pub size: u32,
    /// Running number.
    pub frame: u32,
    /// How many times it was shown.
    pub presents: u32,
    /// How many of those were not when it should have been.
    pub late_presents: u32,
    /// Pictures that were handed over and never shown.
    pub dropped: u32,
    /// Why it was shown again, how, and the throttling.
    pub reprojection_flags: u32,
    /// The vsync it began at, in seconds.
    pub vsync_s: f64,
    /// Time the GPU drew until the second `Submit`.
    pub gpu_before_submit_ms: f32,
    /// Time it drew after that.
    pub gpu_after_submit_ms: f32,
    /// Time it was busy altogether.
    pub gpu_total_ms: f32,
    /// Time the compositor's drawing took.
    pub compositor_gpu_ms: f32,
    /// Time the compositor's thread took.
    pub compositor_cpu_ms: f32,
    /// Time the compositor waited.
    pub compositor_idle_ms: f32,
    /// Time since `WaitGetPoses` was called for the picture before.
    pub interval_ms: f32,
    /// Time it took to pass the picture to the display.
    pub present_ms: f32,
    /// Time spent waiting for that.
    pub wait_for_present_ms: f32,
    /// Time spent in `Submit`.
    pub submit_ms: f32,
    /// When `WaitGetPoses` was called, counted from the vsync.
    pub called_ms: f32,
    /// When it returned.
    pub ready_ms: f32,
    /// When the second `Submit` was through.
    pub submitted_ms: f32,
    /// When the compositor began to think about it.
    pub update_start_ms: f32,
    /// When it was done with that.
    pub update_end_ms: f32,
    /// When it began to draw.
    pub render_start_ms: f32,
    /// The headset's pose it was drawn with.
    pub head: TrackedPose,
    /// Refreshes until it was finished.
    pub refreshes_until_ready: u32,
    /// Refreshes until it was shown.
    pub refreshes_until_shown: u32,
    /// Time the way to a wireless headset takes.
    pub transfer_ms: f32,
}

/// Everything since the program began (`Compositor_CumulativeStats`).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct CumulativeStats {
    /// The program.
    pub pid: u32,
    /// Refreshes that showed a picture of it.
    pub presents: u32,
    /// Pictures that were handed over and never shown.
    pub dropped: u32,
    /// Refreshes that showed an old one.
    pub reprojected: u32,
    /// The same while it started; not counted.
    pub on_startup: [u32; 3],
    /// How often it covered up that it was loading, and the same then; not
    /// counted.
    pub while_loading: [u32; 4],
    /// How often it hung, and the same then; not counted.
    pub while_hanging: [u32; 4],
    /// Pictures it handed over.
    pub submits: u32,
    /// Time the compositor's thread took for them; not measured here.
    pub compositor_cpu_ms: f64,
    /// Time the compositor's drawing took; not measured here.
    pub compositor_gpu_ms: f64,
    /// Time there was for them.
    pub target_ms: f64,
    /// Time the program took.
    pub program_cpu_ms: f64,
    /// Time its drawing took; not measured here.
    pub program_gpu_ms: f64,
    /// Pictures with depth.
    pub with_depth: u32,
}

layouts! {
    FrameTiming = if cfg!(windows) { 192 } else { 188 },
    CumulativeStats = 112,
}
const _: () = assert!(std::mem::offset_of!(FrameTiming, vsync_s) == 24);
const _: () = assert!(std::mem::offset_of!(FrameTiming, head) == 96);
const _: () = assert!(std::mem::offset_of!(FrameTiming, refreshes_until_ready) == 176);
const _: () = assert!(std::mem::offset_of!(CumulativeStats, compositor_cpu_ms) == 64);

fn milliseconds(from_ns: u64, to_ns: u64) -> f32 {
    ((to_ns as i64 - from_ns as i64) as f64 / 1e6) as f32
}

/// What was measured about one picture.
#[derive(Debug, Clone, Copy)]
pub(super) struct Record {
    number: u64,
    /// The vsync its time began at.
    vsync_ns: u64,
    period_ns: u64,
    refresh_ns: u64,
    called_ns: u64,
    ready_ns: u64,
    interval_ns: u64,
    /// When the second `Submit` was through; 0 before.
    submitted_ns: u64,
    in_submit_ns: u64,
    head: TrackedPose,
    /// Refreshes that showed an old picture while it was drawn.
    repeated: u32,
    dropped: u32,
}

impl Record {
    pub fn new(ticket: &FrameTicket, clock: &DisplayClock, head: TrackedPose, called_ns: u64, ready_ns: u64) -> Self {
        Self {
            number: ticket.index,
            vsync_ns: ticket.display_time_ns.saturating_sub(clock.vsync_to_photons_ns + ticket.period_ns),
            period_ns: ticket.period_ns,
            refresh_ns: clock.refresh_ns,
            called_ns,
            ready_ns,
            interval_ns: 0,
            submitted_ns: 0,
            in_submit_ns: 0,
            head,
            repeated: 0,
            dropped: 0,
        }
    }

    fn timing(&self, size: u32) -> FrameTiming {
        let from_vsync = |time_ns| if time_ns == 0 { 0.0 } else { milliseconds(self.vsync_ns, time_ns) };
        let throttled = self.period_ns.checked_div(self.refresh_ns).unwrap_or(1).saturating_sub(1).min(15) as u32;
        let reason = if self.repeated > 0 { REPROJECTION_REASON_CPU } else { 0 };
        FrameTiming {
            size,
            frame: self.number as u32,
            presents: 1 + self.repeated,
            late_presents: self.repeated,
            dropped: self.dropped,
            reprojection_flags: REPROJECTION_ASYNC | reason | throttled << 8,
            vsync_s: self.vsync_ns as f64 / 1e9,
            interval_ms: self.interval_ns as f32 / 1e6,
            submit_ms: self.in_submit_ns as f32 / 1e6,
            called_ms: from_vsync(self.called_ns),
            ready_ms: from_vsync(self.ready_ns),
            submitted_ms: from_vsync(self.submitted_ns),
            head: self.head,
            ..FrameTiming::NONE
        }
    }
}

impl FrameTiming {
    /// Before there is a picture.
    const NONE: Self = Self {
        size: 0,
        frame: 0,
        presents: 0,
        late_presents: 0,
        dropped: 0,
        reprojection_flags: 0,
        vsync_s: 0.0,
        gpu_before_submit_ms: 0.0,
        gpu_after_submit_ms: 0.0,
        gpu_total_ms: 0.0,
        compositor_gpu_ms: 0.0,
        compositor_cpu_ms: 0.0,
        compositor_idle_ms: 0.0,
        interval_ms: 0.0,
        present_ms: 0.0,
        wait_for_present_ms: 0.0,
        submit_ms: 0.0,
        called_ms: 0.0,
        ready_ms: 0.0,
        submitted_ms: 0.0,
        update_start_ms: 0.0,
        update_end_ms: 0.0,
        render_start_ms: 0.0,
        head: TrackedPose::NONE,
        refreshes_until_ready: 0,
        refreshes_until_shown: 0,
        transfer_ms: 0.0,
    };
}

/// The last pictures.
#[derive(Default)]
pub(super) struct History {
    /// The one being drawn.
    present: Option<Record>,
    /// The newest first.
    past: VecDeque<Record>,
    /// What the runtime had counted when the present one began.
    counted: FrameStats,
    submits: u32,
    target_ns: u64,
    program_ns: u64,
}

impl History {
    /// A new picture begins.  `counted` is what the runtime knows so far.
    pub fn begin(&mut self, mut record: Record, counted: FrameStats) {
        if let Some(mut last) = self.present.take() {
            record.interval_ns = record.called_ns.saturating_sub(last.called_ns);
            last.repeated = counted.reprojected.saturating_sub(self.counted.reprojected) as u32;
            last.dropped = counted.dropped.saturating_sub(self.counted.dropped) as u32;
            self.past.truncate(REMEMBERED - 1);
            self.past.push_front(last);
        }
        self.counted = counted;
        self.target_ns += record.period_ns;
        self.present = Some(record);
    }

    /// A call of `Submit` is through; `complete` when it was the second.
    pub fn submitted(&mut self, called_ns: u64, now_ns: u64, complete: bool) {
        let Some(present) = &mut self.present else { return };
        present.in_submit_ns += now_ns.saturating_sub(called_ns);
        if complete && present.submitted_ns == 0 {
            present.submitted_ns = now_ns;
            self.submits += 1;
            self.program_ns += now_ns.saturating_sub(present.ready_ns);
        }
    }

    /// Pictures the program has handed over.
    pub fn submits(&self) -> u32 {
        self.submits
    }

    /// A picture by its age.  Those that are older than everything known are
    /// the oldest one.
    fn ago(&self, pictures: u32) -> Option<&Record> {
        self.past.get((pictures as usize).min(self.past.len().saturating_sub(1))).or(self.present.as_ref())
    }
}

/// The size the program passes is that of its version of the structure.
fn size_of_theirs(out: Out<FrameTiming>) -> Option<u32> {
    // SAFETY: the size comes first in every version.
    let size = unsafe { Out::new(out.address().cast::<u32>()) };
    size.read()
}

pub(super) fn get_frame_timing(program: &Program, out: Out<FrameTiming>, pictures_ago: u32) -> bool {
    let Some(size) = size_of_theirs(out) else { return false };
    let history = lock(&program.states.compositor.frames.history);
    let timing = history.ago(pictures_ago).map_or(FrameTiming { size, ..FrameTiming::NONE }, |record| record.timing(size));
    out.write_bytes(&timing, size as usize);
    true
}

/// The oldest comes first.
pub(super) fn get_frame_timings(program: &Program, out: Out<FrameTiming>, count: u32) -> u32 {
    let Some(size) = size_of_theirs(out) else { return 0 };
    let history = lock(&program.states.compositor.frames.history);
    let count = history.past.len().min(count as usize);
    for (place, record) in history.past.iter().take(count).rev().enumerate() {
        // SAFETY: the program has room for `count` structures of `size`
        // bytes, one after the other.
        let out = unsafe { Out::new(out.address().byte_add(place * size as usize)) };
        out.write_bytes(&record.timing(size), size as usize);
    }
    count as u32
}

/// Time until the next refresh.
pub(super) fn get_frame_time_remaining(program: &Program) -> f32 {
    let clock = program.link().block().display.load();
    clock.since_vsync(shared_now_ns()).map_or(0.0, |(since, _)| clock.refresh_ns as f32 / 1e9 - since)
}

pub(super) fn get_cumulative_stats(program: &Program, out: Out<CumulativeStats>, size: u32) {
    let history = lock(&program.states.compositor.frames.history);
    let session = program.session().filter(|_| history.present.is_some());
    let stats = session.map_or(CumulativeStats::default(), |session| {
        let counted = session.stats();
        CumulativeStats {
            pid: std::process::id(),
            presents: (counted.fresh + counted.reprojected) as u32,
            dropped: counted.dropped as u32,
            reprojected: counted.reprojected as u32,
            submits: history.submits,
            target_ms: history.target_ns as f64 / 1e6,
            program_cpu_ms: history.program_ns as f64 / 1e6,
            ..Default::default()
        }
    });
    out.write_bytes(&stats, size as usize);
}

#[cfg(test)]
mod tests {
    use super::*;

    const REFRESH_NS: u64 = 10_000_000;

    fn record(number: u64) -> Record {
        let display_time_ns = number * REFRESH_NS + 5_000_000;
        let ticket = FrameTicket { index: number, display_time_ns, period_ns: REFRESH_NS, ..Default::default() };
        let clock = DisplayClock { refresh_ns: REFRESH_NS, vsync_to_photons_ns: 5_000_000, ..Default::default() };
        let vsync_ns = (number - 1) * REFRESH_NS;
        Record::new(&ticket, &clock, TrackedPose::NONE, vsync_ns + 500_000, vsync_ns + 1_000_000)
    }

    #[test]
    fn times_are_counted_from_the_vsync() {
        let mut history = History::default();
        history.begin(record(7), FrameStats::default());
        history.submitted(64_000_000, 64_500_000, false);
        history.submitted(66_000_000, 66_500_000, true);
        let counted = FrameStats { fresh: 1, reprojected: 2, dropped: 1, ..Default::default() };
        history.begin(record(10), counted);
        let timing = history.ago(0).unwrap().timing(184);
        assert_eq!((timing.size, timing.frame, timing.presents, timing.dropped), (184, 7, 3, 1));
        assert!((timing.vsync_s - 0.06).abs() < 1e-9);
        assert!((timing.called_ms - 0.5).abs() < 1e-4 && (timing.ready_ms - 1.0).abs() < 1e-4);
        assert!((timing.submitted_ms - 6.5).abs() < 1e-4 && (timing.submit_ms - 1.0).abs() < 1e-4);
        assert_eq!(timing.reprojection_flags, REPROJECTION_ASYNC | REPROJECTION_REASON_CPU);
        assert!((history.present.unwrap().timing(192).interval_ms - 30.0).abs() < 1e-4);
        assert_eq!((history.submits, history.program_ns, history.target_ns), (1, 5_500_000, 2 * REFRESH_NS));
    }

    #[test]
    fn only_so_many_pictures_are_remembered() {
        let mut history = History::default();
        assert!(history.ago(0).is_none());
        for number in 1..=200 {
            history.begin(record(number), FrameStats::default());
        }
        assert_eq!(history.past.len(), REMEMBERED);
        assert_eq!(history.ago(0).unwrap().number, 199);
        assert_eq!(history.ago(1000).unwrap().number, 199 - 127, "the oldest one");
    }

    #[test]
    fn throttling_is_told_in_refreshes() {
        let ticket = FrameTicket { index: 1, display_time_ns: 1, period_ns: 3 * REFRESH_NS, ..Default::default() };
        let clock = DisplayClock { refresh_ns: REFRESH_NS, ..Default::default() };
        let timing = Record::new(&ticket, &clock, TrackedPose::NONE, 0, 0).timing(192);
        assert_eq!(timing.reprojection_flags >> 8, 2);
    }
}
