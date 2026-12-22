//! Spaces: where things are.
//!
//! Everything is computed in one frame of reference: the tracking space as
//! the program sees it, which means with its world scale applied
//! ([`openvrx_client::space`]).  Two spaces are related through it.

use std::sync::Arc;

use glam::{Quat, Vec3};
use openvrx_client::space::{Space as Origin, TrackingSpace};
use openvrx_ipc::shared::{DevicePose, Placement, DEVICE_CONNECTED, DEVICE_POSE_VALID};

use crate::border::{enumerate, find_mut, guard, input, list, output, Out};
use crate::error::{Failure, Outcome};
use crate::extensions::Extension;
use crate::handles::SPACES;
use crate::input::{action_of, Action};
use crate::instance::Instance;
use crate::session::Session;
use crate::sys::*;
use crate::time;

/// Position and orientation are known.
const VALID: XrSpaceLocationFlags = XR_SPACE_LOCATION_ORIENTATION_VALID_BIT | XR_SPACE_LOCATION_POSITION_VALID_BIT;

/// ... and they are measured.
const TRACKED: XrSpaceLocationFlags = VALID | XR_SPACE_LOCATION_ORIENTATION_TRACKED_BIT | XR_SPACE_LOCATION_POSITION_TRACKED_BIT;

/// Both velocities are known.
const MOVING: XrSpaceVelocityFlags = XR_SPACE_VELOCITY_LINEAR_VALID_BIT | XR_SPACE_VELOCITY_ANGULAR_VALID_BIT;

/// What a space is fixed to.
enum Anchor {
    Reference(XrReferenceSpaceType),
    Action { action: Arc<Action>, hand: XrPath },
}

/// A space.
pub struct Space {
    /// The session it belongs to.
    pub session: Arc<Session>,
    anchor: Anchor,
    /// Where it is relative to what it is fixed to, as the program sees it.
    offset: Placement,
}

/// Where something is and how it moves, in the tracking space as the
/// program sees it.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Motion {
    /// Its pose.
    pub placement: Placement,
    /// Metres per second.
    pub linear: Vec3,
    /// Radians per second.
    pub angular: Vec3,
    /// What to believe of the pose.
    pub flags: XrSpaceLocationFlags,
    /// What to believe of the velocities.
    pub velocity_flags: XrSpaceVelocityFlags,
}

impl Motion {
    /// Something that doesn't move.
    fn still(placement: Placement) -> Self {
        Self { placement, flags: TRACKED, velocity_flags: MOVING, ..Self::default() }
    }

    /// A device, or a point that is fixed to it, at `time`.
    pub fn of_device(pose: &DevicePose, point: &Placement, time: u64, tracking: &TrackingSpace) -> Self {
        if !pose.has(DEVICE_CONNECTED) || !pose.placement.is_finite() {
            return Self::default();
        }
        let tracked = pose.has(DEVICE_POSE_VALID);
        // Where tracking was lost, the device stays in the last place it was
        // seen at.
        let device = if tracked { pose.predict(time) } else { pose.placement };
        if !tracked && pose.placement == Placement::default() {
            // It has never been seen.
            return Self::default();
        }
        let real = device.then(point);
        let (mut linear, mut angular) = (Vec3::from_array(pose.linear_velocity), Vec3::from_array(pose.angular_velocity));
        if !tracked || !linear.is_finite() || !angular.is_finite() {
            (linear, angular) = (Vec3::ZERO, Vec3::ZERO);
        }
        let lever = real.translation() - device.translation();
        Self {
            placement: tracking.to_app(Origin::Tracking, &real),
            linear: tracking.velocity_to_app(Origin::Tracking, linear + angular.cross(lever)),
            angular: tracking.angular_velocity_to_app(Origin::Tracking, angular),
            flags: if tracked { TRACKED } else { VALID },
            velocity_flags: if tracked { MOVING } else { 0 },
        }
    }

    /// Something fixed to it at `offset`.
    pub fn then(&self, offset: &Placement) -> Self {
        let placement = self.placement.then(offset);
        let lever = placement.translation() - self.placement.translation();
        Self { placement, linear: self.linear + self.angular.cross(lever), ..*self }
    }

