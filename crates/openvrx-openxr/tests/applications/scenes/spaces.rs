//! Where things are: the reference spaces, velocities, what can be believed.

use glam::{Quat, Vec3};
use openvrx_openxr::sys::*;

use crate::app::{link, placement, pose, same_pose, App, Wants, NEW};
use crate::call;
use crate::host::{play, Setup};
use crate::painter::Drawing;
use crate::world::{Limits, Motion, Room, World, HEADSET};
use crate::xr::{list, ok};

const VALID: XrSpaceLocationFlags = XR_SPACE_LOCATION_ORIENTATION_VALID_BIT | XR_SPACE_LOCATION_POSITION_VALID_BIT;
const TRACKED: XrSpaceLocationFlags = VALID | XR_SPACE_LOCATION_ORIENTATION_TRACKED_BIT | XR_SPACE_LOCATION_POSITION_TRACKED_BIT;
const MOVING: XrSpaceVelocityFlags = XR_SPACE_VELOCITY_LINEAR_VALID_BIT | XR_SPACE_VELOCITY_ANGULAR_VALID_BIT;

/// A room that differs from the tracking's coordinates in everything.
const ROOM: Room =
    Room { center: [1.0, 0.0, 2.0], yaw: std::f32::consts::FRAC_PI_2, size: [3.0, 2.0], floor: 0.5, seat: [1.5, 1.7, 2.5], seat_yaw: 0.3 };

/// Two numbers that differ by less than rounding makes.
#[track_caller]
fn close(found: XrVector3f, wanted: Vec3, what: &str) {
    let found = Vec3::new(found.x, found.y, found.z);
    assert!(found.distance(wanted) < 1e-3, "{what}: {found} instead of {wanted}");
}

/// Turned around the vertical axis.
fn turned(position: [f32; 3], yaw: f32) -> XrPosef {
    pose(position, Quat::from_rotation_y(yaw))
}

#[test]
fn every_space_is_where_the_room_setup_says() {
    play(Setup::default(), |world| {
        world.set_room(ROOM);
        let mut app = App::focused(&Wants { extensions: &["XR_EXT_local_floor"], ..Default::default() }, Drawing::Direct3D11);
        let kinds = list(0, |capacity, count, room| call!(app.xr.xrEnumerateReferenceSpaces(app.session, capacity, count, room)));
        let all = [XR_REFERENCE_SPACE_TYPE_VIEW, XR_REFERENCE_SPACE_TYPE_LOCAL, XR_REFERENCE_SPACE_TYPE_STAGE, XR_REFERENCE_SPACE_TYPE_LOCAL_FLOOR];
        assert_eq!(kinds, all);
        let [view, local, stage, floor] = all.map(|kind| app.space(kind));

        // The user stands half a metre to the right of the middle, as the
        // play area sees it, and looks a quarter turn to the left of "ahead".
        let head = Motion::at([1.0, 2.2, 1.5]).turned(Quat::from_rotation_y(std::f32::consts::PI));
        world.set_motion(HEADSET, head);
        let time = app.begin_frame().predicted_display_time;
        app.end_frame(&XrFrameState { predicted_display_time: time, ..Default::default() }, &[]);
        let place = |space, base| {
            let (location, velocity) = app.locate(space, base, time);
            assert_eq!((location.location_flags, velocity.velocity_flags), (TRACKED, MOVING));
            location.pose
        };
        let same = |found, wanted, what| same_pose(&placement(&found), &placement(&wanted), what);
        same(place(view, stage), turned([0.5, 1.7, 0.0], std::f32::consts::FRAC_PI_2), "the head on the stage");
        // The seat is half a metre to the left of the middle and as far
        // behind it.
        let seat = place(local, stage);
        same(seat, turned([-0.5, 1.2, 0.5], 0.3 - std::f32::consts::FRAC_PI_2), "the seat");
        same(place(floor, stage), turned([-0.5, 0.0, 0.5], 0.3 - std::f32::consts::FRAC_PI_2), "the floor below the seat");
        same(place(stage, stage), XrPosef::IDENTITY, "the stage itself");
        // A space of the program's own, and the way back.
        let offset = turned([0.1, 0.2, 0.3], 1.0);
        let own = app.space_at(XR_REFERENCE_SPACE_TYPE_STAGE, offset);
        same(place(own, stage), offset, "a space with an offset");
        let back = placement(&offset).inverse();
        same_pose(&placement(&place(stage, own)), &back, "the stage as seen from there");

        // Only the stage has bounds.
        let bounds = |kind| {
            let mut size = XrExtent2Df::default();
            (call!(app.xr.xrGetReferenceSpaceBoundsRect(app.session, kind, &mut size)), [size.width, size.height])
        };
        assert_eq!(bounds(XR_REFERENCE_SPACE_TYPE_STAGE), (XrResult::SUCCESS, [3.0, 2.0]));
        assert_eq!(bounds(XR_REFERENCE_SPACE_TYPE_LOCAL), (XrResult::SPACE_BOUNDS_UNAVAILABLE, [0.0, 0.0]));

        // The user recentres.  Programs hear where the old origin went.
        app.poll();
        app.events.clear();
        world.set_room(Room { seat: [1.0, 1.7, 2.5], ..ROOM });
        app.go_on("the program hears about it", |app| app.heard::<XrEventDataReferenceSpaceChangePending>().len() >= 3);
        let heard = app.heard::<XrEventDataReferenceSpaceChangePending>();
        let change = heard.iter().find(|e| e.reference_space_type == XR_REFERENCE_SPACE_TYPE_LOCAL).expect("LOCAL has moved");
        assert_eq!((change.session, change.pose_valid), (app.session, XR_TRUE));
        let (new, _) = app.locate(local, stage, time);
        let expected = placement(&seat).inverse().then(&placement(&new.pose));
        same_pose(&placement(&change.pose_in_previous_space), &expected, "the new origin in the old space");
        app.leave();
    });
}

