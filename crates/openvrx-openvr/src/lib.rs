//! The OpenVR library.
//!
//! Programs written for SteamVR bring Valve's `openvr_api.dll`, which loads
//! `bin/vrclient_x64.dll` from the folder of the VR runtime.  This is that
//! file.  On Linux it is `libopenvr_api.so` or Proton, and
//! `bin/linux64/vrclient.so`.  It gives programs OpenVR's interfaces in every version they ask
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

pub(crate) use openvrx_client::library::{path as library_path, stay_loaded};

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
