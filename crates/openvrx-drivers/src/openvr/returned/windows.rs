//! On Windows the place for the structure is the argument after the object,
//! whatever its size, and the function returns that place.

use crate::openvr::driver_side::{call, DisplayVtable, Object, Pointer, ServerDeviceVtable};
use crate::openvr::types::{DistortionCoordinates, DriverPose};

/// `ITrackedDeviceServerDriver::GetPose`
pub type GetPose = unsafe extern "system" fn(*mut Object<ServerDeviceVtable>, *mut DriverPose) -> *mut DriverPose;
/// `IVRDisplayComponent::ComputeDistortion`: eye, u, v.
pub type ComputeDistortion =
    unsafe extern "system" fn(*mut Object<DisplayVtable>, *mut DistortionCoordinates, i32, f32, f32) -> *mut DistortionCoordinates;

/// Ask a device for its pose.
///
/// # Safety
/// The object must be alive, and no lock may be held.
pub unsafe fn pose(device: Pointer<ServerDeviceVtable>) -> DriverPose {
    let mut pose = DriverPose::default();
    call!(device, get_pose, &mut pose);
    pose
}

/// Ask a display where a point of an eye's part of the panel is in the image.
///
/// # Safety
/// The object must be alive, and no lock may be held.
pub unsafe fn distortion(display: Pointer<DisplayVtable>, eye: i32, u: f32, v: f32) -> DistortionCoordinates {
    let mut point = DistortionCoordinates::default();
    call!(display, compute_distortion, &mut point, eye, u, v);
    point
}
