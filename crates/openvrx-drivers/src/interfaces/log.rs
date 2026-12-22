//! `IVRDriverLog`: what drivers want to have written down.

use std::ffi::c_char;

use super::{serve, text};
use crate::openvr::host_side::{DriverLogVtable, This};

pub(super) static TABLE: DriverLogVtable = DriverLogVtable { log };

unsafe extern "system" fn log(this: This, line: *const c_char) {
    serve(this, "IVRDriverLog::Log", (), |call| {
        // SAFETY: the driver passes a text or null.
        if let Some(line) = unsafe { text(line) } {
            call.driver.log_line(&line);
        }
    });
}
