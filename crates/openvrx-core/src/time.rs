//! Time sources and frame pacing primitives.
//!
//! Every pose, event and frame in the runtime is stamped with a nanosecond
//! [`Timestamp`] taken from a monotonic [`TimeSource`].  Keeping a single clock
//! abstraction is what lets the simulator, the real hardware backends, the
//! compositor and the benchmark harness all agree on "the same moment".
//!
//! [`SystemClock`] is the production implementation.  On Windows it is backed
//! by `QueryPerformanceCounter` through [`std::time::Instant`], on Linux by
//! `CLOCK_MONOTONIC`.  That happens to be the same origin the OpenXR and OpenVR
//! runtimes use for their own time bases, so conversions are exact.

use std::sync::OnceLock;
use std::time::Instant;

use serde::{Deserialize, Serialize};

/// Monotonic timestamp in nanoseconds since an arbitrary origin.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize,
)]
#[serde(transparent)]
pub struct Timestamp {
    /// Nanoseconds since the clock origin.
    pub ns: u64,
}

impl Timestamp {
    /// Zero timestamp, used as "never" marker.
    pub const ZERO: Timestamp = Timestamp { ns: 0 };

    /// Build a timestamp from raw nanoseconds.
    #[inline]
    pub const fn from_ns(ns: u64) -> Self {
        Self { ns }
    }

    /// Nanoseconds since the clock origin.
    #[inline]
    pub const fn as_ns(self) -> u64 {
        self.ns
    }

    /// Seconds since the clock origin as `f64`.
    #[inline]
    pub fn as_secs_f64(self) -> f64 {
        self.ns as f64 / 1.0e9
    }

    /// Signed difference `self - other` in nanoseconds (saturating).
    #[inline]
    pub fn saturating_sub(self, other: Timestamp) -> i64 {
        self.ns as i64 - other.ns as i64
    }

    /// Elapsed time since `earlier`, saturating at zero.
    #[inline]
    pub fn duration_since(self, earlier: Timestamp) -> std::time::Duration {
        let delta = self.saturating_sub(earlier).max(0) as u64;
        std::time::Duration::from_nanos(delta)
    }

    /// Signed difference in seconds.
    #[inline]
    pub fn diff_secs(self, other: Timestamp) -> f64 {
        self.saturating_sub(other) as f64 / 1.0e9
    }
}

impl std::ops::Sub for Timestamp {
    type Output = i64;
    #[inline]
    fn sub(self, rhs: Timestamp) -> i64 {
        self.saturating_sub(rhs)
    }
}

/// Source of monotonic time.  Implementors must be monotonic and free-running.
pub trait TimeSource: Send + Sync + 'static {
    /// Current time.
    fn now(&self) -> Timestamp;

    /// Nominal frequency the source ticks at, for diagnostics only.
    fn frequency_hz(&self) -> u64 {
        1_000_000_000
    }
}

/// Monotonic clock backed by `std::time::Instant`.
///
/// Every `SystemClock` of a process has the same zero, the moment the first
/// one was made, so timestamps from different subsystems can be compared.
/// To compare them with another process, convert them with
/// [`SystemClock::to_shared_ns`].
#[derive(Debug, Clone, Copy)]
pub struct SystemClock {
    origin: Instant,
    /// [`shared_now_ns`] at the origin.
    origin_shared_ns: u64,
}

impl Default for SystemClock {
    fn default() -> Self {
        static FIRST: OnceLock<SystemClock> = OnceLock::new();
        *FIRST.get_or_init(|| SystemClock { origin: Instant::now(), origin_shared_ns: shared_now_ns() })
    }
}

impl SystemClock {
    /// The process's clock.
    pub fn new() -> Self {
        Self::default()
    }

    /// The moment `at` on the clock all processes share ([`shared_now_ns`]).
    pub fn to_shared_ns(&self, at: Timestamp) -> u64 {
        self.origin_shared_ns.saturating_add(at.ns)
    }

    /// A moment of the shared clock on this process's clock.
    pub fn from_shared_ns(&self, shared_ns: u64) -> Timestamp {
        Timestamp::from_ns(shared_ns.saturating_sub(self.origin_shared_ns))
    }

    /// The `Instant` the clock was created at.
    pub fn origin(&self) -> Instant {
        self.origin
    }
}

impl TimeSource for SystemClock {
    #[inline]
    fn now(&self) -> Timestamp {
        Timestamp::from_ns(self.origin.elapsed().as_nanos() as u64)
    }
}

