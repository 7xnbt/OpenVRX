//! Time.
//!
//! `XrTime` is the clock that OpenVRX's processes share, in nanoseconds: on
//! Windows that is the performance counter.

use std::sync::OnceLock;

use openvrx_core::time::{performance_counter_to_ns, shared_now_ns};
use windows::Win32::System::Performance::QueryPerformanceFrequency;

use crate::border::{guard, Out};
use crate::error::{Failure, Outcome};
use crate::extensions::Extension;
use crate::sys::*;

/// The time now.
pub fn now() -> XrTime {
    shared_now_ns() as XrTime
}

/// A time a program passed.  Zero and less never are times.
pub fn check(time: XrTime) -> Outcome<u64> {
    if time > 0 {
        return Ok(time as u64);
    }
    Err(Failure::new(XrResult::ERROR_TIME_INVALID, format!("{time} is not a time")))
}

/// The performance counter at a time.
fn counter_at(ns: u64) -> i64 {
    static FREQUENCY: OnceLock<u64> = OnceLock::new();
    let frequency = *FREQUENCY.get_or_init(|| {
        let mut frequency = 0;
        // SAFETY: the call only writes the number to the pointer.
        match unsafe { QueryPerformanceFrequency(&mut frequency) } {
            Ok(()) => frequency.max(1) as u64,
            // It can't fail since Windows XP.
            Err(_) => 10_000_000,
        }
    });
    let count = u128::from(ns) * u128::from(frequency) / 1_000_000_000;
    i64::try_from(count).unwrap_or(i64::MAX)
}

/// `xrConvertWin32PerformanceCounterToTimeKHR`
pub unsafe extern "system" fn from_counter(instance: XrInstance, counter: *const i64, time: *mut XrTime) -> XrResult {
    guard("xrConvertWin32PerformanceCounterToTimeKHR", || {
        instance.get()?.need(Extension::Win32Time)?;
        // SAFETY: the program passes pointers as the specification says.
        let (counter, out) = unsafe { (counter.as_ref(), Out::new(time, "time")?) };
        let counter = *counter.ok_or_else(|| Failure::invalid("performanceCounter is null"))?;
        if counter <= 0 {
            return Err(Failure::new(XrResult::ERROR_TIME_INVALID, format!("the performance counter was never {counter}")));
        }
        out.set(performance_counter_to_ns(counter) as XrTime);
        Ok(XrResult::SUCCESS)
    })
}

/// `xrConvertTimeToWin32PerformanceCounterKHR`
pub unsafe extern "system" fn to_counter(instance: XrInstance, time: XrTime, counter: *mut i64) -> XrResult {
    guard("xrConvertTimeToWin32PerformanceCounterKHR", || {
        instance.get()?.need(Extension::Win32Time)?;
        // SAFETY: the program passes pointers as the specification says.
        let out = unsafe { Out::new(counter, "performanceCounter") }?;
        out.set(counter_at(check(time)?));
        Ok(XrResult::SUCCESS)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counter_and_time_convert_into_each_other() {
        for counter in [1, 12_345_678, 987_654_321_000, 86_400 * 365 * 10_000_000] {
            let there = performance_counter_to_ns(counter);
            assert!((counter_at(there) - counter).abs() <= 1, "{counter}");
        }
        let now = now();
        assert!((performance_counter_to_ns(counter_at(now as u64)) as i64 - now).abs() < 1000);
        assert_eq!(counter_at(u64::MAX).signum(), 1);
    }

    #[test]
    fn zero_is_no_time() {
        assert_eq!(check(0).unwrap_err().code, XrResult::ERROR_TIME_INVALID);
        assert_eq!(check(-5).unwrap_err().code, XrResult::ERROR_TIME_INVALID);
        assert_eq!(check(5), Ok(5));
    }
}
