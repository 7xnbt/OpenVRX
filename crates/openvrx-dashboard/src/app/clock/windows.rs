//! From Windows.

use windows::core::PCWSTR;
use windows::Win32::Globalization::{GetTimeFormatEx, TIME_NOSECONDS};

/// The time as the user has it in the taskbar.
pub(in crate::app) fn clock() -> String {
    let mut text = [0_u16; 32];
    // SAFETY: a missing name, time and format mean the user's own; the
    // function knows the size of the buffer.
    let length = unsafe { GetTimeFormatEx(PCWSTR::null(), TIME_NOSECONDS, None, PCWSTR::null(), Some(&mut text)) };
    String::from_utf16_lossy(&text[..(length.max(1) - 1) as usize])
}
