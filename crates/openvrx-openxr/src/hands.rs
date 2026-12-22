//! Fingers (`XR_EXT_hand_tracking`), as the controllers know them.
//!
//! Drivers describe the hand around a controller with the bones of OpenVR's
//! hand skeleton.  Some measure the fingers, others guess from what is
//! pressed.  Here they become the joints of OpenXR.
//!
//! | OpenVR's bones | |
//! |---|---|
//! | 0 | root, relative to the device |
//! | 1 | wrist, relative to the root |
//! | 2..=5 | thumb |
//! | 6..=10, 11..=15, 16..=20, 21..=25 | index, middle, ring and little finger |
//! | 26..=30 | the last bones of the fingers once more |
//!
//! The first bone of a finger is relative to the wrist, every other one to
//! the one before it.  OpenXR counts its joints the same way, only that its
//! number 0 is the palm.
//!
//! What differs are the axes.  These are the ones of the skeletons that come
//! with SteamVR, which drivers follow:
//!
//! | | along the bone | out of the back of the hand |
//! |---|---|---|
//! | left fingers | +X | -Y |
//! | right fingers | -X | +Y |
//! | left wrist | +Z | +X |
//! | right wrist | +Z | -X |
//! | OpenXR | -Z | +Y |

use std::sync::atomic::Ordering;
use std::sync::Arc;

use glam::{Mat3, Quat, Vec3};
use openvrx_core::components::{BoneTransform, ComponentKind};
use openvrx_ipc::shared::{HandBones, Placement};

use crate::border::{find, find_mut, guard, input, output, Out};
use crate::error::{Failure, Outcome};
use crate::extensions::Extension;
use crate::handles::HAND_TRACKERS;
use crate::input::plan::Present;
use crate::session::Session;
use crate::space::{space_of, to_xr, Moment, Motion};
use crate::sys::*;

const JOINTS: usize = XR_HAND_JOINT_COUNT_EXT;
const WRIST: usize = 1;
/// First joint of the middle finger.
const MIDDLE: usize = 11;

/// How thick a hand is at its joints, in metres.  No driver tells, so these
/// are those of an average adult: palm, wrist, thumb, then the fingers.
const RADIUS: [f32; JOINTS] = [
    0.016, 0.024, 0.020, 0.014, 0.011, 0.009, //
    0.015, 0.011, 0.009, 0.008, 0.007, //
    0.015, 0.011, 0.009, 0.008, 0.007, //
    0.014, 0.010, 0.008, 0.007, 0.007, //
    0.013, 0.009, 0.007, 0.007, 0.006,
];

/// Follows a hand.
pub struct HandTracker {
    /// The session it belongs to.
    pub session: Arc<Session>,
    left: bool,
}

/// The rotation between a bone and the joint that stands for it.
fn axes(left: bool, joint: usize) -> Quat {
    let (forward, up) = match (joint == WRIST, left) {
        (false, true) => (Vec3::X, Vec3::NEG_Y),
        (false, false) => (Vec3::NEG_X, Vec3::Y),
        (true, true) => (Vec3::Z, Vec3::X),
        (true, false) => (Vec3::Z, Vec3::NEG_X),
    };
    Quat::from_mat3(&Mat3::from_cols(forward.cross(up), up, -forward))
}

/// The joints of a hand relative to the device.
fn joints(bones: &HandBones, left: bool) -> [Placement; JOINTS] {
    let mut places = [Placement::default(); JOINTS];
    for i in 0..JOINTS {
        let bone = Placement { position: bones.0[i].position, orientation: bones.0[i].rotation };
        places[i] = match i {
            0 => bone,
            WRIST => places[0].then(&bone),
            // Where a finger begins.
            2 | 6 | MIDDLE | 16 | 21 => places[WRIST].then(&bone),
            _ => places[i - 1].then(&bone),
        };
    }
    let mut joints = places;
    for i in WRIST..JOINTS {
        joints[i] = Placement::new(places[i].translation(), places[i].rotation() * axes(left, i));
    }
    // The palm is in the middle of the middle finger's first bone.
    let palm = places[MIDDLE].translation().lerp(places[MIDDLE + 1].translation(), 0.5);
    joints[0] = Placement::new(palm, joints[MIDDLE].rotation());
    joints
}

