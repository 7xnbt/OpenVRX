//! `IVRApplications_008`, as SteamVR's server gives it to drivers.
//!
//! Steam Link's driver (`vrlink`) asks for it while it starts, and calls
//! `GetCurrentSceneProcessId` on it in every `Present` without looking
//! whether it got it: without it the driver goes down with the first picture.
//! When a headset hasn't sent anything for a while it also asks which
//! application that process is (`GetApplicationKeyByProcessId`), to decide
//! whether to end.
//!
//! The driver host doesn't know which application shows the scene, so the
//! answer is that none does, which the driver handles.  The other functions
//! aren't used by any driver OpenVRX knows: they answer 0 and are named in the
//! log once, so that a driver that needs one can be recognized.

use std::ffi::c_char;
use std::hint::black_box;

use super::{give_text, serve, Call};
use crate::openvr::host_side::This;

/// How many functions version 8 has.
const SLOTS: usize = 31;

/// The functions' names, in their order in the table.
const NAMES: [&str; SLOTS] = [
    "AddApplicationManifest",
    "RemoveApplicationManifest",
    "IsApplicationInstalled",
    "GetApplicationCount",
    "GetApplicationKeyByIndex",
    "GetApplicationKeyByProcessId",
    "LaunchApplication",
    "LaunchTemplateApplication",
    "LaunchApplicationFromMimeType",
    "LaunchDashboardOverlay",
    "CancelApplicationLaunch",
    "IdentifyApplication",
    "GetApplicationProcessId",
    "GetApplicationsErrorNameFromEnum",
    "GetApplicationPropertyString",
    "GetApplicationPropertyBool",
    "GetApplicationPropertyUint64",
    "SetApplicationAutoLaunch",
    "GetApplicationAutoLaunch",
    "SetDefaultApplicationForMimeType",
    "GetDefaultApplicationForMimeType",
    "GetApplicationSupportedMimeTypes",
    "GetApplicationsThatSupportMimeType",
    "GetApplicationLaunchArguments",
    "GetStartingApplication",
    "GetSceneApplicationState",
    "PerformApplicationPrelaunchCheck",
    "GetSceneApplicationStateNameFromEnum",
    "LaunchInternalProcess",
    "RegisterSubprocess",
    "GetCurrentSceneProcessId",
];

/// `GetApplicationKeyByProcessId(process, buffer, size) -> EVRApplicationError`
const KEY_BY_PROCESS: usize = 5;
/// `GetCurrentSceneProcessId() -> u32`
const SCENE_PROCESS: usize = 30;

/// `VRApplicationError_UnknownApplication`
const UNKNOWN_APPLICATION: usize = 104;

/// The table.  The first three arguments after the object come in registers
/// and are passed on; the functions that aren't understood ignore them.
#[repr(C)]
pub(super) struct ApplicationsVtable([unsafe extern "system" fn(This, usize, usize, usize) -> usize; SLOTS]);

macro_rules! table {
    ($($slot:literal)*) => {
        ApplicationsVtable([$(slot::<$slot>),*])
    };
}

pub(super) static TABLE: ApplicationsVtable = table![
    0 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18 19 20 21 22 23 24 25 26 27 28 29 30
];

unsafe extern "system" fn slot<const SLOT: usize>(this: This, first: usize, second: usize, third: usize) -> usize {
    // The number keeps the functions apart, as the name does elsewhere.
    serve(this, "IVRApplications_008", 0, |call| answer(call, black_box(SLOT), [first, second, third]))
}

fn answer(call: &Call, slot: usize, arguments: [usize; 3]) -> usize {
    let function = format!("IVRApplications_008::{}", NAMES[slot]);
    match slot {
        SCENE_PROCESS => {
            call.driver.first_call(&function, || "0: the driver host doesn't know which application shows the scene".into());
            0
        }
        KEY_BY_PROCESS => {
            let (process, buffer, size) = (arguments[0] as u32, arguments[1] as *mut c_char, arguments[2] as u32);
            call.driver.first_call(&function, || format!("process {process} is no application the driver host knows"));
            // SAFETY: the driver's buffer with the room it says, or null.
            unsafe { give_text("", buffer, size) };
            UNKNOWN_APPLICATION
        }
        _ => {
            call.driver.complain(&function, || "it's answered with 0: no driver OpenVRX knows uses it".into());
            0
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_table_is_as_long_as_version_8() {
        assert_eq!(size_of::<ApplicationsVtable>(), SLOTS * 8);
        assert_eq!(NAMES[SCENE_PROCESS], "GetCurrentSceneProcessId");
        assert_eq!(NAMES[KEY_BY_PROCESS], "GetApplicationKeyByProcessId");
    }
}
