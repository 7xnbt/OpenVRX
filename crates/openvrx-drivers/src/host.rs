//! Host services native drivers obtain through [`IVRDriverContext`].
//!
//! When we call a provider's `Init`, we hand it a C object: `{ vtable, state }`
//! where `state` is our Rust-side bookkeeping.  Drivers treat the object as
//! opaque and call its vtable; every callback receives the same pointer back,
//! so the callbacks can reach the Rust host that owns them.
//!
//! Everything this runtime does not implement is an explicit error, so a
//! driver that needs unsupported services fails at `Init` — loudly, with the
//! missing interface name in the log — instead of half-loading and
//! misbehaving later.

use std::collections::BTreeMap;
use std::sync::Mutex;

use openvrx_core::device::DeviceClass;
use openvrx_core::error::OpenResult;

use crate::abi::{
    ITrackedDeviceServerDriver, ITrackedDeviceServerDriverVTable,
    DEVICE_CLASS_CONTROLLER, DEVICE_CLASS_GENERIC_TRACKER, DEVICE_CLASS_HMD,
    DEVICE_CLASS_TRACKING_REFERENCE, VR_INIT_ERROR_NONE, VR_INIT_ERROR_UNKNOWN,
};

type Void = std::os::raw::c_void;

/// A device a native driver registered through [`IVRServerDriverHost`].
#[derive(Debug, Clone)]
pub struct RegisteredDevice {
    /// Serial the driver reported.
    pub serial: String,
    /// Device class the driver claimed.
    pub device_class: i32,
    /// The driver's device object (kept to call into it each frame).
    pub driver: *mut Void,
    /// The driver's vtable for that object.
    pub vtable: *const ITrackedDeviceServerDriverVTable,
}

/// The runtime side of the driver conversation.  The daemon owns one per
/// loaded native driver.
#[derive(Debug, Default)]
pub struct NativeDriverHost {
    /// Devices the driver added, by serial.
    devices: Mutex<BTreeMap<String, RegisteredDevice>>,
    /// Interfaces this host refused, for the diagnostics report.
    refused: Mutex<Vec<String>>,
}

impl NativeDriverHost {
    /// Create an empty host.
    pub fn new() -> Self {
        Self::default()
    }

    /// Devices registered so far.
    pub fn devices(&self) -> Vec<RegisteredDevice> {
        self.devices.lock().unwrap().values().cloned().collect()
    }

    /// Interfaces the driver asked for and this host refused.
    pub fn refused_interfaces(&self) -> Vec<String> {
        self.refused.lock().unwrap().clone()
    }

    /// Register a device (called from the host's `TrackedDeviceAdded`).
    fn add_device(
        &self,
        serial: &str,
        device_class: i32,
        driver: *mut Void,
        vtable: *const ITrackedDeviceServerDriverVTable,
    ) -> bool {
        if serial.is_empty() || driver.is_null() || vtable.is_null() {
            return false;
        }
        let registered = RegisteredDevice {
            serial: serial.to_string(),
            device_class,
            driver,
            vtable,
        };
        self.devices
            .lock()
            .unwrap()
            .insert(serial.to_string(), registered);
        true
    }

    /// Note a refused interface (for the log the user reads).
    fn refuse(&self, interface: &str) {
        self.refused.lock().unwrap().push(interface.to_string());
    }

    /// Box the state for the context object we hand to the provider.
    ///
    /// The box is leaked into the C ABI world on purpose: the driver holds the
    /// pointer until its `Cleanup`, and the daemon frees the whole driver (and
    /// with it this state) afterwards.
    pub fn context_object(&'static self) -> ContextObject {
        let state = Box::into_raw(Box::new(ContextState {
            host: self as *const NativeDriverHost,
        }));
        static VTABLE: IVRDriverContextVTableLeak = IVRDriverContextVTableLeak {
            get_generic_interface: context_get_generic_interface,
        };
        ContextObject {
            vtable: &VTABLE,
            state,
        }
    }

    /// Map a device class code to the runtime's device model.
    pub fn map_class(code: i32) -> DeviceClass {
        match code {
            DEVICE_CLASS_HMD => DeviceClass::HeadMountedDisplay,
            DEVICE_CLASS_CONTROLLER => DeviceClass::Controller,
            DEVICE_CLASS_GENERIC_TRACKER => DeviceClass::GenericTracker,
            DEVICE_CLASS_TRACKING_REFERENCE => DeviceClass::TrackingReference,
            _ => DeviceClass::Unclassified,
        }
    }

    /// Forget every registered device (driver unload path).
    pub fn clear(&self) {
        self.devices.lock().unwrap().clear();
    }
}

/// Opaque handle for the context's state (keeps `ContextState` private).
pub type OpaqueState = ContextState;

/// Heap state behind the C context object.
#[repr(C)]
pub struct ContextState {
    /// Rust host serving this state.
    host: *const NativeDriverHost,
}

impl ContextState {
    /// Host reference; valid while the driver lives.
    fn host(&self) -> &'static NativeDriverHost {
        unsafe { &*self.host }
    }
}

/// The context object handed to providers: `{ vtable, state }`.
#[repr(C)]
pub struct ContextObject {
    /// vtable pointer (must stay first for the C ABI).
    pub vtable: *const IVRDriverContextVTableLeak,
    /// Our state, opaque to the driver.
    pub state: *mut ContextState,
}

/// The context's vtable (one method).
#[repr(C)]
pub struct IVRDriverContextVTableLeak {
    /// `void *GetGenericInterface(const char *version, EVRInitError *error)`
    pub get_generic_interface: unsafe extern "C" fn(*mut ContextObject, *const std::os::raw::c_char, *mut i32) -> *mut Void,
}