/// Nanoseconds on a monotonic clock that every process of this PC shares.
///
/// Applications, the compositor and the daemon exchange times (predicted
/// display times, pose timestamps) on this clock.  On Windows it is the
/// performance counter, which is also what graphics drivers report present
/// and vsync times on.
#[cfg(windows)]
pub fn shared_now_ns() -> u64 {
    let mut count = 0i64;
    // SAFETY: the call only writes the counter to the pointer it is given,
    // and can't fail since Windows XP.
    unsafe { qpc::QueryPerformanceCounter(&mut count) };
    performance_counter_to_ns(count)
}

/// Nanoseconds on a monotonic clock that every process of this PC shares.
///
/// On Linux it is CLOCK_MONOTONIC, which is also what Vulkan and the display
/// report present and vsync times on, and what OpenXR converts times to.
#[cfg(target_os = "linux")]
pub fn shared_now_ns() -> u64 {
    let mut now = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    // SAFETY: the call only writes the time to the pointer it is given, and
    // every Linux has this clock.
    unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut now) };
    now.tv_sec as u64 * 1_000_000_000 + now.tv_nsec as u64
}

/// Nanoseconds on a monotonic clock that every process of this Mac shares.  It
/// stands still while the Mac sleeps, as the system's own clock for pictures.
#[cfg(target_os = "macos")]
pub fn shared_now_ns() -> u64 {
    let mut now = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    // SAFETY: the call only writes the time to the pointer it is given, and
    // every macOS since 10.12 has this clock.
    unsafe { libc::clock_gettime(libc::CLOCK_UPTIME_RAW, &mut now) };
    now.tv_sec as u64 * 1_000_000_000 + now.tv_nsec as u64
}

/// Nanoseconds on this process's own clock: there are no programs to share
/// one with on other systems.
#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
pub fn shared_now_ns() -> u64 {
    static START: OnceLock<Instant> = OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_nanos() as u64
}

/// Convert a value of the Windows performance counter, such as a present or
/// vsync time from DXGI, to the shared clock.
#[cfg(windows)]
pub fn performance_counter_to_ns(count: i64) -> u64 {
    static FREQUENCY: OnceLock<u64> = OnceLock::new();
    let frequency = *FREQUENCY.get_or_init(|| {
        let mut frequency = 0i64;
        // SAFETY: as above.
        unsafe { qpc::QueryPerformanceFrequency(&mut frequency) };
        (frequency.max(1)) as u64
    });
    // Whole seconds first: the product of the count and 10^9 overflows.
    let count = count.max(0) as u64;
    (count / frequency) * 1_000_000_000 + (count % frequency) * 1_000_000_000 / frequency
}

#[cfg(windows)]
mod qpc {
    #[link(name = "kernel32")]
    extern "system" {
        pub fn QueryPerformanceCounter(count: *mut i64) -> i32;
        pub fn QueryPerformanceFrequency(frequency: *mut i64) -> i32;
    }
}

/// Process-global [`SystemClock`] instance.
///
/// The runtime wants one shared origin for servers, apps and tools running in
/// the same process, so this returns a `&'static` clock created on first use.
pub fn global_clock() -> &'static SystemClock {
    static CLOCK: OnceLock<SystemClock> = OnceLock::new();
    CLOCK.get_or_init(SystemClock::new)
}

/// Small deterministic clock used by tests, the simulator and replay tooling.
///
/// It only advances when [`ManualClock::advance_ns`] is called, which makes
/// frame pacing and filter behaviour fully reproducible.
#[derive(Debug, Clone, Default)]
pub struct ManualClock {
    now: std::sync::Arc<std::sync::atomic::AtomicU64>,
}

impl ManualClock {
    /// Create a manual clock starting at zero.
    pub fn new() -> Self {
        Self::default()
    }

    /// Advance the clock, returning the new timestamp.
    pub fn advance_ns(&self, delta_ns: u64) -> Timestamp {
        use std::sync::atomic::Ordering;
        let next = self
            .now
            .fetch_add(delta_ns, Ordering::SeqCst)
            .saturating_add(delta_ns);
        Timestamp::from_ns(next)
    }

    /// Advance by a floating point number of seconds.
    pub fn advance_secs(&self, secs: f64) -> Timestamp {
        self.advance_ns((secs * 1e9).round().max(0.0) as u64)
    }

    /// Overwrite the current time (used when replaying captured logs).
    pub fn set_ns(&self, ns: u64) -> Timestamp {
        use std::sync::atomic::Ordering;
        self.now.store(ns, Ordering::SeqCst);
        Timestamp::from_ns(ns)
    }
}

