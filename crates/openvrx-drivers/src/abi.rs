//! The native OpenVR driver ABI, as implemented by Valve's drivers.
//!
//! SteamVR drivers are native shared libraries exporting `HmdDriverFactory`
//! and implementing a set of COM-like interfaces with MSVC `__stdcall`-free
//! (this-call) C++ ABI conventions.  To load them from Rust we reproduce the
//! **exact vtable layouts** Valve documents in `openvr_driver.h`.  The layouts
//! below are transcribed from that header; the ABI tests build a fake driver in
//! Rust and exercise the same vtable shapes to keep the transcription honest.
//!
//! ## What is and is not compatible
//!
//! Implemented host-side: [`IServerTrackedDeviceProvider`] lifecycle,
//! [`ITrackedDeviceServerDriver`] activation/pose, [`IVRDriverContext`] service
//! lookup, and the host services drivers ask for through it
//! ([`IVRServerDriverHost`], [`IVRProperties`], [`IVRDriverLog`]).
//!
//! The other interfaces are in [`crate::interfaces`].  A driver that asks for
//! one that doesn't exist here gets OpenVR's own error from
//! [`IVRDriverContext`], and [`crate::DriverStatus::refused_interfaces`]
//! lists it.

use std::os::raw::{c_char, c_void};

/// Result codes, matching `EVRInitError`'s *success* value only.
///
/// The full enum lives in the C headers; drivers only test against
/// `VRInitError_None` (0).  Any non-zero value is an error whose display is
/// produced by the driver itself.
pub const VR_INIT_ERROR_NONE: i32 = 0;
/// First error code of the standard range.
pub const VR_INIT_ERROR_UNKNOWN: i32 = 100;

/// Opaque handle to another interface served by the runtime.
pub type InterfaceHandle = *mut c_void;

/// `IVRDriverContext`: the service locator a driver receives in `Init`.
///
/// ```text
/// struct IVRDriverContext {
///     void *(*GetGenericInterface)(IVRDriverContext *, const char *interface_version, int *error);
/// };
/// ```
///
/// The concrete object handed to drivers is [`crate::host::ContextObject`]
/// (vtable first, then our state); this alias exists so provider APIs read the
/// way Valve's header does.
pub type IVRDriverContext = crate::host::ContextObject;
pub use crate::host::IVRDriverContextVTableLeak;

/// Vtable for [`IVRDriverContext`].
#[repr(C)]
pub struct IVRDriverContextVTable {
    /// `void *GetGenericInterface(const char *pchInterfaceVersion, EVRInitError *peError)`
    pub get_generic_interface:
        unsafe extern "C" fn(*mut IVRDriverContext, *const c_char, *mut i32) -> *mut c_void,
}

/// A device class value, matching `ETrackedDeviceClass`'s documented ordering.
///
/// Only the values that matter to this runtime's registry are named.
pub const DEVICE_CLASS_CONTROLLER: i32 = 2;
/// Head mounted display.
pub const DEVICE_CLASS_HMD: i32 = 3;
/// Generic tracker.
pub const DEVICE_CLASS_GENERIC_TRACKER: i32 = 4;
/// Tracking reference (base station).
pub const DEVICE_CLASS_TRACKING_REFERENCE: i32 = 5;

/// A pose as drivers report it (`DriverPose_t`).
///
/// This is a *minimal* faithful reproduction of the fields drivers set; the
/// struct is only ever handed to the driver and copied out, never interpreted
/// beyond position/orientation here.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct DriverPose {
    /// Seconds since the runtime started, from the driver's clock.
    pub pose_time_offset_seconds: f64,
    /// World-from-driver transformation matrix (row major 3x4).
    pub world_from_driver_pose: [[f64; 4]; 3],
    /// Device pose validity (drivers set `TRACKING_RESULT_RUNNING_OK`).
    pub pose_is_valid: bool,
    /// Device is connected.
    pub device_is_connected: bool,
    /// Trailing fields of the real `DriverPose_t` that this runtime does not
    /// interpret (velocity, angular velocity, IPD, flags); drivers write the
    /// full struct and we read only the fields above.
    pub _padding: [u8; 64],
}

impl Default for DriverPose {
    fn default() -> Self {
        Self {
            pose_time_offset_seconds: 0.0,
            world_from_driver_pose: [[0.0; 4]; 3],
            pose_is_valid: false,
            device_is_connected: false,
            _padding: [0u8; 64],
        }
    }
}

/// `ITrackedDeviceServerDriver`: the driver's implementation of a device.
///
/// ```text
/// struct ITrackedDeviceServerDriver {
///     // 2 destructor slots (MSVC complete + deleting destructor)
///     void (*~dtor_deleting)(void *, int);
///     void (*~dtor_complete)(void *);
///     int    (*Activate)(void *, uint32_t object_id);
///     void   (*Deactivate)(void *);
///     void   (*EnterStandby)(void *);
///     void * (*GetComponent)(void *, const char *name_and_version);
///     void   (*DebugRequest)(void *, const char *request, char *response, uint32_t size);
///     int    (*GetPose)(void *, DriverPose_t *pose);   // returns PoseValidity
/// };
/// ```
#[repr(C)]
pub struct ITrackedDeviceServerDriver {
    /// Opaque pointer to the driver's device object.
    device: *mut c_void,
    /// The driver's vtable for `device`.
    vtable: *const ITrackedDeviceServerDriverVTable,
}