    /// The same as seen from `base`.
    pub fn seen_from(&self, base: &Motion) -> Self {
        let flags = self.flags & base.flags;
        if flags & VALID == 0 {
            return Self::default();
        }
        let axes = base.placement.rotation().inverse();
        let between = self.placement.translation() - base.placement.translation();
        Self {
            placement: base.placement.inverse().then(&self.placement),
            linear: axes * (self.linear - base.linear - base.angular.cross(between)),
            angular: axes * (self.angular - base.angular),
            flags,
            velocity_flags: self.velocity_flags & base.velocity_flags,
        }
    }

    /// Whether the pose can be used.
    pub fn is_valid(&self) -> bool {
        self.flags & VALID == VALID
    }
}

/// A pose for the program.
pub fn to_xr(placement: &Placement) -> XrPosef {
    let ([x, y, z], [qx, qy, qz, qw]) = (placement.position, placement.rotation().to_array());
    XrPosef { orientation: XrQuaternionf { x: qx, y: qy, z: qz, w: qw }, position: XrVector3f { x, y, z } }
}

/// A vector for the program.
pub fn vector(v: Vec3) -> XrVector3f {
    XrVector3f { x: v.x, y: v.y, z: v.z }
}

/// A pose of the program.
pub fn from_xr(pose: &XrPosef, name: &str) -> Outcome<Placement> {
    let invalid = |why: &str| Failure::new(XrResult::ERROR_POSE_INVALID, format!("{name} {why}"));
    let (q, p) = (&pose.orientation, &pose.position);
    let (rotation, position) = (Quat::from_xyzw(q.x, q.y, q.z, q.w), Vec3::new(p.x, p.y, p.z));
    if !rotation.is_finite() || !position.is_finite() {
        return Err(invalid("has numbers that aren't numbers"));
    }
    // The specification asks for one percent.
    if (rotation.length() - 1.0).abs() > 0.01 {
        return Err(invalid("has an orientation that isn't of length 1"));
    }
    Ok(Placement::new(position, rotation.normalize()))
}

/// The reference spaces a program can use.
pub fn reference_spaces(instance: &Instance) -> Vec<XrReferenceSpaceType> {
    let mut kinds = vec![XR_REFERENCE_SPACE_TYPE_VIEW, XR_REFERENCE_SPACE_TYPE_LOCAL, XR_REFERENCE_SPACE_TYPE_STAGE];
    if instance.is_1_1() || instance.enabled.has(Extension::LocalFloor) {
        kinds.push(XR_REFERENCE_SPACE_TYPE_LOCAL_FLOOR);
    }
    kinds
}

/// Where the origin of a reference space is; `None` for the head.
pub fn origin(tracking: &TrackingSpace, kind: XrReferenceSpaceType) -> Option<Placement> {
    let (seated, standing) = (tracking.origin(Origin::Seated), tracking.origin(Origin::Standing));
    match kind {
        XR_REFERENCE_SPACE_TYPE_LOCAL => Some(seated),
        XR_REFERENCE_SPACE_TYPE_STAGE => Some(standing),
        XR_REFERENCE_SPACE_TYPE_LOCAL_FLOOR => {
            // Below LOCAL, on the floor of STAGE.
            let mut place = standing.inverse().then(&seated);
            place.position[1] = 0.0;
            Some(standing.then(&Placement::new(place.translation(), heading(place.rotation()))))
        }
        _ => None,
    }
}

/// Only the part of a rotation that turns around the vertical axis.
fn heading(rotation: Quat) -> Quat {
    let ahead = rotation * Vec3::NEG_Z;
    Quat::from_rotation_y((-ahead.x).atan2(-ahead.z))
}

/// A moment, as the spaces of a session see it.  What is asked about the same
/// moment fits together, even if the user changes the room meanwhile.
pub struct Moment<'a> {
    session: &'a Session,
    time: u64,
    tracking: TrackingSpace,
}

impl<'a> Moment<'a> {
    /// For a time the program passed.
    pub fn new(session: &'a Session, time: XrTime) -> Outcome<Self> {
        Ok(Self { session, time: time::check(time)?, tracking: session.tracking() })
    }

    /// The program's coordinates at that moment.
    pub fn tracking(&self) -> &TrackingSpace {
        &self.tracking
    }