impl TimeSource for ManualClock {
    fn now(&self) -> Timestamp {
        use std::sync::atomic::Ordering;
        Timestamp::from_ns(self.now.load(Ordering::SeqCst))
    }
}

/// Frame pacing bookkeeping for a fixed-rate loop (camera, tracker, compositor).
///
/// Tracks how far the loop has drifted from its ideal schedule and exposes the
/// jitter statistics the diagnostics crate reports.
#[derive(Debug, Clone)]
pub struct FramePacer {
    interval_ns: u64,
    expected_next: Option<u64>,
    last: Option<Timestamp>,
    /// Exponentially weighted mean of |error| in nanoseconds.
    jitter_ewma_ns: f64,
    frames: u64,
}

impl FramePacer {
    /// Create a pacer for a loop that should tick at `interval`.
    pub fn new(interval: std::time::Duration) -> Self {
        Self {
            interval_ns: interval.as_nanos() as u64,
            expected_next: None,
            last: None,
            jitter_ewma_ns: 0.0,
            frames: 0,
        }
    }

    /// Register the completion of one iteration.
    pub fn tick(&mut self, now: Timestamp) -> FramePacerStats {
        let mut period_secs = 0.0;
        if let Some(last) = self.last {
            period_secs = now.duration_since(last).as_secs_f64();
        }
        let expected = match self.expected_next {
            Some(e) => Some(e),
            None => Some(now.ns.saturating_add(self.interval_ns)),
        };
        if let Some(e) = expected {
            let err = (now.ns as i64 - e as i64) as f64;
            // EWMA with ~20 sample time constant keeps short bursts visible.
            self.jitter_ewma_ns = if self.frames == 0 {
                err.abs()
            } else {
                self.jitter_ewma_ns * 0.95 + err.abs() * 0.05
            };
            self.expected_next = Some(e.saturating_add(self.interval_ns));
        }
        self.last = Some(now);
        self.frames = self.frames.saturating_add(1);
        FramePacerStats {
            frames: self.frames,
            interval_secs: self.interval_ns as f64 / 1e9,
            period_secs,
            jitter_ewma_ns: self.jitter_ewma_ns,
        }
    }

    /// Next scheduled deadline for the loop, if it has started.
    pub fn next_deadline(&self) -> Option<Timestamp> {
        self.expected_next.map(Timestamp::from_ns)
    }
}

/// Snapshot of pacer statistics handed to the diagnostics layer.
#[derive(Debug, Clone, Copy)]
pub struct FramePacerStats {
    pub frames: u64,
    pub interval_secs: f64,
    pub period_secs: f64,
    pub jitter_ewma_ns: f64,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manual_clock_advances_monotonically() {
        let clock = ManualClock::new();
        let a = clock.now();
        let b = clock.advance_ns(5);
        assert_eq!(b - a, 5);
        clock.set_ns(100);
        assert_eq!(clock.now().as_ns(), 100);
    }

    #[test]
    fn clocks_of_a_process_agree() {
        let a = SystemClock::new();
        std::thread::sleep(std::time::Duration::from_millis(3));
        let b = SystemClock::new();
        let (first, second) = (a.now(), b.now());
        assert!(second >= first && second - first < 50_000_000, "{first:?} {second:?}");
    }

    #[test]
    fn shared_times_convert_both_ways() {
        let clock = SystemClock::new();
        let at = clock.now();
        assert_eq!(clock.from_shared_ns(clock.to_shared_ns(at)), at);
        // The shared clock and the process's clock run together.
        let drift = shared_now_ns() as i64 - clock.to_shared_ns(clock.now()) as i64;
        assert!(drift.abs() < 2_000_000, "{drift} ns apart");
    }

    #[test]
    fn pacer_reports_jitter() {
        let mut pacer = FramePacer::new(std::time::Duration::from_millis(11));
        pacer.tick(Timestamp::from_ns(0));
        let stats = pacer.tick(Timestamp::from_ns(20_000_000));
        assert_eq!(stats.frames, 2);
        assert!(stats.period_secs > 0.0);
        assert!(stats.jitter_ewma_ns > 0.0);
    }

    #[test]
    fn duration_since_saturates_at_zero() {
        let a = Timestamp::from_ns(10);
        let b = Timestamp::from_ns(30);
        assert_eq!(a.duration_since(b), std::time::Duration::ZERO);
        assert_eq!(b.duration_since(a).as_nanos(), 20);
    }
}