//! `IVRClientCore`: what Valve's openvr_api.dll asks this library for.
//!
//! The program's copy of that file finds the runtime's folder, loads
//! `bin/vrclient_x64.dll` from it, asks [`factory`] for this interface and
//! does everything else through it.  Its methods work before `Init`, so they
//! aren't made like those of the other interfaces.

use std::collections::BTreeSet;
use std::ffi::{c_char, c_void, CStr};
use std::sync::atomic::Ordering;
use std::sync::Mutex;

use openvrx_client::RuntimeLink;
use openvrx_ipc::shared::{runtime_block_name, RuntimeBlock, SharedBlock};

use crate::abi::{guarded, tables, Argument, Text};
use crate::interfaces::ALL;
use crate::program::{self, lock, InitError};
use crate::{abi::Answer, names};

/// An object of C++: the address of its methods comes first.
#[repr(C)]
struct Core {
    methods: *const *const c_void,
}

// SAFETY: it points to a table that never changes.
unsafe impl Sync for Core {}

#[repr(transparent)]
struct Methods<const N: usize>([*const c_void; N]);

// SAFETY: addresses of functions.
unsafe impl<const N: usize> Sync for Methods<N> {}

static METHODS_3: Methods<7> = Methods([
    init_3 as *const c_void,
    cleanup as *const c_void,
    is_interface_version_valid as *const c_void,
    get_generic_interface as *const c_void,
    is_hmd_present as *const c_void,
    english_error as *const c_void,
    error_name as *const c_void,
]);
static METHODS_2: Methods<7> = Methods([
    init_2 as *const c_void,
    cleanup as *const c_void,
    is_interface_version_valid as *const c_void,
    get_generic_interface as *const c_void,
    is_hmd_present as *const c_void,
    english_error as *const c_void,
    error_name as *const c_void,
]);
static METHODS_1: Methods<6> = Methods([
    init_1 as *const c_void,
    cleanup as *const c_void,
    is_interface_version_valid as *const c_void,
    get_generic_interface as *const c_void,
    is_hmd_present as *const c_void,
    error_name as *const c_void,
]);

static CORE_3: Core = Core { methods: METHODS_3.0.as_ptr() };
static CORE_2: Core = Core { methods: METHODS_2.0.as_ptr() };
static CORE_1: Core = Core { methods: METHODS_1.0.as_ptr() };

/// Give out the interface `name`.
///
/// # Safety
/// `name` is null or text; `code` is null or good for an `int`.
pub unsafe fn factory(name: *const c_char, code: *mut i32) -> *const c_void {
    // SAFETY: see above.
    let name = unsafe { Text::from_raw(name) };
    let core = match name.or_empty() {
        "IVRClientCore_003" => Some(&CORE_3),
        "IVRClientCore_002" => Some(&CORE_2),
        "IVRClientCore_001" => Some(&CORE_1),
        _ => None,
    };
    if !code.is_null() {
        let result = if core.is_some() { InitError::NONE } else { InitError::INTERFACE_NOT_FOUND };
        // SAFETY: see above.
        unsafe { code.write(result.0) };
    }
    core.map_or(std::ptr::null(), |core| (core as *const Core).cast())
}

unsafe extern "system" fn init_3(_core: *mut c_void, application_type: i32, startup: *const c_char) -> i32 {
    // SAFETY: the program passes text or nothing.
    let startup = unsafe { Text::from_raw(startup) };
    guarded("Init", || program::init(application_type, startup.or_empty())).unwrap_or(InitError::INTERNAL).0
}

extern "system" fn init_2(_core: *mut c_void, application_type: i32) -> i32 {
    guarded("Init", || program::init(application_type, "")).unwrap_or(InitError::INTERNAL).0
}

/// The oldest one is for programs that draw the world.
extern "system" fn init_1(_core: *mut c_void) -> i32 {
    guarded("Init", || program::init(1, "")).unwrap_or(InitError::INTERNAL).0
}

extern "system" fn cleanup(_core: *mut c_void) {
    guarded("Cleanup", program::cleanup);
}

unsafe extern "system" fn is_interface_version_valid(_core: *mut c_void, name: *const c_char) -> i32 {
    // SAFETY: the program passes text or nothing.
    let name = unsafe { Text::from_raw(name) };
    let valid = guarded("IsInterfaceVersionValid", || tables::exists(ALL, name.or_empty()));
    if valid == Some(true) { InitError::NONE.0 } else { InitError::INTERFACE_NOT_FOUND.0 }
}

