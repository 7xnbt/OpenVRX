//! Time.
//!
//! `XrTime` is the clock that OpenVRX's processes share, in nanoseconds: on
//! Windows that is the performance counter, on Linux `CLOCK_MONOTONIC`.  An
//! extension converts it to what the system's own functions say.

#[cfg(windows)]
pub mod counter;
#[cfg(not(windows))]
pub mod timespec;

use openvrx_core::time::shared_now_ns;

use crate::error::{Failure, Outcome};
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zero_is_no_time() {
        assert_eq!(check(0).unwrap_err().code, XrResult::ERROR_TIME_INVALID);
        assert_eq!(check(-5).unwrap_err().code, XrResult::ERROR_TIME_INVALID);
        assert_eq!(check(5), Ok(5));
    }
}
