//! The numbers of the interface: errors, event types, handles, limits.

use std::ffi::CStr;

/// A device index that stands for no device.
pub const INVALID_DEVICE: u32 = u32::MAX;

/// Longest text a property may hold, with its terminating zero.
pub const MAX_STRING_PROPERTY: usize = 32 * 1024;

/// `ETrackedDeviceClass`
pub mod class {
    #![allow(missing_docs)]
    pub const HEADSET: i32 = 1;
    pub const CONTROLLER: i32 = 2;
    pub const GENERIC_TRACKER: i32 = 3;
    pub const TRACKING_REFERENCE: i32 = 4;
    pub const DISPLAY_REDIRECT: i32 = 5;
}

/// `ETrackingResult`
pub mod tracking_result {
    #![allow(missing_docs)]
    pub const UNINITIALIZED: i32 = 1;
    pub const CALIBRATING_IN_PROGRESS: i32 = 100;
    pub const CALIBRATING_OUT_OF_RANGE: i32 = 101;
    pub const RUNNING_OK: i32 = 200;
    pub const RUNNING_OUT_OF_RANGE: i32 = 201;
    pub const FALLBACK_ROTATION_ONLY: i32 = 300;
}

/// `EVRInitError`
pub mod init_error {
    #![allow(missing_docs)]
    pub const NONE: i32 = 0;
    pub const FILE_NOT_FOUND: i32 = 103;
    pub const FACTORY_NOT_FOUND: i32 = 104;
    pub const INTERFACE_NOT_FOUND: i32 = 105;
    pub const HMD_NOT_FOUND: i32 = 108;
    pub const HMD_NOT_FOUND_PRESENCE_FAILED: i32 = 126;
    pub const DRIVER_FAILED: i32 = 200;
    pub const WIRELESS_HMD_NOT_CONNECTED: i32 = 215;
}

/// `ETrackedPropertyError`
pub mod property_error {
    #![allow(missing_docs)]
    pub const SUCCESS: i32 = 0;
    pub const BUFFER_TOO_SMALL: i32 = 3;
    pub const UNKNOWN_PROPERTY: i32 = 4;
    pub const INVALID_DEVICE: i32 = 5;
    pub const STRING_EXCEEDS_MAXIMUM_LENGTH: i32 = 8;
    pub const INVALID_OPERATION: i32 = 11;
    pub const OUT_OF_MEMORY: i32 = 14;
    pub const INVALID_CONTAINER: i32 = 15;
}

/// `EPropertyWriteType`
pub mod property_write {
    #![allow(missing_docs)]
    pub const SET: i32 = 0;
    pub const ERASE: i32 = 1;
    pub const SET_ERROR: i32 = 2;
}

/// `EVRSettingsError`
pub mod settings_error {
    #![allow(missing_docs)]
    pub const NONE: i32 = 0;
    pub const WRITE_FAILED: i32 = 2;
    pub const READ_FAILED: i32 = 3;
    pub const UNSET_SETTING_HAS_NO_DEFAULT: i32 = 5;
    pub const ACCESS_DENIED: i32 = 6;
}

/// `EVRInputError`
pub mod input_error {
    #![allow(missing_docs)]
    pub const NONE: i32 = 0;
    pub const WRONG_TYPE: i32 = 2;
    pub const INVALID_HANDLE: i32 = 3;
    pub const INVALID_PARAM: i32 = 4;
    pub const MAX_CAPACITY_REACHED: i32 = 6;
    pub const INVALID_BONE_COUNT: i32 = 11;
    pub const PERMISSION_DENIED: i32 = 19;
}

/// `EBlockQueueError`, from the C header of version 2.15.6.
pub mod queue_error {
    #![allow(missing_docs)]
    pub const NONE: i32 = 0;
    pub const ALREADY_EXISTS: i32 = 1;
    pub const NOT_FOUND: i32 = 2;
    pub const BLOCK_NOT_AVAILABLE: i32 = 3;
    pub const INVALID_HANDLE: i32 = 4;
    pub const INVALID_PARAM: i32 = 5;
    pub const INTERNAL: i32 = 7;
}

/// `EVREventType`, the ones that concern drivers.
/// `EVRState`: the state of SteamVR as a whole, as its status window shows it.
pub mod vr_state {
    #![allow(missing_docs)]
    pub const SEARCHING: u32 = 1;
    pub const READY: u32 = 3;
}

