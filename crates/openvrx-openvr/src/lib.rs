//! The OpenVR library.
//!
//! Programs written for SteamVR bring Valve's `openvr_api.dll`, which loads
//! `bin/vrclient_x64.dll` from the folder of the VR runtime.  This is that
//! file.  It gives programs OpenVR's interfaces in every version they ask
//! for and talks to the runtime through [`openvrx_client`].
//!
//! * [`core`]: the interface `openvr_api.dll` itself uses.
//! * [`program`]: the program between `Init` and `Cleanup`.
//! * [`abi`]: Rust functions as methods, and the tables they are called
//!   through.
//! * [`interfaces`]: the methods.
//! * [`events`], [`textures`], [`types`], [`names`], [`handles`], [`paths`],
//!   [`adapters`]: what several interfaces need.
//!
//! ## State
//!
//! Every interface has its methods.  They are tested with a runtime and a
//! compositor of the tests; what OpenVRX can't do is refused with OpenVR's
//! own error and noted in the program's log.  No game has been tried with it.

pub mod abi;
pub mod adapters;
pub mod core;
pub mod events;
pub mod handles;
pub mod interfaces;
pub mod names;
pub mod paths;
mod present;
pub mod program;
mod start;
pub mod textures;
pub mod types;

use std::ffi::{c_char, c_void};
use std::path::PathBuf;

use windows::core::PCWSTR;
use windows::Win32::Foundation::HMODULE;
use windows::Win32::System::LibraryLoader::{
    GetModuleFileNameW, GetModuleHandleExW, GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, GET_MODULE_HANDLE_EX_FLAG_PIN,
    GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
};

/// What `openvr_api.dll` looks for.
///
/// # Safety
/// `name` is null or text; `code` is null or good for an `int`.
#[no_mangle]
pub unsafe extern "system" fn VRClientCoreFactory(name: *const c_char, code: *mut i32) -> *const c_void {
    // SAFETY: the same conditions.
    unsafe { self::core::factory(name, code) }
}

/// Its name in very old versions.
///
/// # Safety
/// As for [`VRClientCoreFactory`].
#[no_mangle]
pub unsafe extern "system" fn HmdSystemFactory(name: *const c_char, code: *mut i32) -> *const c_void {
    // SAFETY: the same conditions.
    unsafe { self::core::factory(name, code) }
}

/// Keep the library in memory until the process ends.
///
/// `openvr_api.dll` lets go of it after `VR_Shutdown`, but programs keep
/// addresses of interfaces, and the log and graphics objects may be in use.
pub(crate) fn stay_loaded() {
    if let Err(error) = own_module(GET_MODULE_HANDLE_EX_FLAG_PIN) {
        tracing::warn!(%error, "the library can't keep itself loaded");
    }
}

/// Where the library is.
pub(crate) fn library_path() -> Option<PathBuf> {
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
