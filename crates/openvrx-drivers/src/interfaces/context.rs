//! `IVRDriverContext`: where a driver gets everything else.

use std::ffi::{c_char, c_void, CStr};
use std::ptr::null_mut;

use super::{give, serve};
use crate::openvr::host_side::{DriverContextVtable, This};
use crate::openvr::numbers::init_error;

pub(super) static TABLE: DriverContextVtable = DriverContextVtable { get_generic_interface, get_driver_handle };

unsafe extern "system" fn get_generic_interface(this: This, name: *const c_char, error: *mut i32) -> *mut c_void {
    // SAFETY: the places are the driver's, or null.
    give(error, init_error::INTERFACE_NOT_FOUND);
    serve(this, "IVRDriverContext::GetGenericInterface", null_mut(), |call| {
        // SAFETY: a name that isn't null is a text.
        let Some(name) = (!name.is_null()).then(|| unsafe { CStr::from_ptr(name) }).filter(|name| !name.is_empty()) else {
            call.complain(|| "it asks for an interface without a name".into());
            return null_mut();
        };
        let Some(interface) = call.driver.objects.get().and_then(|objects| objects.find(name)) else {
            call.driver.refuse_interface(&name.to_string_lossy());
            return null_mut();
        };
        // SAFETY: as above.
        unsafe { give(error, init_error::NONE) };
        interface
    })
}

unsafe extern "system" fn get_driver_handle(this: This) -> u64 {
    serve(this, "IVRDriverContext::GetDriverHandle", 0, |call| call.driver.handle())
}