/// A headset that moves, loses its tracking, and is unplugged.
#[test]
fn velocities_and_lost_tracking_are_told() {
    play(Setup::default(), |world| {
        let mut app = App::focused(&Wants::default(), Drawing::Direct3D11);
        let (view, stage) = (app.space(XR_REFERENCE_SPACE_TYPE_VIEW), app.space(XR_REFERENCE_SPACE_TYPE_STAGE));
        // A point half a metre in front of the face.
        let nose = app.space_at(XR_REFERENCE_SPACE_TYPE_VIEW, pose([0.0, 0.0, -0.5], Quat::IDENTITY));
        let motion = Motion { velocity: Vec3::new(1.0, 0.0, 0.0), spin: Vec3::new(0.0, 2.0, 0.0), ..Motion::at([0.0, 1.7, 0.0]) };
        world.set_motion(HEADSET, motion);
        let frame = app.begin_frame();
        app.end_frame(&frame, &[]);
        let time = frame.predicted_display_time;
        let (first, velocity) = app.locate(view, stage, time);
        assert_eq!((first.location_flags, velocity.velocity_flags), (TRACKED, MOVING));
        close(velocity.linear_velocity, motion.velocity, "the head's velocity");
        close(velocity.angular_velocity, motion.spin, "its turn");
        // What is further away from the axis moves faster: 2 rad/s * 0.5 m,
        // and to the side where it is.
        let (at, velocity) = app.locate(nose, stage, time);
        let turn = placement(&first.pose).rotation();
        close(velocity.linear_velocity, motion.velocity + motion.spin.cross(turn * Vec3::new(0.0, 0.0, -0.5)), "the nose's velocity");
        close(at.pose.position, placement(&first.pose).translation() + turn * Vec3::new(0.0, 0.0, -0.5), "the nose");
        // Later it will be further along.
        let (later, _) = app.locate(view, stage, time + 10_000_000);
        let way = later.pose.position.x - first.pose.position.x;
        assert!((way - 0.01).abs() < 0.002, "{way} m in 10 ms at 1 m/s");
        // Seen from the head, the room moves the other way round.
        let (_, velocity) = app.locate(stage, view, time);
        close(velocity.angular_velocity, -motion.spin, "the room around the head");

        world.set_motion(HEADSET, Motion { lost: true, ..Motion::at([0.0, 1.7, 0.0]) });
        let (location, velocity) = app.locate(view, stage, time);
        assert_eq!((location.location_flags, velocity.velocity_flags), (VALID, 0), "the last place it was seen at");
        world.set_connected(HEADSET, false);
        let (location, velocity) = app.locate(view, stage, time);
        assert_eq!((location.location_flags, velocity.velocity_flags), (0, 0));
        app.poll();
        app.leave();
    });
}

/// Many spaces at once.
fn many(app: &App, world: &World, locate: Option<PFN_xrLocateSpaces>) {
    let locate = locate.expect("xrLocateSpaces");
    world.set_motion(HEADSET, Motion { velocity: Vec3::X, ..Motion::at([0.1, 1.7, 0.2]) });
    let stage = app.space(XR_REFERENCE_SPACE_TYPE_STAGE);
    let spaces = [XR_REFERENCE_SPACE_TYPE_VIEW, XR_REFERENCE_SPACE_TYPE_LOCAL, XR_REFERENCE_SPACE_TYPE_STAGE].map(|kind| app.space(kind));
    let time = app.begin_frame().predicted_display_time;
    app.end_frame(&XrFrameState { predicted_display_time: time, ..Default::default() }, &[]);
    let info = XrSpacesLocateInfo { base_space: stage, time, space_count: 3, spaces: spaces.as_ptr(), ..Default::default() };
    let (mut places, mut speeds) = ([XrSpaceLocationData::default(); 3], [XrSpaceVelocityData::default(); 3]);
    let velocities = XrSpaceVelocities { velocity_count: 3, velocities: speeds.as_mut_ptr(), ..Default::default() };
    let mut answer = XrSpaceLocations { next: link(&velocities), location_count: 3, locations: places.as_mut_ptr(), ..Default::default() };
    ok(unsafe { locate(app.session, &info, &mut answer) });
    for ((space, place), speed) in spaces.into_iter().zip(places).zip(speeds) {
        let (alone, velocity) = app.locate(space, stage, time);
        assert_eq!((place.location_flags, speed.velocity_flags), (alone.location_flags, velocity.velocity_flags));
        same_pose(&placement(&place.pose), &placement(&alone.pose), "a space among others");
        let speed = speed.linear_velocity;
        close(velocity.linear_velocity, Vec3::new(speed.x, speed.y, speed.z), "its velocity");
    }
}

