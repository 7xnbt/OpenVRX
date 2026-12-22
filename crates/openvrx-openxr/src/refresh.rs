//! The refresh rate of the display (`XR_FB_display_refresh_rate`).
//!
//! The user chooses it in OpenVRX; a program can't.  So the only rate on
//! offer is the one the display runs at.

use crate::border::{enumerate, guard, Out};
use crate::error::{Failure, Outcome};
use crate::extensions::Extension;
use crate::session::Session;
use crate::sys::*;

/// The rate the display runs at, in Hertz.
fn current(session: &Session) -> Outcome<f32> {
    session.instance.need(Extension::RefreshRate)?;
    let display = session.instance.display();
    display.map(|display| display.geometry.refresh_hz).ok_or_else(|| Failure::new(XrResult::ERROR_RUNTIME_FAILURE, "there is no headset"))
}

/// `xrEnumerateDisplayRefreshRatesFB`
pub unsafe extern "system" fn enumerate_rates(session: XrSession, capacity: u32, count: *mut u32, rates: *mut f32) -> XrResult {
    guard("xrEnumerateDisplayRefreshRatesFB", || {
        let session = session.get()?;
        let code = session.code()?;
        // SAFETY: the program passes pointers as the specification says.
        unsafe { enumerate(&[current(&session)?], capacity, count, rates) }.map(|_| code)
    })
}

/// `xrGetDisplayRefreshRateFB`
pub unsafe extern "system" fn get(session: XrSession, rate: *mut f32) -> XrResult {
    guard("xrGetDisplayRefreshRateFB", || {
        let session = session.get()?;
        // SAFETY: the program passes pointers as the specification says.
        let out = unsafe { Out::new(rate, "displayRefreshRate") }?;
        let code = session.code()?;
        out.set(current(&session)?);
        Ok(code)
    })
}

/// `xrRequestDisplayRefreshRateFB`
pub unsafe extern "system" fn request(session: XrSession, rate: f32) -> XrResult {
    guard("xrRequestDisplayRefreshRateFB", || {
        let session = session.get()?;
        let code = session.code()?;
        let current = current(&session)?;
        // Zero leaves it to the runtime.
        if rate == 0.0 || (rate - current).abs() < 0.1 {
            return Ok(code);
        }
        let text = format!("the display runs at {current} Hz and can't be switched to {rate}");
        Err(Failure::new(XrResult::ERROR_DISPLAY_REFRESH_RATE_UNSUPPORTED_FB, text))
    })
}
