//! On Linux functions of an object return structures like any other function
//! does: these two have more than 16 bytes, so the caller passes the place
//! for them before the object.  The compiler knows that by itself.

use crate::openvr::driver_side::{call, DisplayVtable, Object, Pointer, ServerDeviceVtable};
use crate::openvr::types::{DistortionCoordinates, DriverPose};

/// `ITrackedDeviceServerDriver::GetPose`
pub type GetPose = unsafe extern "system" fn(*mut Object<ServerDeviceVtable>) -> DriverPose;
/// `IVRDisplayComponent::ComputeDistortion`: eye, u, v.
pub type ComputeDistortion = unsafe extern "system" fn(*mut Object<DisplayVtable>, i32, f32, f32) -> DistortionCoordinates;

/// Ask a device for its pose.
///
/// # Safety
/// The object must be alive, and no lock may be held.
pub unsafe fn pose(device: Pointer<ServerDeviceVtable>) -> DriverPose {
    call!(device, get_pose)
}

/// Ask a display where a point of an eye's part of the panel is in the image.
///
/// # Safety
/// The object must be alive, and no lock may be held.
pub unsafe fn distortion(display: Pointer<DisplayVtable>, eye: i32, u: f32, v: f32) -> DistortionCoordinates {
    call!(display, compute_distortion, eye, u, v)
}
