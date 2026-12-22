//! `IVRDriverInput`, in three versions: buttons, axes, hands, vibration.

use std::ffi::{c_char, c_void};
use std::sync::Arc;

use glam::{Quat, Vec3};
use openvrx_core::components::{BoneTransform, Component, ComponentKind, BONE_COUNT};
use openvrx_core::registry::DeviceEntry;
use openvrx_core::time::Timestamp;

use super::{serve, text, Call};
use crate::openvr::host_side::{DriverInput003Vtable, DriverInput004Vtable, This};
use crate::openvr::numbers::{component, container, input_error};
use crate::openvr::types::Matrix34;
use crate::openvr::{self, EyeGaze};
use crate::pose::{from_matrix, moment};

pub(super) static TABLE_003: DriverInput003Vtable = base::<3>();
pub(super) static TABLE_004: DriverInput004Vtable = extended::<4>();
pub(super) static TABLE_005: DriverInput004Vtable = extended::<5>();

const fn base<const VERSION: u32>() -> DriverInput003Vtable {
    DriverInput003Vtable {
        create_boolean_component: create_boolean::<VERSION>,
        update_boolean_component: update_boolean::<VERSION>,
        create_scalar_component: create_scalar::<VERSION>,
        update_scalar_component: update_scalar::<VERSION>,
        create_haptic_component: create_haptic::<VERSION>,
        create_skeleton_component: create_skeleton::<VERSION>,
        update_skeleton_component: update_skeleton::<VERSION>,
    }
}

const fn extended<const VERSION: u32>() -> DriverInput004Vtable {
    DriverInput004Vtable {
        base: base::<VERSION>(),
        create_pose_component: create_pose::<VERSION>,
        update_pose_component: update_pose::<VERSION>,
        create_eye_tracking_component: create_eye_tracking::<VERSION>,
        update_eye_tracking_component: update_eye_tracking::<VERSION>,
    }
}

/// `EVRScalarUnits::VRScalarUnits_NormalizedTwoSided`: from -1 to 1.
const TWO_SIDED: i32 = 1;
/// `EVRSkeletalMotionRange`: the hand around the controller.
const WITH_CONTROLLER: i32 = 0;
/// `EVRSkeletalMotionRange`: the hand as if there was no controller.
const WITHOUT_CONTROLLER: i32 = 1;

/// A function's name with its version, which keeps the versions apart; see
/// [`serve`].
macro_rules! name {
    ($version:ident, $function:literal) => {
        match $version {
            3 => concat!("IVRDriverInput_003::", $function),
            4 => concat!("IVRDriverInput_004::", $function),
            _ => concat!("IVRDriverInput_005::", $function),
        }
    };
}

/// Make a component of a device, or find the one a driver made before under
/// this name.  `again` says whether that's allowed.
///
/// # Safety
/// `path` must be a text or null, `handle` a place or null.
unsafe fn create(call: &Call, owner: u64, path: *const c_char, handle: *mut u64, kind: ComponentKind, again: bool) -> i32 {
    if handle.is_null() {
        return input_error::INVALID_PARAM;
    }
    handle.write(0);
    let path = text(path).unwrap_or_default();
    let device = match container::owner(owner) {
        Some(container::Owner::Device(index)) => call.driver.run().and_then(|run| run.context.registry().get_by_index(index)),
        _ => None,
    };
    let Some(device) = device else {
        call.complain(|| format!("`{path}` is for a device that doesn't exist"));
        return input_error::INVALID_PARAM;
    };
    if !path.starts_with('/') {
        call.complain(|| format!("`{path}` isn't the name of an input or output; those begin with a slash"));
        return input_error::INVALID_PARAM;
    }
    if !again && device.components().find(&path).is_some() {
        return input_error::PERMISSION_DENIED;
    }
    let (index, component) = device.components().create(&path, kind);
    if component.kind != kind {
        call.complain(|| format!("`{path}` exists already, and is something else"));
        return input_error::WRONG_TYPE;
    }
    let Some(number) = component::handle(device.id(), index) else {
        return input_error::MAX_CAPACITY_REACHED;
    };
    handle.write(number);
    input_error::NONE
}

/// The component behind a handle, if it's of the right kind.
struct Found {
    device: Arc<DeviceEntry>,
    index: u32,
    component: Arc<Component>,
    /// When the news about it was true.
    at: Timestamp,
}

fn find(call: &Call, handle: u64, offset: f64, fits: impl Fn(ComponentKind) -> bool) -> Result<Found, i32> {
    let found = component::parts(handle).and_then(|(id, index)| {
        let run = call.driver.run()?;
        let device = run.context.registry().get(id)?;
        let component = device.components().get(index)?;
        Some(Found { device, index, component, at: moment(run.context.now(), offset) })
    });
    let Some(found) = found else {
        call.complain(|| format!("there is no component {handle:#x}"));
        return Err(input_error::INVALID_HANDLE);
    };
    if !fits(found.component.kind) {
        call.complain(|| format!("`{}` is something else", found.component.path));
        return Err(input_error::WRONG_TYPE);
    }
    Ok(found)
}