    /// The device `index`, or a point fixed to it.
    pub fn device(&self, index: u32, point: &Placement) -> Motion {
        Motion::of_device(&self.session.link().device_pose(index), point, self.time, &self.tracking)
    }

    /// The head.
    pub fn head(&self) -> Motion {
        self.device(0, &Placement::default())
    }

    /// A space of the session.
    pub fn space(&self, space: &Space) -> Motion {
        let anchor = match &space.anchor {
            Anchor::Reference(kind) => match origin(&self.tracking, *kind) {
                Some(origin) => Motion::still(origin),
                None => self.head(),
            },
            Anchor::Action { action, hand } => match self.session.input.pose(action, *hand) {
                Some((device, point)) => self.device(device, &point),
                None => Motion::default(),
            },
        };
        if anchor.is_valid() {
            anchor.then(&space.offset)
        } else {
            Motion::default()
        }
    }
}

impl Space {
    /// Whether it moves with the head.
    pub fn is_head(&self) -> bool {
        matches!(self.anchor, Anchor::Reference(XR_REFERENCE_SPACE_TYPE_VIEW))
    }

    /// Where it is relative to what it is fixed to.
    pub fn offset(&self) -> &Placement {
        &self.offset
    }
}

/// A space of `session`.
pub fn space_of(session: &Session, handle: XrSpace, name: &str) -> Outcome<Arc<Space>> {
    let space = handle.get()?;
    if space.session.handle != session.handle {
        return Err(Failure::invalid(format!("{name} belongs to another session")));
    }
    Ok(space)
}

/// `xrEnumerateReferenceSpaces`
pub unsafe extern "system" fn enumerate_reference_spaces(
    session: XrSession,
    capacity: u32,
    count: *mut u32,
    spaces: *mut XrReferenceSpaceType,
) -> XrResult {
    guard("xrEnumerateReferenceSpaces", || {
        let session = session.get()?;
        // SAFETY: the program passes pointers as the specification says.
        unsafe { enumerate(&reference_spaces(&session.instance), capacity, count, spaces) }
    })
}

fn check_reference_space(session: &Session, kind: XrReferenceSpaceType) -> Outcome<()> {
    if reference_spaces(&session.instance).contains(&kind) {
        return Ok(());
    }
    Err(Failure::new(XrResult::ERROR_REFERENCE_SPACE_UNSUPPORTED, format!("there is no reference space {kind}")))
}

/// `xrCreateReferenceSpace`
pub unsafe extern "system" fn create_reference_space(session: XrSession, info: *const XrReferenceSpaceCreateInfo, space: *mut XrSpace) -> XrResult {
    guard("xrCreateReferenceSpace", || {
        let session = session.get()?;
        // SAFETY: the program passes pointers as the specification says.
        let (info, out) = unsafe { (input(info, "createInfo")?, Out::new(space, "space")?) };
        let code = session.code()?;
        check_reference_space(&session, info.reference_space_type)?;
        let offset = from_xr(&info.pose_in_reference_space, "poseInReferenceSpace")?;
        out.set(XrSpace(SPACES.insert(Space { session, anchor: Anchor::Reference(info.reference_space_type), offset })?));
        Ok(code)
    })
}

/// `xrGetReferenceSpaceBoundsRect`
pub unsafe extern "system" fn bounds(session: XrSession, kind: XrReferenceSpaceType, bounds: *mut XrExtent2Df) -> XrResult {
    guard("xrGetReferenceSpaceBoundsRect", || {
        let session = session.get()?;
        // SAFETY: the program passes pointers as the specification says.
        let out = unsafe { Out::new(bounds, "bounds") }?;
        let code = session.code()?;
        check_reference_space(&session, kind)?;
        let [width, depth] = session.link().block().room.load().play_area;
        // It lies around the standing origin, which is STAGE.
        if kind != XR_REFERENCE_SPACE_TYPE_STAGE || !(width > 0.0 && depth > 0.0) {
            out.set(XrExtent2Df::default());
            return Ok(XrResult::SPACE_BOUNDS_UNAVAILABLE);
        }
        let scale = session.tracking().scale();
        out.set(XrExtent2Df { width: width * scale, height: depth * scale });
        Ok(code)
    })
}

