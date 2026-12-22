//! An in-process fake native driver used to validate the ABI transcription.
//!
//! The fake implements the *same* vtable shapes a real SteamVR driver does and
//! drives the same call sequence: factory -> Init(GetGenericInterface ->
//! TrackedDeviceAdded) -> RunFrame -> GetPose.  If the layouts were
//! mistranscribed, these tests fail loudly (usually with a wild pointer), so
//! the ABI is exercised on every CI run without shipping a native test binary.

#![cfg(test)]

use std::sync::atomic::{AtomicU32, Ordering};

use crate::abi::{
    ITrackedDeviceServerDriverVTable, IServerTrackedDeviceProviderVTable, DriverPose,
    VR_INIT_ERROR_NONE,
};

/// Count of frames the fake driver was asked to run.
static FRAMES: AtomicU32 = AtomicU32::new(0);
/// True once the fake provider saw the runtime's context.
static SAW_CONTEXT: AtomicU32 = AtomicU32::new(0);

/// The fake device's current pose, filled in by `get_pose`.
static mut DEVICE_POSE: DriverPose = DriverPose {
    pose_time_offset_seconds: 0.0,
    world_from_driver_pose: [[0.0; 4]; 3],
    pose_is_valid: false,
    device_is_connected: false,
    _padding: [0u8; 64],
};

/// The fake device object (the `this` pointer drivers use).
static mut FAKE_DEVICE: u32 = 0xDEAD_BEEF;

unsafe extern "C" fn host_dtor_deleting(_this: *mut std::os::raw::c_void, _flags: i32) {}
unsafe extern "C" fn host_dtor_complete(_this: *mut std::os::raw::c_void) {}

unsafe extern "C" fn device_activate(_device: *mut std::os::raw::c_void, _object_id: u32) -> i32 {
    VR_INIT_ERROR_NONE
}
unsafe extern "C" fn device_deactivate(_device: *mut std::os::raw::c_void) {}
unsafe extern "C" fn device_enter_standby(_device: *mut std::os::raw::c_void) {}
unsafe extern "C" fn device_get_component(
    _device: *mut std::os::raw::c_void,
    _name: *const std::os::raw::c_char,
) -> *mut std::os::raw::c_void {
    std::ptr::null_mut()
}
unsafe extern "C" fn device_debug_request(
    _device: *mut std::os::raw::c_void,
    _request: *const std::os::raw::c_char,
    _response: *mut std::os::raw::c_char,
    _size: u32,
) {
}
unsafe extern "C" fn device_get_pose(
    _device: *mut std::os::raw::c_void,
    pose: *mut DriverPose,
) -> i32 {
    unsafe {
        *pose = DEVICE_POSE;
    }
    VR_INIT_ERROR_NONE
}

static DEVICE_VTABLE: ITrackedDeviceServerDriverVTable = ITrackedDeviceServerDriverVTable {
    dtor_deleting: host_dtor_deleting,
    dtor_complete: host_dtor_complete,
    activate: device_activate,
    deactivate: device_deactivate,
    enter_standby: device_enter_standby,
    get_component: device_get_component,
    debug_request: device_debug_request,
    get_pose: device_get_pose,
};

unsafe extern "C" fn provider_init(
    _provider: *mut std::os::raw::c_void,
    context: *mut crate::host::ContextObject,
) -> i32 {
    // The driver asks the runtime for the host interface, exactly like a real
    // driver does.
    let version = std::ffi::CString::new("IVRServerDriverHost_001").unwrap();
    let mut error: i32 = 0;
    let host = unsafe {
        ((*(*context).vtable).get_generic_interface)(context, version.as_ptr(), &mut error)
    };
    if host.is_null() || error != VR_INIT_ERROR_NONE {
        return 101;
    }
    SAW_CONTEXT.store(1, Ordering::SeqCst);
    let serial = std::ffi::CString::new("FAKE-0001").unwrap();
    let vtable = &DEVICE_VTABLE as *const ITrackedDeviceServerDriverVTable;
    let device = &raw mut FAKE_DEVICE as *mut std::os::raw::c_void;
    let added = crate::host::call_tracked_device_added(host, serial.as_ptr(), 2, device, vtable);
    if added == 0 {
        return 102;
    }
    VR_INIT_ERROR_NONE
}

unsafe extern "C" fn provider_cleanup(_provider: *mut std::os::raw::c_void) {}

static VERSION_STRING_C: std::sync::OnceLock<Vec<u8>> = std::sync::OnceLock::new();
/// Raw pointers cannot live in a `static` directly; this wrapper says they are
/// only touched from the test thread, which is true.
struct VersionList(std::sync::OnceLock<Vec<*const std::os::raw::c_char>>);
unsafe impl Sync for VersionList {}