pub mod event {
    #![allow(missing_docs)]
    pub const TRACKED_DEVICE_ACTIVATED: u32 = 100;
    pub const TRACKED_DEVICE_DEACTIVATED: u32 = 101;
    pub const TRACKED_DEVICE_UPDATED: u32 = 102;
    pub const IPD_CHANGED: u32 = 105;
    pub const ENTER_STANDBY_MODE: u32 = 106;
    pub const LEAVE_STANDBY_MODE: u32 = 107;
    pub const LENS_DISTORTION_CHANGED: u32 = 110;
    pub const PROPERTY_CHANGED: u32 = 111;
    pub const WIRELESS_DISCONNECT: u32 = 112;
    pub const WIRELESS_RECONNECT: u32 = 113;
    /// `VREvent_StatusUpdate`: how SteamVR is doing as a whole, one of
    /// [`super::vr_state`] in the first four bytes of the data.
    pub const STATUS_UPDATE: u32 = 900;
    pub const DRIVER_REQUESTED_QUIT: u32 = 704;
    pub const INVALIDATE_SWAP_TEXTURE_SETS: u32 = 706;
    pub const MC_IMAGE_UPDATED: u32 = 1000;
    pub const DISPLAY_RECONNECTED: u32 = 1413;
    pub const REQUEST_DISCONNECT_RECONNECT: u32 = 1420;
    pub const HAPTIC_VIBRATION: u32 = 1700;
    pub const VENDOR_SPECIFIC_FIRST: u32 = 10000;
    pub const VENDOR_SPECIFIC_LAST: u32 = 19999;

    /// Whether a driver may send events of this type.  SteamVR 2.19.7 lets
    /// the same ones through.
    pub fn may_be_sent_by_drivers(event: u32) -> bool {
        matches!(
            event,
            LENS_DISTORTION_CHANGED
                | WIRELESS_DISCONNECT
                | WIRELESS_RECONNECT
                | DRIVER_REQUESTED_QUIT
                | INVALIDATE_SWAP_TEXTURE_SETS
                | MC_IMAGE_UPDATED
                | DISPLAY_RECONNECTED
                | REQUEST_DISCONNECT_RECONNECT
                | VENDOR_SPECIFIC_FIRST..=VENDOR_SPECIFIC_LAST
        )
    }

    /// The event that says that something in this section of the settings
    /// changed.
    pub fn settings_changed(section: &str) -> u32 {
        match section.to_ascii_lowercase().as_str() {
            "steamvr" => 857,
            "driver_lighthouse" => 858,
            "driver_null" => 859,
            "userinterface" => 860,
            "notifications" => 861,
            "keyboard" => 862,
            "perfcheck" => 863,
            "dashboard" => 864,
            "webinterface" => 865,
            "trackers" => 866,
            "lastknown" => 867,
            "dismissedwarnings" => 868,
            "gpuspeed" => 869,
            "driver_holographic" => 870,
            s if s.starts_with("driver_") => 872,
            _ => 871,
        }
    }
}

/// What the `EVRInitError` a driver failed with means, in words for the user.
/// `None` for all that have nothing to do with drivers and their hardware.
pub fn init_error_text(code: i32) -> Option<&'static str> {
    Some(match code {
        1 => "unknown error",
        103 => "a file is missing",
        104 => "its library isn't a driver",
        105 => "it needs an interface this runtime doesn't have",
        108 => "its headset isn't connected",
        126 => "its headset isn't connected or its sensor doesn't see anybody",
        200 => "it failed",
        201 => "it failed for an unknown reason",
        202 => "it doesn't know the connected headset",
        203 => "it isn't loaded",
        204 => "it needs a newer version of the runtime",
        205 => "its headset is in use by another program",
        206 => "its headset isn't calibrated",
        207 => "its headset's calibration can't be used",
        208 => "the headset's display wasn't found",
        209 => "it doesn't know the interface for devices",
        212 => "the headset's display mirrors another one",
        213 => "the headset's display wasn't found; on a laptop it may hang on the wrong graphics chip",
        214 => "a driver it depends on isn't installed",
        215 => "its wireless headset isn't connected",
        216 => "its wireless headset isn't connected, and Steam isn't running",
        1000 => "the Oculus runtime can't be reached",
        1001 if cfg!(windows) => "Windows isn't in developer mode",
        1002 => "Oculus Link isn't turned on in the headset",
        1101 => "the headset was found but can't be opened",
        1102 => "the headset was found but doesn't send its configuration",
        1103 => "the headset was found but has no configuration stored",
        1104 | 1105 | 1113 | 1115 => "the headset was found but its configuration makes no sense",
        1106 => "the headset was found but its configuration can't be unpacked",
        1107 => "the headset was found but its firmware version can't be read",
        1108..=1112 => "the headset was found but its user data can't be read",
        1114 => "the Oculus runtime isn't installed properly",
        1150 => "it has to be unlocked first",
        _ => return None,
    })
}