/// `xrCreateActionSpace`
pub unsafe extern "system" fn create_action_space(session: XrSession, info: *const XrActionSpaceCreateInfo, space: *mut XrSpace) -> XrResult {
    guard("xrCreateActionSpace", || {
        let session = session.get()?;
        // SAFETY: the program passes pointers as the specification says.
        let (info, out) = unsafe { (input(info, "createInfo")?, Out::new(space, "space")?) };
        let code = session.code()?;
        let action = action_of(&session, info.action)?;
        action.check_kind(XR_ACTION_TYPE_POSE_INPUT)?;
        action.check_hand(info.subaction_path, &session.instance.paths)?;
        let offset = from_xr(&info.pose_in_action_space, "poseInActionSpace")?;
        let anchor = Anchor::Action { action, hand: info.subaction_path };
        out.set(XrSpace(SPACES.insert(Space { session, anchor, offset })?));
        Ok(code)
    })
}

/// `xrLocateSpace`
pub unsafe extern "system" fn locate_one(space: XrSpace, base: XrSpace, time: XrTime, location: *mut XrSpaceLocation) -> XrResult {
    guard("xrLocateSpace", || {
        let space = space.get()?;
        let session = &space.session;
        let base = space_of(session, base, "baseSpace")?;
        // SAFETY: the program passes pointers as the specification says.
        let location = unsafe { output(location, "xrLocateSpace", "location") }?;
        let code = session.code()?;
        let moment = Moment::new(session, time)?;
        let seen = moment.space(&space).seen_from(&moment.space(&base));
        location.location_flags = seen.flags;
        location.pose = to_xr(&seen.placement);
        // SAFETY: as above.
        if let Some(velocity) = unsafe { find_mut::<XrSpaceVelocity>(location.next) } {
            velocity.velocity_flags = seen.velocity_flags;
            velocity.linear_velocity = vector(seen.linear);
            velocity.angular_velocity = vector(seen.angular);
        }
        Ok(code)
    })
}

/// `xrDestroySpace`
pub unsafe extern "system" fn destroy(space: XrSpace) -> XrResult {
    guard("xrDestroySpace", || {
        drop(SPACES.remove(space.0)?);
        Ok(XrResult::SUCCESS)
    })
}

/// A list the program has made room for.
///
/// # Safety
/// `pointer` must be null or have room for `count` elements.
unsafe fn room<'a, T>(pointer: *mut T, count: u32, wanted: usize, name: &str) -> Outcome<&'a mut [T]> {
    if count as usize != wanted {
        return Err(Failure::invalid(format!("there is room for {count} {name}, and there are {wanted} spaces")));
    }
    if pointer.is_null() {
        return Err(Failure::invalid(format!("the list of {name} is null")));
    }
    // SAFETY: passed on to the caller.
    Ok(unsafe { std::slice::from_raw_parts_mut(pointer, wanted) })
}