impl Found {
    /// Set the value.  Most drivers send all of them all the time, so only
    /// what is new goes on to applications.
    fn set(&self, value: f32) -> i32 {
        if !self.component.is_active() || self.component.value() != value {
            self.device.set_component(self.index, value, self.at);
        }
        input_error::NONE
    }
}

/// Turn what a closure with `?` returns into the answer.
fn answer(result: Result<i32, i32>) -> i32 {
    result.unwrap_or_else(|error| error)
}

// SAFETY, for all functions below: drivers pass texts or null for names,
// places or null for handles, and as many bones as they say.

unsafe extern "system" fn create_boolean<const VERSION: u32>(this: This, owner: u64, path: *const c_char, handle: *mut u64) -> i32 {
    serve(this, name!(VERSION, "CreateBooleanComponent"), input_error::INVALID_HANDLE, |call| {
        create(call, owner, path, handle, ComponentKind::Boolean, true)
    })
}

unsafe extern "system" fn update_boolean<const VERSION: u32>(this: This, handle: u64, value: u8, offset: f64) -> i32 {
    serve(this, name!(VERSION, "UpdateBooleanComponent"), input_error::INVALID_HANDLE, |call| {
        let found = find(call, handle, offset, |kind| kind == ComponentKind::Boolean);
        answer(found.map(|found| found.set(f32::from(u8::from(value != 0)))))
    })
}

unsafe extern "system" fn create_scalar<const VERSION: u32>(
    this: This,
    owner: u64,
    path: *const c_char,
    handle: *mut u64,
    _scalar_type: i32,
    units: i32,
) -> i32 {
    // The type says only that the value doesn't add up; there is no other.
    let kind = if units == TWO_SIDED { ComponentKind::ScalarTwoSided } else { ComponentKind::ScalarOneSided };
    serve(this, name!(VERSION, "CreateScalarComponent"), input_error::INVALID_HANDLE, |call| create(call, owner, path, handle, kind, true))
}

unsafe extern "system" fn update_scalar<const VERSION: u32>(this: This, handle: u64, value: f32, offset: f64) -> i32 {
    serve(this, name!(VERSION, "UpdateScalarComponent"), input_error::INVALID_HANDLE, |call| {
        let found = find(call, handle, offset, |kind| matches!(kind, ComponentKind::ScalarOneSided | ComponentKind::ScalarTwoSided));
        answer(found.and_then(|found| {
            if !value.is_finite() {
                call.complain(|| format!("`{}` isn't a number; it's ignored", found.component.path));
                return Err(input_error::INVALID_PARAM);
            }
            // The axes of a thumbstick go through its dead zone together.
            if call.shared.sticks.update(&found.device, found.index, &found.component.path, value, found.at) {
                return Ok(input_error::NONE);
            }
            Ok(found.set(value))
        }))
    })
}

unsafe extern "system" fn create_haptic<const VERSION: u32>(this: This, owner: u64, path: *const c_char, handle: *mut u64) -> i32 {
    serve(this, name!(VERSION, "CreateHapticComponent"), input_error::INVALID_HANDLE, |call| {
        create(call, owner, path, handle, ComponentKind::Haptic, true)
    })
}

#[allow(clippy::too_many_arguments)]
unsafe extern "system" fn create_skeleton<const VERSION: u32>(
    this: This,
    owner: u64,
    path: *const c_char,
    _skeleton: *const c_char,
    _base_pose: *const c_char,
    _level: i32,
    grip_limit: *const openvr::BoneTransform,
    grip_limit_count: u32,
    handle: *mut u64,
) -> i32 {
    // Which hand it is, how well it's tracked and how far it closes around
    // the controller: core has no place for these yet.
    serve(this, name!(VERSION, "CreateSkeletonComponent"), input_error::INVALID_HANDLE, |call| {
        if !grip_limit.is_null() && grip_limit_count as usize != BONE_COUNT {
            return input_error::INVALID_BONE_COUNT;
        }
        create(call, owner, path, handle, ComponentKind::Skeleton, true)
    })
}

