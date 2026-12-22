//! `IVRDriverManager`: which other drivers there are.

use std::ffi::c_char;

use super::{give_text, serve, text};
use crate::openvr::host_side::{DriverManagerVtable, This};

pub(super) static TABLE: DriverManagerVtable =
    DriverManagerVtable { get_driver_count, get_driver_name, get_driver_handle, is_enabled };

unsafe extern "system" fn get_driver_count(this: This) -> u32 {
    serve(this, "IVRDriverManager::GetDriverCount", 0, |call| call.shared.drivers.len() as u32)
}

unsafe extern "system" fn get_driver_name(this: This, number: u32, buffer: *mut c_char, size: u32) -> u32 {
    serve(this, "IVRDriverManager::GetDriverName", 0, |call| {
        let driver = call.shared.drivers.get(number as usize);
        // SAFETY: the driver says how large its buffer is.
        let needed = unsafe { give_text(driver.map_or("", |driver| driver.name()), buffer, size) };
        if driver.is_some() {
            needed
        } else {
            0
        }
    })
}

unsafe extern "system" fn get_driver_handle(this: This, name: *const c_char) -> u64 {
    serve(this, "IVRDriverManager::GetDriverHandle", 0, |call| {
        // SAFETY: the driver passes a text or null.
        let name = unsafe { text(name) }.unwrap_or_default();
        call.shared.driver(&name).map_or(0, |driver| driver.handle())
    })
}

unsafe extern "system" fn is_enabled(this: This, number: u32) -> bool {
    serve(this, "IVRDriverManager::IsEnabled", false, |call| {
        call.shared.drivers.get(number as usize).is_some_and(|driver| call.shared.is_enabled(driver))
    })
}