/// The name of an `ETrackedPropertyError`, as `GetPropErrorNameFromEnum`
/// returns it.
pub fn property_error_name(code: i32) -> &'static CStr {
    match code {
        0 => c"TrackedProp_Success",
        1 => c"TrackedProp_WrongDataType",
        2 => c"TrackedProp_WrongDeviceClass",
        3 => c"TrackedProp_BufferTooSmall",
        4 => c"TrackedProp_UnknownProperty",
        5 => c"TrackedProp_InvalidDevice",
        6 => c"TrackedProp_CouldNotContactServer",
        7 => c"TrackedProp_ValueNotProvidedByDevice",
        8 => c"TrackedProp_StringExceedsMaximumLength",
        9 => c"TrackedProp_NotYetAvailable",
        10 => c"TrackedProp_PermissionDenied",
        11 => c"TrackedProp_InvalidOperation",
        12 => c"TrackedProp_CannotWriteToWildcards",
        13 => c"TrackedProp_IPCReadFailure",
        14 => c"TrackedProp_OutOfMemory",
        15 => c"TrackedProp_InvalidContainer",
        _ => c"Unknown property error",
    }
}

/// The name of an `EVRSettingsError`, as `GetSettingsErrorNameFromEnum`
/// returns it.
pub fn settings_error_name(code: i32) -> &'static CStr {
    match code {
        0 => c"VRSettingsError_None",
        1 => c"VRSettingsError_IPCFailed",
        2 => c"VRSettingsError_WriteFailed",
        3 => c"VRSettingsError_ReadFailed",
        4 => c"VRSettingsError_JsonParseFailed",
        5 => c"VRSettingsError_UnsetSettingHasNoDefault",
        6 => c"VRSettingsError_AccessDenied",
        _ => c"Unknown settings error",
    }
}

/// Handles of property containers.
///
/// The first two follow SteamVR 2.19.7, because a driver might have learned
/// to expect them; the redirect container is in the header.
pub mod container {
    const DEVICE: u64 = 1 << 32;
    const DRIVER: u64 = 2 << 32;

    /// The device that shows another one's image
    /// (`k_ulDisplayRedirectContainer`).
    pub const DISPLAY_REDIRECT: u64 = 0x6_0000_0003;

    /// Where values are filed that belong to no device or driver in
    /// particular.  It's in no header, and no container of properties: the
    /// driver of Windows Mixed Reality headsets (Oasis) says there what it
    /// supports, for the pages of SteamVR's settings.
    pub const COMMON_PATHS: u64 = 0x6_0000_0000;

    /// What a container belongs to.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum Owner {
        /// The device with this OpenVR index.
        Device(u32),
        /// The driver with this number in the list of installed ones.
        Driver(u32),
        /// Whatever device redirects the display.
        DisplayRedirect,
    }

    /// The container of a device.
    pub fn of_device(index: u32) -> u64 {
        DEVICE | u64::from(index)
    }

    /// The container of a driver, which is also the driver's handle.
    pub fn of_driver(number: usize) -> u64 {
        DRIVER | number as u64
    }

    /// Whose container this is; `None` for anything else.
    pub fn owner(handle: u64) -> Option<Owner> {
        let number = handle as u32;
        match handle & !0xFFFF_FFFF {
            DEVICE => Some(Owner::Device(number)),
            DRIVER => Some(Owner::Driver(number)),
            _ if handle == DISPLAY_REDIRECT => Some(Owner::DisplayRedirect),
            _ => None,
        }
    }
}

/// Handles of input components.  They hold the device's id in the registry,
/// which is never given out twice, so an old handle can't reach another
/// device.
pub mod component {
    use openvrx_core::device::DeviceId;

    const TAG: u64 = 0xC << 60;