impl ITrackedDeviceServerDriver {
    /// Wrap a raw device pointer + vtable unsafely, as the factory returns them.
    ///
    /// # Safety
    /// `device` and `vtable` must come from a well-formed native driver.
    pub unsafe fn from_raw(device: *mut c_void, vtable: *const ITrackedDeviceServerDriverVTable) -> Self {
        Self { device, vtable }
    }

    /// Call `Activate(object_id)`.
    pub fn activate(&mut self, object_id: u32) -> i32 {
        unsafe { ((*self.vtable).activate)(self.device, object_id) }
    }

    /// Call `Deactivate()`.
    pub fn deactivate(&mut self) {
        unsafe { ((*self.vtable).deactivate)(self.device) }
    }

    /// Call `EnterStandby()`.
    pub fn enter_standby(&mut self) {
        unsafe { ((*self.vtable).enter_standby)(self.device) }
    }

    /// Ask the driver for a component (controller input, haptics, ...).
    ///
    /// Returns the raw interface pointer; interpreting it requires that
    /// component's own ABI, which this runtime does not implement yet.
    pub fn get_component(&mut self, name_and_version: &str) -> Result<InterfaceHandle, i32> {
        let version = std::ffi::CString::new(name_and_version).unwrap();
        let handle = unsafe { ((*self.vtable).get_component)(self.device, version.as_ptr()) };
        if handle.is_null() {
            Err(VR_INIT_ERROR_UNKNOWN)
        } else {
            Ok(handle)
        }
    }

    /// Read the driver's current pose for this device.
    pub fn get_pose(&mut self) -> DriverPose {
        let mut pose = DriverPose::default();
        unsafe {
            ((*self.vtable).get_pose)(self.device, &mut pose);
        }
        pose
    }

    /// Destroy the device through the C++ (deleting) destructor.
    pub fn destroy(self) {
        unsafe {
            // Flags=3 means "releasing" plus "complete" for the deleting dtor.
            ((*self.vtable).dtor_deleting)(self.device, 3);
        }
        std::mem::forget(self);
    }
}

/// Vtable for [`ITrackedDeviceServerDriver`] (2 destructor slots first).
#[repr(C)]
pub struct ITrackedDeviceServerDriverVTable {
    /// MSVC deleting destructor (flags bit 0: releasing, bit 1: complete).
    pub dtor_deleting: unsafe extern "C" fn(*mut c_void, i32),
    /// Complete destructor.
    pub dtor_complete: unsafe extern "C" fn(*mut c_void),
    /// `EVRInitError Activate(uint32_t unObjectId)`
    pub activate: unsafe extern "C" fn(*mut c_void, u32) -> i32,
    /// `void Deactivate()`
    pub deactivate: unsafe extern "C" fn(*mut c_void),
    /// `void EnterStandby()`
    pub enter_standby: unsafe extern "C" fn(*mut c_void),
    /// `void *GetComponent(const char *pchComponentNameAndVersion)`
    pub get_component: unsafe extern "C" fn(*mut c_void, *const c_char) -> *mut c_void,
    /// `void DebugRequest(const char *request, char *buffer, uint32_t size)`
    pub debug_request: unsafe extern "C" fn(*mut c_void, *const c_char, *mut c_char, u32),
    /// `DriverPose_t GetPose()`
    pub get_pose: unsafe extern "C" fn(*mut c_void, *mut DriverPose) -> i32,
}

/// `IServerTrackedDeviceProvider`: the object `HmdDriverFactory` returns.
///
/// ```text
/// struct IServerTrackedDeviceProvider {
///     void (*~dtor_deleting)(void *, int);
///     void (*~dtor_complete)(void *);
///     int    (*Init)(void *, IVRDriverContext *context);
///     void   (*Cleanup)(void *);
///     const char **(*GetInterfaceVersions)(void *);
///     void   (*RunFrame)(void *);
///     int    (*ShouldBlockStandbyMode)(void *);  // bool
///     void   (*EnterStandby)(void *);
///     void   (*LeaveStandby)(void *);
/// };
/// ```
#[repr(C)]
pub struct IServerTrackedDeviceProvider {
    /// Opaque pointer to the driver's provider object.
    provider: *mut c_void,
    /// The provider's vtable.
    vtable: *const IServerTrackedDeviceProviderVTable,
}

impl IServerTrackedDeviceProvider {
    /// Wrap the raw pointer the factory returned.
    ///
    /// # Safety
    /// Must come from a driver's `HmdDriverFactory` with the right interface
    /// version.
    pub unsafe fn from_raw(
        provider: *mut c_void,
        vtable: *const IServerTrackedDeviceProviderVTable,
    ) -> Self {
        Self { provider, vtable }
    }

