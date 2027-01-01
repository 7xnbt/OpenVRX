//! From the C library, in the way of the user's locale.

use std::ffi::CStr;

/// What the user's locale says about the time.
struct Locale(libc::locale_t);

impl Locale {
    /// The one of the environment (`LC_ALL`, `LC_TIME`, `LANG`), or the one that
    /// is always there when that isn't installed.
    fn of_user() -> Self {
        // SAFETY: the names end with a zero byte.
        unsafe {
            let own = libc::newlocale(libc::LC_TIME_MASK, c"".as_ptr(), std::ptr::null_mut());
            Self(if own.is_null() { libc::newlocale(libc::LC_TIME_MASK, c"C".as_ptr(), std::ptr::null_mut()) } else { own })
        }
    }

    /// How it writes a time with its seconds.
    fn format(&self) -> String {
        if self.0.is_null() {
            return String::new();
        }
        // SAFETY: the locale is live, and so is the text as long as it is.
        unsafe { CStr::from_ptr(libc::nl_langinfo_l(libc::T_FMT, self.0)) }.to_string_lossy().into_owned()
    }
}

impl Drop for Locale {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: it was made in `of_user` and nobody else has it.
            unsafe { libc::freelocale(self.0) };
        }
    }
}

/// Whether times written like this have twelve hours and say which half of the
/// day it is.
fn has_halves(format: &str) -> bool {
    ["%r", "%I", "%l", "%p", "%P"].iter().any(|part| format.contains(part))
}

/// Without seconds, like the clocks of the desktops.
fn written([hours, minutes]: [i32; 2], halves: bool) -> String {
    if halves {
        let half = if hours < 12 { "AM" } else { "PM" };
        format!("{}:{minutes:02} {half}", (hours + 11) % 12 + 1)
    } else {
        format!("{hours:02}:{minutes:02}")
    }
}

/// The time of day.
pub(in crate::app) fn clock() -> String {
    // SAFETY: `tm` is plain numbers and a pointer that may be null, and both live
    // for the calls.
    let now = unsafe {
        let mut now: libc::tm = std::mem::zeroed();
        let seconds = libc::time(std::ptr::null_mut());
        if libc::localtime_r(&seconds, &mut now).is_null() {
            return String::new();
        }
        now
    };
    written([now.tm_hour, now.tm_min], has_halves(&Locale::of_user().format()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hours_are_counted_as_the_locale_does() {
        assert!(has_halves("%r") && has_halves("%I:%M:%S %p"));
        assert!(!has_halves("%H:%M:%S") && !has_halves("%T") && !has_halves(""));
        let times = |halves| [[0, 5], [9, 30], [12, 0], [23, 59]].map(|time| written(time, halves));
        assert_eq!(times(false), ["00:05", "09:30", "12:00", "23:59"]);
        assert_eq!(times(true), ["12:05 AM", "9:30 AM", "12:00 PM", "11:59 PM"]);
    }

    #[test]
    fn there_is_a_time() {
        let now = clock();
        assert!(now.contains(':') && now.chars().next().is_some_and(|c| c.is_ascii_digit()), "{now:?}");
    }
}