/// Whether the driver has supplied these bones.
fn is_known(bones: &HandBones) -> bool {
    bones.0.iter().any(|bone| *bone != BoneTransform::default())
}

impl HandTracker {
    /// The device that knows about the hand, and the hand's joints relative
    /// to it.  `holding` wants the hand as it is around the controller and
    /// not as it would be without one.
    fn hand(&self, holding: bool) -> Option<(u32, [Placement; JOINTS])> {
        let link = self.session.link();
        let present = Present::now(link, Default::default());
        let (device, detail) = self.session.input.in_hand(&present, self.left)?;
        let block = link.block().devices.get(device as usize)?;
        let skeleton = detail.components.iter().position(|component| component.kind == ComponentKind::Skeleton)?;
        if block.components.get(skeleton)?.active.load(Ordering::Acquire) == 0 {
            return None;
        }
        // A driver may supply only one of the two.
        let wanted = usize::from(holding);
        let bones = [wanted, 1 - wanted].into_iter().map(|which| block.hands[which].load()).find(is_known)?;
        Some((device, joints(&bones, self.left)))
    }
}

/// `xrCreateHandTrackerEXT`
pub unsafe extern "system" fn create(session: XrSession, info: *const XrHandTrackerCreateInfoEXT, tracker: *mut XrHandTrackerEXT) -> XrResult {
    guard("xrCreateHandTrackerEXT", || {
        let session = session.get()?;
        session.instance.need(Extension::HandTracking)?;
        // SAFETY: the program passes pointers as the specification says.
        let (info, out) = unsafe { (input(info, "createInfo")?, Out::new(tracker, "handTracker")?) };
        let code = session.code()?;
        let left = match info.hand {
            XR_HAND_LEFT_EXT => true,
            XR_HAND_RIGHT_EXT => false,
            other => return Err(Failure::invalid(format!("there is no hand {other}"))),
        };
        if info.hand_joint_set != XR_HAND_JOINT_SET_DEFAULT_EXT {
            return Err(Failure::invalid(format!("there is no set of joints {}", info.hand_joint_set)));
        }
        out.set(XrHandTrackerEXT(HAND_TRACKERS.insert(HandTracker { session, left })?));
        Ok(code)
    })
}

/// `xrDestroyHandTrackerEXT`
pub unsafe extern "system" fn destroy(tracker: XrHandTrackerEXT) -> XrResult {
    guard("xrDestroyHandTrackerEXT", || {
        HAND_TRACKERS.remove(tracker.0)?;
        Ok(XrResult::SUCCESS)
    })
}

/// The program's array of joints.
///
/// # Safety
/// `pointer` must be null or point to `count` elements nobody else uses.
unsafe fn room<'a, T>(pointer: *mut T, count: u32, name: &str) -> Outcome<&'a mut [T]> {
    if count as usize != JOINTS || pointer.is_null() {
        return Err(Failure::invalid(format!("{name} has room for {count} joints instead of {JOINTS}, or is null")));
    }
    // SAFETY: the caller vouches for it.
    Ok(unsafe { std::slice::from_raw_parts_mut(pointer, JOINTS) })
}