unsafe extern "system" fn update_skeleton<const VERSION: u32>(
    this: This,
    handle: u64,
    range: i32,
    bones: *const openvr::BoneTransform,
    count: u32,
) -> i32 {
    serve(this, name!(VERSION, "UpdateSkeletonComponent"), input_error::INVALID_HANDLE, |call| {
        answer(find(call, handle, 0.0, |kind| kind == ComponentKind::Skeleton).and_then(|found| {
            if count as usize != BONE_COUNT {
                return Err(input_error::INVALID_BONE_COUNT);
            }
            if bones.is_null() || !matches!(range, WITH_CONTROLLER | WITHOUT_CONTROLLER) {
                return Err(input_error::INVALID_PARAM);
            }
            let mut hand = [BoneTransform::default(); BONE_COUNT];
            for (place, bone) in hand.iter_mut().enumerate() {
                let openvr::BoneTransform { position: [x, y, z, _], orientation: [qw, qx, qy, qz] } = bones.add(place).read_unaligned();
                if ![x, y, z, qw, qx, qy, qz].iter().all(|value| value.is_finite()) {
                    call.complain(|| format!("`{}` has a bone that isn't made of numbers; the hand is ignored", found.component.path));
                    return Err(input_error::INVALID_PARAM);
                }
                *bone = BoneTransform { position: [x, y, z], rotation: [qx, qy, qz, qw] };
            }
            found.device.set_skeleton(found.index, range == WITH_CONTROLLER, &hand, found.at);
            Ok(input_error::NONE)
        }))
    })
}

unsafe extern "system" fn create_pose<const VERSION: u32>(this: This, owner: u64, path: *const c_char, handle: *mut u64) -> i32 {
    serve(this, name!(VERSION, "CreatePoseComponent"), input_error::INVALID_HANDLE, |call| {
        create(call, owner, path, handle, ComponentKind::Pose, true)
    })
}

unsafe extern "system" fn update_pose<const VERSION: u32>(this: This, handle: u64, offset: *const Matrix34, time: f64) -> i32 {
    serve(this, name!(VERSION, "UpdatePoseComponent"), input_error::INVALID_HANDLE, |call| {
        answer(find(call, handle, time, |kind| kind == ComponentKind::Pose).and_then(|found| {
            if offset.is_null() {
                return Err(input_error::INVALID_PARAM);
            }
            let Some((position, rotation)) = from_matrix(&offset.read_unaligned()) else {
                call.complain(|| format!("`{}` isn't a place and a direction; it's ignored", found.component.path));
                return Err(input_error::INVALID_PARAM);
            };
            let offset = BoneTransform { position, rotation };
            if found.component.offset() != Some(offset) {
                found.device.set_component_offset(found.index, offset, found.at);
            }
            Ok(input_error::NONE)
        }))
    })
}

unsafe extern "system" fn create_eye_tracking<const VERSION: u32>(this: This, owner: u64, path: *const c_char, handle: *mut u64) -> i32 {
    serve(this, name!(VERSION, "CreateEyeTrackingComponent"), input_error::INVALID_HANDLE, |call| {
        create(call, owner, path, handle, ComponentKind::EyeGaze, false)
    })
}

unsafe extern "system" fn update_eye_tracking<const VERSION: u32>(this: This, handle: u64, data: *const c_void, offset: f64) -> i32 {
    serve(this, name!(VERSION, "UpdateEyeTrackingComponent"), input_error::INVALID_HANDLE, |call| {
        answer(find(call, handle, offset, |kind| kind == ComponentKind::EyeGaze).and_then(|found| {
            if data.is_null() {
                return Err(input_error::INVALID_PARAM);
            }
            // Version 5 has more behind it, which isn't used.
            let gaze = data.cast::<EyeGaze>().read_unaligned();
            let ray = (gaze.active != 0 && gaze.valid != 0 && gaze.tracked != 0).then(|| gaze_ray(&gaze)).flatten();
            if let Some(ray) = ray {
                found.component.set_offset(ray, found.at);
            }
            // Where the value is 0, the ray is the last one that was seen.
            found.device.set_component(found.index, f32::from(u8::from(ray.is_some())), found.at);
            Ok(input_error::NONE)
        }))
    })
}

/// Where a gaze starts, turned so that -z points along it.
fn gaze_ray(gaze: &EyeGaze) -> Option<BoneTransform> {
    let origin = Vec3::from_array(gaze.origin);
    let direction = (Vec3::from_array(gaze.target) - origin).try_normalize()?;
    let rotation = Quat::from_rotation_arc(Vec3::NEG_Z, direction);
    (origin.is_finite() && rotation.is_finite()).then(|| BoneTransform { position: gaze.origin, rotation: rotation.to_array() })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_gaze_points_along_minus_z() {
        let gaze = EyeGaze { active: 1, valid: 1, tracked: 1, origin: [0.0, 1.0, 0.0], target: [2.0, 1.0, 0.0] };
        let ray = gaze_ray(&gaze).unwrap();
        assert_eq!(ray.position, [0.0, 1.0, 0.0]);
        let direction = Quat::from_array(ray.rotation) * Vec3::NEG_Z;
        assert!(direction.distance(Vec3::X) < 1e-6, "{direction:?}");
        assert!(gaze_ray(&EyeGaze { target: gaze.origin, ..gaze }).is_none(), "it points nowhere");
        assert!(gaze_ray(&EyeGaze { target: [f32::NAN; 3], ..gaze }).is_none());
    }
}