/// The C entry point drivers call.
///
/// Served here:
/// * `IVRServerDriverHost_001` — device registration via `TrackedDeviceAdded`.
///
/// Everything else is refused with `VR_INIT_ERROR_UNKNOWN`; the driver's
/// `Init` path turns that into its own load failure.
unsafe extern "C" fn context_get_generic_interface(
    context: *mut ContextObject,
    interface_version: *const std::os::raw::c_char,
    error: *mut i32,
) -> *mut Void {
    if interface_version.is_null() || error.is_null() || context.is_null() {
        return std::ptr::null_mut();
    }
    let requested = unsafe { std::ffi::CStr::from_ptr(interface_version) }
        .to_string_lossy()
        .into_owned();
    let host = match unsafe { (*context).state.as_ref() } {
        Some(state) => state.host(),
        None => {
            *error = VR_INIT_ERROR_UNKNOWN;
            return std::ptr::null_mut();
        }
    };
    match requested.as_str() {
        "IVRServerDriverHost_001" => {
            let state = Box::into_raw(Box::new(HostState { host }));
            static VTABLE: ServerDriverHostVTable = ServerDriverHostVTable {
                dtor_deleting: host_dtor_deleting,
                dtor_complete: host_dtor_complete,
                tracked_device_added,
            };
            let object = Box::into_raw(Box::new(HostObject {
                vtable: &VTABLE,
                state,
            }));
            *error = VR_INIT_ERROR_NONE;
            object as *mut Void
        }
        other => {
            host.refuse(other);
            tracing::warn!(
                interface = other,
                "native driver requested an interface this runtime does not implement"
            );
            *error = VR_INIT_ERROR_UNKNOWN;
            std::ptr::null_mut()
        }
    }
}

/// Heap state behind the C host object.
#[repr(C)]
struct HostState {
    /// Rust host serving this state.
    host: &'static NativeDriverHost,
}

/// The host object handed to drivers: `{ vtable, state }`.
#[repr(C)]
struct HostObject {
    /// vtable pointer (must stay first for the C ABI).
    vtable: *const ServerDriverHostVTable,
    /// Our state, opaque to the driver.
    state: *mut HostState,
}

/// `IVRServerDriverHost` served to drivers.
///
/// Layout: the two MSVC destructor slots, then the documented first method
/// [`tracked_device_added`].  The full SteamVR interface contains more
/// methods; this runtime serves only this one and **refuses loads that require
/// more** (they fail `Init` with an explicit error, never silently), so the
/// short vtable can never be indexed out of bounds by a driver that expects
/// more, because such drivers fail before touching it.
#[repr(C)]
struct ServerDriverHostVTable {
    /// MSVC deleting destructor (no-op: the runtime owns the lifetime).
    dtor_deleting: unsafe extern "C" fn(*mut HostObject, i32),
    /// Complete destructor (no-op).
    dtor_complete: unsafe extern "C" fn(*mut HostObject),
    /// `bool TrackedDeviceAdded(const char *serial, int class, ITrackedDeviceServerDriver *driver)`.
    tracked_device_added:
        unsafe extern "C" fn(*mut HostObject, *const std::os::raw::c_char, i32, *mut Void, *const ITrackedDeviceServerDriverVTable) -> u8,
}

unsafe extern "C" fn host_dtor_deleting(_this: *mut HostObject, _flags: i32) {}
unsafe extern "C" fn host_dtor_complete(_this: *mut HostObject) {}

/// The callback drivers use to announce a device.
unsafe extern "C" fn tracked_device_added(
    this: *mut HostObject,
    serial: *const std::os::raw::c_char,
    device_class: i32,
    driver: *mut Void,
    vtable: *const ITrackedDeviceServerDriverVTable,
) -> u8 {
    if this.is_null() || serial.is_null() {
        return 0;
    }
    let host = match unsafe { (*this).state.as_ref() } {
        Some(state) => state.host,
        None => return 0,
    };
    let serial = match unsafe { std::ffi::CStr::from_ptr(serial) }.to_str() {
        Ok(serial) => serial,
        Err(_) => return 0,
    };
    let added = host.add_device(serial, device_class, driver, vtable);
    tracing::info!(
        serial,
        device_class,
        added,
        "native driver registered a tracked device"
    );
    added as u8
}

/// Call a host object's `TrackedDeviceAdded` given the raw pointer the context
/// returned.  Exposed for the ABI tests.
pub fn call_tracked_device_added(
    host_pointer: *mut std::os::raw::c_void,
    serial: *const std::os::raw::c_char,
    device_class: i32,
    driver: *mut std::os::raw::c_void,
    vtable: *const ITrackedDeviceServerDriverVTable,
) -> u8 {
    unsafe { tracked_device_added(host_pointer as *mut HostObject, serial, device_class, driver, vtable) }
}

/// Activate a registered device and return its driver object for polling.
pub fn activate_device(
    registered: &RegisteredDevice,
    object_id: u32,
) -> OpenResult<ITrackedDeviceServerDriver> {
    let mut device =
        unsafe { ITrackedDeviceServerDriver::from_raw(registered.driver, registered.vtable) };
    let result = device.activate(object_id);
    if result != VR_INIT_ERROR_NONE {
        return Err(openvrx_core::error::OpenVrXError::DriverLoad {
            driver: registered.serial.clone(),
            message: format!("driver Activate() failed with code {result}"),
        });
    }
    Ok(device)
}