/// `xrLocateHandJointsEXT`
pub unsafe extern "system" fn locate(
    tracker: XrHandTrackerEXT,
    info: *const XrHandJointsLocateInfoEXT,
    locations: *mut XrHandJointLocationsEXT,
) -> XrResult {
    guard("xrLocateHandJointsEXT", || {
        let tracker = tracker.get()?;
        let session = &tracker.session;
        // SAFETY: the program passes pointers as the specification says.
        let (info, hand, places, speeds, range) = unsafe {
            let info = input(info, "locateInfo")?;
            let hand = output(locations, "xrLocateHandJointsEXT", "locations")?;
            let places = room(hand.joint_locations, hand.joint_count, "jointLocations")?;
            let speeds = match find_mut::<XrHandJointVelocitiesEXT>(hand.next) {
                Some(speeds) => room(speeds.joint_velocities, speeds.joint_count, "jointVelocities")?,
                None => &mut [],
            };
            let range = find::<XrHandJointsMotionRangeInfoEXT>(info.next).filter(|_| session.instance.enabled.has(Extension::MotionRange));
            (info, hand, places, speeds, range)
        };
        let code = session.code()?;
        let holding = match range.map(|range| range.hand_joints_motion_range) {
            None | Some(XR_HAND_JOINTS_MOTION_RANGE_UNOBSTRUCTED_EXT) => false,
            Some(XR_HAND_JOINTS_MOTION_RANGE_CONFORMING_TO_CONTROLLER_EXT) => true,
            Some(other) => return Err(Failure::invalid(format!("there is no motion range {other}"))),
        };
        let base = space_of(session, info.base_space, "baseSpace")?;
        let moment = Moment::new(session, info.time)?;
        // How fast the fingers move isn't known, only where they are.
        speeds.fill(XrHandJointVelocityEXT::default());
        places.fill(XrHandJointLocationEXT::default());
        hand.is_active = XR_FALSE;
        // Without the focus the hands belong to somebody else, like the
        // controllers.
        let found = if session.life().is_focused() { tracker.hand(holding) } else { None };
        let Some((device, joints)) = found else { return Ok(code) };
        let base = moment.space(&base);
        let seen = joints.map(|joint| moment.device(device, &joint).seen_from(&base));
        // They are all fixed to the controller: either the places of all of
        // them are known or none.  An active hand has to have them all.
        if !seen.iter().all(Motion::is_valid) {
            return Ok(code);
        }
        hand.is_active = XR_TRUE;
        for ((place, seen), radius) in places.iter_mut().zip(&seen).zip(RADIUS) {
            let radius = radius * moment.tracking().scale();
            *place = XrHandJointLocationEXT { location_flags: seen.flags, pose: to_xr(&seen.placement), radius };
        }
        Ok(code)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A flat hand with the palm down and the fingers forward, 10 cm above
    /// the device.  Every finger bone is 3 cm long.
    fn flat(left: bool) -> HandBones {
        // Axes as in the table above, as seen from the parent.
        let axes = |x: Vec3, y: Vec3| Quat::from_mat3(&Mat3::from_cols(x, y, x.cross(y)));
        let (wrist, finger, along) = match left {
            true => (axes(Vec3::Y, Vec3::X), axes(Vec3::Z, Vec3::NEG_X), Vec3::X),
            false => (axes(Vec3::NEG_Y, Vec3::NEG_X), axes(Vec3::NEG_Z, Vec3::NEG_X), Vec3::NEG_X),
        };
        let mut hand = HandBones::default();
        for (i, bone) in hand.0.iter_mut().enumerate().take(JOINTS).skip(WRIST) {
            let (position, rotation) = match i {
                WRIST => (Vec3::Y * 0.1, wrist),
                2 | 6 | MIDDLE | 16 | 21 => (Vec3::Z * 0.02, finger),
                _ => (along * 0.03, Quat::IDENTITY),
            };
            *bone = BoneTransform { position: position.to_array(), rotation: rotation.to_array() };
        }
        hand
    }

    #[test]
    fn a_flat_hand_is_flat_in_openxrs_axes() {
        for left in [true, false] {
            let joints = joints(&flat(left), left);
            for (i, joint) in joints.iter().enumerate() {
                let (ahead, up) = (joint.rotation() * Vec3::NEG_Z, joint.rotation() * Vec3::Y);
                assert!(ahead.abs_diff_eq(Vec3::NEG_Z, 1e-5) && up.abs_diff_eq(Vec3::Y, 1e-5), "left {left}, joint {i}: {ahead} {up}");
                assert!((joint.position[1] - 0.1).abs() < 1e-5);
            }
            // 2 cm from the wrist to the finger's first bone, then 3 cm each.
            let ahead = |joint: usize| -joints[joint].position[2];
            assert!((ahead(WRIST)).abs() < 1e-6);
            assert!((ahead(MIDDLE + 4) - 0.14).abs() < 1e-5, "{}", ahead(MIDDLE + 4));
            assert!((ahead(5) - 0.11).abs() < 1e-5, "the thumb is shorter");
            assert!((ahead(0) - 0.035).abs() < 1e-5, "the palm");
        }
    }

    #[test]
    fn bones_nobody_supplied_are_no_hand() {
        assert!(!is_known(&HandBones::default()));
        assert!(is_known(&flat(true)));
    }
}