#[test]
fn many_spaces_can_be_located_at_once() {
    play(Setup::default(), |world| {
        let app = App::focused(&Wants { extensions: &["XR_KHR_locate_spaces"], ..Default::default() }, Drawing::Direct3D11);
        many(&app, world, app.xr.xrLocateSpacesKHR);
        app.leave();
    });
}

#[test]
fn a_program_for_openxr_1_1_needs_no_extensions_for_it() {
    play(Setup::default(), |world| {
        let app = App::focused(&NEW, Drawing::Direct3D11);
        many(&app, world, app.xr.xrLocateSpaces);
        let floor = app.space(XR_REFERENCE_SPACE_TYPE_LOCAL_FLOOR);
        let time = app.begin_frame().predicted_display_time;
        app.end_frame(&XrFrameState { predicted_display_time: time, ..Default::default() }, &[]);
        let (location, _) = app.locate(floor, app.space(XR_REFERENCE_SPACE_TYPE_STAGE), time);
        assert_eq!(location.pose.position.y, 0.0);
        app.leave();
    });
}

/// The user makes the program's world larger, narrows its view and lowers
/// its resolution, while it runs.
#[test]
fn the_limits_of_the_settings_apply_at_once() {
    play(Setup::default(), |world| {
        world.set_room(ROOM);
        let mut app = App::focused(&Wants::default(), Drawing::Direct3D11);
        let (view, stage) = (app.space(XR_REFERENCE_SPACE_TYPE_VIEW), app.space(XR_REFERENCE_SPACE_TYPE_STAGE));
        let look = |app: &App| {
            let frame = app.begin_frame();
            app.end_frame(&frame, &[]);
            let time = frame.predicted_display_time;
            let (head, _) = app.locate(view, stage, time);
            let (_, eyes) = app.eyes(stage, time);
            let mut size = XrExtent2Df::default();
            ok(call!(app.xr.xrGetReferenceSpaceBoundsRect(app.session, XR_REFERENCE_SPACE_TYPE_STAGE, &mut size)));
            (placement(&head.pose).translation(), eyes, [size.width, size.height], app.view_sizes()[0])
        };
        let (head, eyes, area, sizes) = look(&app);
        // A world half as large.
        world.set_limits(Limits { world_scale: 0.5, field_of_view: 0.8, render_scale: 0.5, frame_rate_cap: 45.0 });
        app.go_on("the program's world is larger", |app| look(app).2 != area);
        let (new_head, new_eyes, new_area, new_sizes) = look(&app);

        // Twice as large a person in the same world.
        assert_eq!(new_area, area.map(|side| side * 2.0));
        assert!(new_head.distance(head * 2.0) < 1e-3, "{new_head} and {head}");
        let apart = |eyes: &[XrView]| placement(&eyes[0].pose).translation().distance(placement(&eyes[1].pose).translation());
        assert!((apart(&new_eyes) - 2.0 * apart(&eyes)).abs() < 1e-4);
        let (old, new) = (eyes[0].fov, new_eyes[0].fov);
        for (old, new) in [(old.angle_up, new.angle_up), (old.angle_left, new.angle_left)] {
            assert!((new - 0.8 * old).abs() < 1e-3, "{new} and {old}");
        }
        // A narrower view needs fewer pixels, and the user wants half of
        // those each way.
        let wide = |fov: XrFovf| fov.angle_right.tan() - fov.angle_left.tan();
        let part = new_sizes.recommended_image_rect_width as f32 / sizes.recommended_image_rect_width as f32;
        assert!((part - 0.5 * wide(new) / wide(old)).abs() < 0.02, "{part} of the width");

        // Half as many frames.
        let time = |app: &App| {
            let frame = app.begin_frame();
            app.end_frame(&frame, &[]);
            frame.predicted_display_time
        };
        app.go_on("every second frame is left out", |app| {
            let way = time(app) - time(app);
            (way.abs() - 1_000_000_000 / 45).abs() < 2_000_000
        });
        app.leave();
    });
}
