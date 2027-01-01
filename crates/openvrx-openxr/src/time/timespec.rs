//! Times as `clock_gettime` tells them for `CLOCK_MONOTONIC`.  Proton makes the
//! performance counter of Windows programs from them.

use super::check;
use crate::border::{guard, Out};
use crate::error::Failure;
use crate::extensions::Extension;
use crate::sys::*;

const SECOND: i64 = 1_000_000_000;

/// `xrConvertTimespecTimeToTimeKHR`
pub unsafe extern "system" fn from_timespec(instance: XrInstance, timespec: *const Timespec, time: *mut XrTime) -> XrResult {
    guard("xrConvertTimespecTimeToTimeKHR", || {
        instance.get()?.need(Extension::TimespecTime)?;
        // SAFETY: the program passes pointers as the specification says.
        let (timespec, out) = unsafe { (timespec.as_ref(), Out::new(time, "time")?) };
        let timespec = *timespec.ok_or_else(|| Failure::invalid("timespecTime is null"))?;
        let time = timespec.seconds.checked_mul(SECOND).and_then(|ns| ns.checked_add(timespec.nanoseconds));
        let time = time.filter(|time| *time > 0 && (0..SECOND).contains(&timespec.nanoseconds));
        out.set(time.ok_or_else(|| Failure::new(XrResult::ERROR_TIME_INVALID, format!("the clock never says {timespec:?}")))?);
        Ok(XrResult::SUCCESS)
    })
}

/// `xrConvertTimeToTimespecTimeKHR`
pub unsafe extern "system" fn to_timespec(instance: XrInstance, time: XrTime, timespec: *mut Timespec) -> XrResult {
    guard("xrConvertTimeToTimespecTimeKHR", || {
        instance.get()?.need(Extension::TimespecTime)?;
        // SAFETY: the program passes pointers as the specification says.
        let out = unsafe { Out::new(timespec, "timespecTime") }?;
        let time = check(time)? as i64;
        out.set(Timespec { seconds: time / SECOND, nanoseconds: time % SECOND });
        Ok(XrResult::SUCCESS)
    })
}