unsafe extern "system" fn get_generic_interface(_core: *mut c_void, name: *const c_char, code: *mut i32) -> *const c_void {
    // SAFETY: the program passes text or nothing.
    let name = unsafe { Text::from_raw(name) };
    let (found, result) = guarded("GetGenericInterface", || interface(name.or_empty())).unwrap_or((None, InitError::INTERNAL));
    if !code.is_null() {
        // SAFETY: the program has room for the code there.
        unsafe { code.write(result.0) };
    }
    found.unwrap_or(std::ptr::null())
}

fn interface(name: &str) -> (Option<*const c_void>, InitError) {
    /// What was asked for already, to log everything once.
    static ASKED: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());
    if program::current().is_none() {
        return (None, InitError::NOT_INITIALIZED);
    }
    let found = tables::get(ALL, name);
    if lock(&ASKED).insert(name.to_owned()) {
        if found.is_some() {
            tracing::info!(name, "the program uses this interface");
        } else {
            tracing::warn!(name, "the program asks for an interface that OpenVRX doesn't have");
        }
    }
    let code = if found.is_some() { InitError::NONE } else { InitError::INTERFACE_NOT_FOUND };
    (found, code)
}

/// Whether it is worth calling `Init`.  Programs ask before they do, then
/// nothing may be started or left behind.
extern "system" fn is_hmd_present(_core: *mut c_void) -> bool {
    guarded("BIsHmdPresent", || {
        if let Some(program) = program::current() {
            return program.class(0) != 0;
        }
        if RuntimeLink::is_running() {
            return SharedBlock::<RuntimeBlock>::open(&runtime_block_name(), false)
                .is_ok_and(|block| block.devices[0].class.load(Ordering::Acquire) != 0);
        }
        // Without a runtime, answer as SteamVR does: from what is plugged in
        // and the drivers on this PC.  `Init` then starts OpenVRX.
        crate::present::headset_is_present()
    })
    .unwrap_or(false)
}

extern "system" fn error_name(_core: *mut c_void, code: i32) -> *const c_char {
    guarded("GetIDForVRInitError", || names::of("EVRInitError", code).into_raw()).unwrap_or(c"".as_ptr())
}

extern "system" fn english_error(_core: *mut c_void, code: i32) -> *const c_char {
    guarded("GetEnglishStringForHmdError", || english(InitError(code)).as_ptr()).unwrap_or(c"".as_ptr())
}

/// What programs show the user.
fn english(code: InitError) -> &'static CStr {
    match code {
        InitError::NONE => c"No error",
        InitError::INTERFACE_NOT_FOUND => c"OpenVRX does not have something this program needs (105)",
        InitError::HMD_NOT_FOUND => c"No headset was found (108)",
        InitError::NOT_INITIALIZED => c"The program has not started VR (109)",
        InitError::NO_SERVER_FOR_BACKGROUND_APP => c"OpenVRX is not running (121)",
        InitError::INTERNAL => c"Something went wrong in OpenVRX; see the program's log (124)",
        InitError::INVALID_APPLICATION_TYPE => c"OpenVRX does not know this kind of program (130)",
        InitError::WATCHDOG_DISABLED => c"OpenVRX does not start when a controller is switched on (132)",
        InitError::ALREADY_RUNNING => c"The program uses VR already (143)",
        InitError::MISMATCHED_RUNTIMES => c"Parts of OpenVRX have different versions; install it again (148)",
        InitError::CONNECT_FAILED => c"OpenVRX could not be reached or started (301)",
        InitError::COMPOSITOR_CONNECT_FAILED => c"OpenVRX cannot show anything in the headset (306)",
        // The name says more than nothing.
        InitError(other) => names::of("EVRInitError", other).0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_factory_knows_three_versions() {
        let mut code = -1;
        for name in [c"IVRClientCore_001", c"IVRClientCore_002", c"IVRClientCore_003"] {
            // SAFETY: text, and room for a number.
            assert!(!unsafe { factory(name.as_ptr(), &mut code) }.is_null());
            assert_eq!(code, 0);
        }
        // SAFETY: as above; null is allowed for both.
        unsafe {
            assert!(factory(c"IVRClientCore_004".as_ptr(), &mut code).is_null());
            assert_eq!(code, 105);
            assert!(factory(std::ptr::null(), std::ptr::null_mut()).is_null());
        }
    }

    #[test]
    fn errors_have_words_and_names() {
        assert_eq!(english(InitError::HMD_NOT_FOUND), c"No headset was found (108)");
        assert_eq!(english(InitError(400)), c"VRInitError_Compositor_Failed");
        // SAFETY: the texts stay.
        assert_eq!(unsafe { CStr::from_ptr(error_name(std::ptr::null_mut(), 108)) }, c"VRInitError_Init_HmdNotFound");
    }
}