    /// The handle of a device's component; `None` for more components than
    /// a handle can count.
    pub fn handle(device: DeviceId, index: u32) -> Option<u64> {
        (index < 0xFFFF).then(|| TAG | u64::from(device.0) << 16 | u64::from(index + 1))
    }

    /// The device and the component's index, if this is such a handle.
    pub fn parts(handle: u64) -> Option<(DeviceId, u32)> {
        let index = (handle & 0xFFFF) as u32;
        let ours = handle & 0xFFFF_0000_0000_0000 == TAG && index > 0;
        ours.then(|| (DeviceId((handle >> 16) as u32), index - 1))
    }
}

/// Handles of block queues and of the blocks in them.  A block's handle
/// alone says where it belongs, because values can be filed under it.
pub mod queue {
    const TAG: u64 = 0xB << 60;
    /// Queues a handle can count.
    pub const MOST: u32 = 0xFFFF;
    /// Blocks of one queue a handle can count.
    pub const MOST_BLOCKS: u32 = 0xFFFF_FFFE;

    /// The handle of a queue.
    pub fn handle(number: u32) -> u64 {
        debug_assert!(number <= MOST);
        TAG | u64::from(number) << 32
    }

    /// The handle of one of its blocks.
    pub fn block(queue: u64, index: u32) -> u64 {
        debug_assert!(index <= MOST_BLOCKS);
        queue | (u64::from(index) + 1)
    }

    /// The handle of the queue, and the block's index if it's a block's.
    pub fn parts(handle: u64) -> Option<(u64, Option<u32>)> {
        let ours = handle & 0xFFFF_0000_0000_0000 == TAG;
        ours.then_some((handle & !0xFFFF_FFFF, (handle as u32).checked_sub(1)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use openvrx_core::device::DeviceId;

    #[test]
    fn containers_know_their_owner() {
        use container::{of_device, of_driver, owner, Owner};
        assert_eq!(of_device(0), 0x1_0000_0000);
        assert_eq!(owner(of_device(63)), Some(Owner::Device(63)));
        assert_eq!(owner(of_driver(4)), Some(Owner::Driver(4)));
        assert_eq!(owner(0x6_0000_0003), Some(Owner::DisplayRedirect));
        for wrong in [0, 5, 0x3_0000_0000, 0x6_0000_0001, u64::MAX] {
            assert_eq!(owner(wrong), None, "{wrong:#x}");
        }
    }

    #[test]
    fn component_handles_know_their_device() {
        for (device, index) in [(0, 0), (7, 41), (u32::MAX - 1, 0xFFFE)] {
            let handle = component::handle(DeviceId(device), index).unwrap();
            assert_eq!(component::parts(handle), Some((DeviceId(device), index)));
        }
        assert_eq!(component::handle(DeviceId(1), 0xFFFF), None);
        for wrong in [0, 1, container::of_device(0), component::handle(DeviceId(1), 0).unwrap() - 1, u64::MAX] {
            assert_eq!(component::parts(wrong), None, "{wrong:#x}");
        }
    }

    #[test]
    fn a_blocks_handle_leads_to_its_queue() {
        let (first, last) = (queue::handle(1), queue::handle(queue::MOST));
        assert_eq!(queue::parts(first), Some((first, None)));
        for (of, index) in [(first, 0), (last, 7), (last, queue::MOST_BLOCKS)] {
            assert_eq!(queue::parts(queue::block(of, index)), Some((of, Some(index))));
        }
        let component = component::handle(DeviceId(1), 0).unwrap();
        for wrong in [0, 1, container::of_device(0), container::of_driver(3), component, u64::MAX] {
            assert_eq!(queue::parts(wrong), None, "{wrong:#x}");
        }
    }

    #[test]
    fn drivers_may_send_only_certain_events() {
        for yes in [110, 704, 706, 10000, 19999] {
            assert!(event::may_be_sent_by_drivers(yes), "{yes}");
        }
        for no in [0, 100, 111, 700, 1700, 9999, 20000] {
            assert!(!event::may_be_sent_by_drivers(no), "{no}");
        }
    }

    #[test]
    fn every_section_has_its_event() {
        assert_eq!(event::settings_changed("steamvr"), 857);
        assert_eq!(event::settings_changed("driver_lighthouse"), 858);
        assert_eq!(event::settings_changed("driver_mine"), 872);
        assert_eq!(event::settings_changed("whatever"), 871);
    }
}