/// `xrLocateSpaces`
pub unsafe extern "system" fn locate_many(session: XrSession, info: *const XrSpacesLocateInfo, locations: *mut XrSpaceLocations) -> XrResult {
    guard("xrLocateSpaces", || {
        let session = session.get()?;
        // SAFETY: the program passes pointers as the specification says.
        let (info, spaces, locations, velocities) = unsafe {
            let info = input(info, "locateInfo")?;
            let spaces = list(info.spaces, info.space_count, "spaces")?;
            if spaces.is_empty() {
                return Err(Failure::invalid("spaceCount is 0"));
            }
            let answer = output(locations, "xrLocateSpaces", "spaceLocations")?;
            let velocities = match find_mut::<XrSpaceVelocities>(answer.next) {
                Some(v) => Some(room(v.velocities, v.velocity_count, spaces.len(), "velocities")?),
                None => None,
            };
            (info, spaces, room(answer.locations, answer.location_count, spaces.len(), "locations")?, velocities)
        };
        let base = space_of(&session, info.base_space, "baseSpace")?;
        let spaces = spaces.iter().map(|space| space_of(&session, *space, "a space")).collect::<Outcome<Vec<_>>>()?;
        let code = session.code()?;
        let moment = Moment::new(&session, info.time)?;
        let base = moment.space(&base);
        let seen: Vec<_> = spaces.iter().map(|space| moment.space(space).seen_from(&base)).collect();
        for (room, seen) in locations.iter_mut().zip(&seen) {
            *room = XrSpaceLocationData { location_flags: seen.flags, pose: to_xr(&seen.placement) };
        }
        for (room, seen) in velocities.into_iter().flatten().zip(&seen) {
            *room = XrSpaceVelocityData {
                velocity_flags: seen.velocity_flags,
                linear_velocity: vector(seen.linear),
                angular_velocity: vector(seen.angular),
            };
        }
        Ok(code)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use openvrx_ipc::shared::RoomOrigins;

    fn pose(position: Vec3, rotation: Quat) -> Placement {
        Placement::new(position, rotation)
    }

    fn close(a: &Placement, b: &Placement) -> bool {
        a.translation().abs_diff_eq(b.translation(), 1e-4) && a.rotation().angle_between(b.rotation()) < 2e-3
    }

    fn room() -> TrackingSpace {
        let room = RoomOrigins {
            standing: pose(Vec3::new(1.0, -0.5, 2.0), Quat::from_rotation_y(0.5)),
            // Somebody who looked up and to the side when they pressed the button.
            seated: pose(Vec3::new(1.5, 0.7, 1.0), Quat::from_rotation_y(-1.0) * Quat::from_rotation_x(0.2)),
            ..Default::default()
        };
        TrackingSpace::new(&room, 1.0)
    }

    #[test]
    fn local_floor_is_below_local_on_the_floor() {
        let tracking = room();
        let [local, stage, floor] = [XR_REFERENCE_SPACE_TYPE_LOCAL, XR_REFERENCE_SPACE_TYPE_STAGE, XR_REFERENCE_SPACE_TYPE_LOCAL_FLOOR]
            .map(|kind| origin(&tracking, kind).unwrap());
        assert!((floor.position[0] - local.position[0]).abs() < 1e-5 && (floor.position[2] - local.position[2]).abs() < 1e-5);
        assert!((floor.position[1] - stage.position[1]).abs() < 1e-5);
        assert!((floor.rotation() * Vec3::Y).abs_diff_eq(Vec3::Y, 1e-5), "it stands upright");
        assert!(floor.rotation().angle_between(Quat::from_rotation_y(-1.0)) < 2e-3, "it looks where LOCAL looks");
        assert!(origin(&tracking, XR_REFERENCE_SPACE_TYPE_VIEW).is_none());
    }

    #[test]
    fn heading_drops_everything_but_the_turn() {
        for angle in [-3.0f32, -1.0, 0.0, 0.5, 3.1] {
            let tilted = Quat::from_rotation_y(angle) * Quat::from_rotation_x(0.6) * Quat::from_rotation_z(0.3);
            assert!(heading(tilted).angle_between(Quat::from_rotation_y(angle)) < 2e-3, "{angle}");
        }
    }

    #[test]
    fn a_point_on_a_turning_device_moves() {
        let device = DevicePose {
            timestamp_ns: 1_000_000_000,
            placement: pose(Vec3::new(0.0, 1.0, 0.0), Quat::IDENTITY),
            linear_velocity: [0.0, 0.0, 1.0],
            angular_velocity: [0.0, 2.0, 0.0],
            flags: DEVICE_CONNECTED | DEVICE_POSE_VALID,
            ..Default::default()
        };
        let tip = pose(Vec3::new(0.0, 0.0, -0.5), Quat::IDENTITY);
        let now = Motion::of_device(&device, &tip, 1_000_000_000, &TrackingSpace::default());
        assert!(close(&now.placement, &pose(Vec3::new(0.0, 1.0, -0.5), Quat::IDENTITY)));
        // Turning left moves what is in front to the left.
        assert!(now.linear.abs_diff_eq(Vec3::new(-1.0, 0.0, 1.0), 1e-5), "{}", now.linear);
        // The velocity is the one the prediction has.
        let later = Motion::of_device(&device, &tip, 1_001_000_000, &TrackingSpace::default());
        let moved = (later.placement.translation() - now.placement.translation()) / 0.001;
        assert!(moved.abs_diff_eq(now.linear, 1e-2), "{moved}");
    }

    #[test]
    fn a_large_user_moves_fast() {
        let device = DevicePose {
            timestamp_ns: 1,
            placement: pose(Vec3::new(0.0, 1.0, 0.0), Quat::IDENTITY),
            linear_velocity: [0.0, 1.0, 0.0],
            angular_velocity: [0.0, 1.0, 0.0],
            flags: DEVICE_CONNECTED | DEVICE_POSE_VALID,
            ..Default::default()
        };
        let seen = Motion::of_device(&device, &Placement::default(), 1, &TrackingSpace::new(&RoomOrigins::default(), 1.0 / 3.0));
        assert!(seen.placement.translation().abs_diff_eq(Vec3::new(0.0, 3.0, 0.0), 1e-5));
        assert!(seen.linear.abs_diff_eq(Vec3::new(0.0, 3.0, 0.0), 1e-5) && seen.angular.abs_diff_eq(Vec3::Y, 1e-5));
    }

    #[test]
    fn lost_devices_stay_where_they_were_seen() {
        let seen = DevicePose {
            timestamp_ns: 1_000_000_000,
            placement: pose(Vec3::new(0.0, 1.0, 0.0), Quat::IDENTITY),
            linear_velocity: [1.0, 0.0, 0.0],
            flags: DEVICE_CONNECTED,
            ..Default::default()
        };
        let lost = Motion::of_device(&seen, &Placement::default(), 1_050_000_000, &TrackingSpace::default());
        assert_eq!((lost.flags, lost.velocity_flags), (VALID, 0));
        assert!(close(&lost.placement, &seen.placement), "no prediction without tracking");
        let gone = DevicePose { flags: 0, ..seen };
        assert_eq!(Motion::of_device(&gone, &Placement::default(), 1, &TrackingSpace::default()).flags, 0);
        let never = DevicePose { flags: DEVICE_CONNECTED, ..Default::default() };
        assert!(!Motion::of_device(&never, &Placement::default(), 1, &TrackingSpace::default()).is_valid());
    }

    #[test]
    fn spaces_are_seen_from_each_other() {
        let base = Motion {
            placement: pose(Vec3::new(1.0, 2.0, 3.0), Quat::from_rotation_y(std::f32::consts::FRAC_PI_2)),
            linear: Vec3::new(1.0, 0.0, 0.0),
            angular: Vec3::new(0.0, 1.0, 0.0),
            flags: TRACKED,
            velocity_flags: MOVING,
        };
        let there = Motion::still(pose(Vec3::new(1.0, 2.0, 1.0), Quat::IDENTITY));
        let seen = there.seen_from(&base);
        assert!(seen.placement.translation().abs_diff_eq(Vec3::new(2.0, 0.0, 0.0), 1e-5), "{:?}", seen.placement);
        // The same from how the pose changes a moment later.
        let step = 1e-3;
        let moved = Motion {
            placement: pose(base.placement.translation() + base.linear * step, Quat::from_rotation_y(step) * base.placement.rotation()),
            ..base
        };
        let after = there.seen_from(&moved);
        let velocity = (after.placement.translation() - seen.placement.translation()) / step;
        assert!(velocity.abs_diff_eq(seen.linear, 1e-2), "{velocity} and {}", seen.linear);
        assert!(seen.angular.abs_diff_eq(Vec3::new(0.0, -1.0, 0.0), 1e-5));
        // A space that isn't known can't be seen, and nothing from there.
        assert_eq!(there.seen_from(&Motion::default()), Motion::default());
        assert_eq!(Motion::default().seen_from(&there).flags, 0);
    }

    #[test]
    fn poses_that_are_none_are_refused() {
        let mut broken = XrPosef::IDENTITY;
        assert_eq!(from_xr(&broken, "pose"), Ok(Placement::default()));
        broken.orientation.w = 1.005;
        assert!(from_xr(&broken, "pose").is_ok(), "rounding is forgiven");
        broken.orientation.w = 0.0;
        assert_eq!(from_xr(&broken, "pose").unwrap_err().code, XrResult::ERROR_POSE_INVALID);
        broken = XrPosef { position: XrVector3f { x: f32::NAN, y: 0.0, z: 0.0 }, ..XrPosef::IDENTITY };
        assert_eq!(from_xr(&broken, "pose").unwrap_err().code, XrResult::ERROR_POSE_INVALID);
    }
}
