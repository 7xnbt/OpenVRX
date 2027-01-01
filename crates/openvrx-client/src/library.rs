//! The library that this code is part of: the file that a program has loaded.

use std::path::PathBuf;

use windows::core::PCWSTR;
use windows::Win32::Foundation::HMODULE;
use windows::Win32::System::LibraryLoader::{
    GetModuleFileNameW, GetModuleHandleExW, GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, GET_MODULE_HANDLE_EX_FLAG_PIN,
    GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
};

/// Keep the library in memory until the process ends.
///
/// Whoever loaded it lets go of it when the program leaves VR, but programs
/// keep addresses of functions, other threads may still be in here, and the
/// log and graphics objects may be in use.
pub fn stay_loaded() {
    if let Err(error) = own_module(GET_MODULE_HANDLE_EX_FLAG_PIN) {
        tracing::warn!(%error, "the library can't keep itself loaded");
    }
}

/// Where the library is.
pub fn path() -> Option<PathBuf> {
    let module = own_module(GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT).ok()?;
    let mut path = vec![0u16; 1024];
    loop {
        // SAFETY: the module is this one.
        let length = unsafe { GetModuleFileNameW(module, &mut path) } as usize;
        if length == 0 || path.len() > 1 << 16 {
            return None;
        }
        if length < path.len() {
            return Some(PathBuf::from(String::from_utf16_lossy(&path[..length])));
        }
        path.resize(path.len() * 2, 0);
    }
}

fn own_module(flag: u32) -> windows::core::Result<HMODULE> {
    let mut module = HMODULE::default();
    let here = PCWSTR(own_module as *const u16);
    // SAFETY: with this flag the name is an address inside the module.
    unsafe { GetModuleHandleExW(GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | flag, here, &mut module) }?;
    Ok(module)
}