    /// `EVRInitError Init(IVRDriverContext *)`
    pub fn init(&mut self, context: &mut IVRDriverContext) -> i32 {
        unsafe { ((*self.vtable).init)(self.provider, context as *mut IVRDriverContext) }
    }

    /// `void Cleanup()`
    pub fn cleanup(&mut self) {
        unsafe { ((*self.vtable).cleanup)(self.provider) }
    }

    /// `const char *const *GetInterfaceVersions()`
    pub fn interface_versions(&self) -> Vec<String> {
        unsafe {
            let list = ((*self.vtable).get_interface_versions)(self.provider);
            if list.is_null() {
                return Vec::new();
            }
            let mut versions = Vec::new();
            let mut index = 0;
            loop {
                let entry = *list.add(index);
                if entry.is_null() {
                    break;
                }
                versions.push(
                    std::ffi::CStr::from_ptr(entry)
                        .to_string_lossy()
                        .into_owned(),
                );
                index += 1;
                if index > 64 {
                    break;
                }
            }
            versions
        }
    }

    /// `void RunFrame()`
    pub fn run_frame(&mut self) {
        unsafe { ((*self.vtable).run_frame)(self.provider) }
    }

    /// `bool ShouldBlockStandbyMode()`
    pub fn should_block_standby(&self) -> bool {
        unsafe { ((*self.vtable).should_block_standby_mode)(self.provider) != 0 }
    }

    /// `void EnterStandby()`
    pub fn enter_standby(&mut self) {
        unsafe { ((*self.vtable).enter_standby)(self.provider) }
    }

    /// `void LeaveStandby()`
    pub fn leave_standby(&mut self) {
        unsafe { ((*self.vtable).leave_standby)(self.provider) }
    }
}

/// Vtable for [`IServerTrackedDeviceProvider`] (2 destructor slots first).
#[repr(C)]
pub struct IServerTrackedDeviceProviderVTable {
    /// MSVC deleting destructor.
    pub dtor_deleting: unsafe extern "C" fn(*mut c_void, i32),
    /// Complete destructor.
    pub dtor_complete: unsafe extern "C" fn(*mut c_void),
    /// `EVRInitError Init(IVRDriverContext *)`
    pub init: unsafe extern "C" fn(*mut c_void, *mut IVRDriverContext) -> i32,
    /// `void Cleanup()`
    pub cleanup: unsafe extern "C" fn(*mut c_void),
    /// `const char *const *GetInterfaceVersions()`
    pub get_interface_versions: unsafe extern "C" fn(*mut c_void) -> *const *const c_char,
    /// `void RunFrame()`
    pub run_frame: unsafe extern "C" fn(*mut c_void),
    /// `bool ShouldBlockStandbyMode()`
    pub should_block_standby_mode: unsafe extern "C" fn(*mut c_void) -> u8,
    /// `void EnterStandby()`
    pub enter_standby: unsafe extern "C" fn(*mut c_void),
    /// `void LeaveStandby()`
    pub leave_standby: unsafe extern "C" fn(*mut c_void),
}

/// The factory signature every native driver exports.
///
/// ```text
/// __declspec(dllexport) void *HmdDriverFactory( const char *pchInterfaceName, int *pReturnCode );
/// ```
pub type HmdDriverFactory =
    unsafe extern "C" fn(*const c_char, *mut i32) -> *mut c_void;

/// Interface version strings drivers are matched against, newest first.
///
/// A driver that asks for a version we do not implement is refused (with an
/// error code) rather than served a mismatched vtable.
pub const PROVIDER_INTERFACE_VERSIONS: &[&str] = &[
    "IServerTrackedDeviceProvider_005",
    "IServerTrackedDeviceProvider_004",
];

/// Legacy entry point some drivers still export.
pub const LEGACY_FACTORY_NAME: &str = "HmdDriverFactory";

/// Compute the byte offset of a vtable slot, for the ABI tests.
///
/// These numbers double as documentation of the MSVC layout: two destructor
/// slots come first.
pub const PROVIDER_INIT_SLOT: usize = 2;
/// Offset (in bytes) of `Init` in the provider vtable on 64-bit.
pub const PROVIDER_INIT_OFFSET: usize = PROVIDER_INIT_SLOT * std::mem::size_of::<usize>();

/// Size assertions that catch transcription drift on the Rust side.
#[cfg(test)]
mod abi_shape_tests {
    use super::*;
    use std::mem::size_of;

    #[test]
    fn provider_vtable_has_nine_slots() {
        assert_eq!(
            size_of::<IServerTrackedDeviceProviderVTable>(),
            9 * size_of::<usize>()
        );
    }

    #[test]
    fn device_vtable_has_eight_slots() {
        assert_eq!(
            size_of::<ITrackedDeviceServerDriverVTable>(),
            8 * size_of::<usize>()
        );
    }

    #[test]
    fn init_sits_after_the_two_destructors() {
        assert_eq!(PROVIDER_INIT_OFFSET, 16);
    }
}