static VERSIONS: VersionList = VersionList(std::sync::OnceLock::new());

unsafe extern "C" fn provider_interface_versions(
    _provider: *mut std::os::raw::c_void,
) -> *const *const std::os::raw::c_char {
    // The list lives for the process lifetime, like a real driver's does.
    let version = VERSION_STRING_C.get_or_init(|| {
        let mut bytes = b"IServerTrackedDeviceProvider_004".to_vec();
        bytes.push(0);
        bytes
    });
    let list = VERSIONS.0.get_or_init(|| {
        vec![
            version.as_ptr() as *const std::os::raw::c_char,
            std::ptr::null(),
        ]
    });
    list.as_ptr()
}

unsafe extern "C" fn provider_run_frame(_provider: *mut std::os::raw::c_void) {
    FRAMES.fetch_add(1, Ordering::SeqCst);
    unsafe {
        DEVICE_POSE.world_from_driver_pose[0][3] = 1.0;
        DEVICE_POSE.world_from_driver_pose[1][3] = 2.0;
        DEVICE_POSE.world_from_driver_pose[2][3] = 3.0;
        DEVICE_POSE.pose_is_valid = true;
        DEVICE_POSE.device_is_connected = true;
    }
}
unsafe extern "C" fn provider_should_block_standby(_provider: *mut std::os::raw::c_void) -> u8 {
    0
}
unsafe extern "C" fn provider_enter_standby(_provider: *mut std::os::raw::c_void) {}
unsafe extern "C" fn provider_leave_standby(_provider: *mut std::os::raw::c_void) {}

static PROVIDER_VTABLE: IServerTrackedDeviceProviderVTable = IServerTrackedDeviceProviderVTable {
    dtor_deleting: host_dtor_deleting,
    dtor_complete: host_dtor_complete,
    init: provider_init,
    cleanup: provider_cleanup,
    get_interface_versions: provider_interface_versions,
    run_frame: provider_run_frame,
    should_block_standby_mode: provider_should_block_standby,
    enter_standby: provider_enter_standby,
    leave_standby: provider_leave_standby,
};

/// The fake provider object (the `this` pointer).
static mut FAKE_PROVIDER: u32 = 0xFEED_FACE;

/// Build a provider pointing at the fake vtable.
fn fake_provider() -> crate::abi::IServerTrackedDeviceProvider {
    unsafe {
        crate::abi::IServerTrackedDeviceProvider::from_raw(
            &raw mut FAKE_PROVIDER as *mut std::os::raw::c_void,
            &PROVIDER_VTABLE,
        )
    }
}

#[test]
fn native_driver_abi_round_trip() {
    let host: &'static crate::host::NativeDriverHost =
        Box::leak(Box::new(crate::host::NativeDriverHost::new()));
    let mut context = Box::new(host.context_object());

    let mut provider = fake_provider();
    assert_eq!(provider.init(context.as_mut()), VR_INIT_ERROR_NONE);
    assert_eq!(SAW_CONTEXT.load(Ordering::SeqCst), 1);

    // The driver registered a device through the host.
    let devices = host.devices();
    assert_eq!(devices.len(), 1);
    let registered = devices[0].clone();
    assert_eq!(registered.serial, "FAKE-0001");
    assert_eq!(registered.device_class, 2);

    // Running frames updates the pose, and the host can poll it.
    provider.run_frame();
    assert_eq!(FRAMES.load(Ordering::SeqCst), 1);
    let mut device = crate::host::activate_device(&registered, 0).expect("activate");
    let pose = device.get_pose();
    assert!(pose.device_is_connected);
    assert!(pose.pose_is_valid);
    assert_eq!(pose.world_from_driver_pose[0][3], 1.0);
    assert_eq!(pose.world_from_driver_pose[1][3], 2.0);
    assert_eq!(pose.world_from_driver_pose[2][3], 3.0);
    device.deactivate();
    provider.cleanup();
}

#[test]
fn unsupported_interfaces_are_refused_explicitly() {
    let host: &'static crate::host::NativeDriverHost =
        Box::leak(Box::new(crate::host::NativeDriverHost::new()));
    let context = Box::new(host.context_object());
    // Drive the context's vtable directly: the version we do not serve.
    let version = std::ffi::CString::new("IVRProperties_001").unwrap();
    let mut error: i32 = 0;
    let handle = unsafe {
        ((*(*context).vtable).get_generic_interface)(
            context.as_ref() as *const _ as *mut _,
            version.as_ptr(),
            &mut error,
        )
    };
    assert!(handle.is_null(), "refused interface returned a handle");
    assert_ne!(error, VR_INIT_ERROR_NONE);
    assert_eq!(
        host.refused_interfaces(),
        vec!["IVRProperties_001".to_string()]
    );
}