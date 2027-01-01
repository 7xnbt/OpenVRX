//! The system's clock, and how a program turns what it says into the times of
//! OpenXR: Windows' counter, or `CLOCK_MONOTONIC` on Linux.

use openvrx_openxr::sys::*;

use crate::app::App;
use crate::call;
use crate::xr::ok;

/// What converts between the two.
#[cfg(windows)]
pub const EXTENSION: &str = "XR_KHR_win32_convert_performance_counter_time";
/// What converts between the two.
#[cfg(target_os = "linux")]
pub const EXTENSION: &str = "XR_KHR_convert_timespec_time";

#[cfg(windows)]
mod system {
    use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};

    use super::*;

    pub fn now() -> i64 {
        let mut counter = 0;
        // SAFETY: the pointer is valid.
        unsafe { QueryPerformanceCounter(&mut counter) }.expect("the clock");
        counter
    }

    pub fn a_second() -> i64 {
        let mut frequency = 0;
        // SAFETY: the pointer is valid.
        unsafe { QueryPerformanceFrequency(&mut frequency) }.expect("the clock");
        frequency
    }

    pub fn to_time(app: &App, moment: i64) -> XrTime {
        let mut time = 0;
        ok(call!(app.xr.xrConvertWin32PerformanceCounterToTimeKHR(app.instance, &moment, &mut time)));
        time
    }

    pub fn from_time(app: &App, time: XrTime) -> i64 {
        let mut moment = 0;
        ok(call!(app.xr.xrConvertTimeToWin32PerformanceCounterKHR(app.instance, time, &mut moment)));
        moment
    }
}

#[cfg(target_os = "linux")]
mod system {
    use super::*;

    const SECOND: i64 = 1_000_000_000;

    pub fn now() -> i64 {
        let mut now = libc::timespec { tv_sec: 0, tv_nsec: 0 };
        // SAFETY: the pointer is valid.
        assert_eq!(unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut now) }, 0);
        now.tv_sec * SECOND + now.tv_nsec
    }

    pub fn a_second() -> i64 {
        SECOND
    }

    pub fn to_time(app: &App, moment: i64) -> XrTime {
        let (moment, mut time) = (Timespec { seconds: moment / SECOND, nanoseconds: moment % SECOND }, 0);
        ok(call!(app.xr.xrConvertTimespecTimeToTimeKHR(app.instance, &moment, &mut time)));
        time
    }

    pub fn from_time(app: &App, time: XrTime) -> i64 {
        let mut moment = Timespec { seconds: 0, nanoseconds: 0 };
        ok(call!(app.xr.xrConvertTimeToTimespecTimeKHR(app.instance, time, &mut moment)));
        assert!((0..SECOND).contains(&moment.nanoseconds), "{moment:?}");
        moment.seconds * SECOND + moment.nanoseconds
    }
}

pub use system::{a_second, from_time, now, to_time};
