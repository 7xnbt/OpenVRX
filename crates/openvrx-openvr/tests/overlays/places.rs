//! Where overlays are, and what rays hit.

use glam::{Quat, Vec3};
use openvrx_ipc::session::{OverlayAnchor, OverlayStereo};
use openvrx_openvr::types::overlay::{IntersectionParams, IntersectionResults, MaskPrimitive, Projection};
use openvrx_openvr::types::{Matrix34, Vector2, Vector3};
use openvrx_sessions::testing::{wait_until, LEFT};

use super::*;

pub fn at(x: f32, y: f32, z: f32) -> Matrix34 {
    Matrix34([[1.0, 0.0, 0.0, x], [0.0, 1.0, 0.0, y], [0.0, 0.0, 1.0, z]])
}

fn room(anchor: OverlayAnchor) -> (Matrix34, bool) {
    match anchor {
        OverlayAnchor::Room { transform, seated } => (Matrix34(transform), seated),
        other => panic!("{other:?} isn't in the room"),
    }
}

#[test]
fn overlays_are_in_the_room_or_on_a_device() {
    let test = TestRuntime::start();
    let library = Library::load();
    let game = library.start(OVERLAY).expect("VR starts");
    let overlays = Overlays::of(&game);
    let overlay = overlays.create("places");
    let state = || record(&test, "places").state;
    for (origin, seated) in [(0i32, true), (1, false)] {
        assert_eq!(call!(overlays.0, SetOverlayTransformAbsolute(overlay, origin, &at(1.0, 2.0, 3.0)) -> i32), 0);
        assert_eq!(room(state().anchor), (at(1.0, 2.0, 3.0), seated));
    }
    let (mut origin, mut place, mut device) = (9i32, Matrix34::IDENTITY, 9u32);
    assert_eq!(call!(overlays.0, GetOverlayTransformAbsolute(overlay, &mut origin, &mut place) -> i32), 0);
    assert_eq!((origin, place), (1, at(1.0, 2.0, 3.0)));
    let relative = |device: &mut u32, place: &mut Matrix34| {
        call!(overlays.0, GetOverlayTransformTrackedDeviceRelative(overlay, device, place) -> i32)
    };
    assert_eq!(relative(&mut device, &mut place), 18);
    assert_eq!((device, place), (9, at(1.0, 2.0, 3.0)), "nothing was written");

    // Relative to the tracking system's origin: the runtime has no such
    // place, so it moves along when the user sets up the room anew.
    assert_eq!(call!(overlays.0, SetOverlayTransformAbsolute(overlay, 2i32, &at(0.0, 1.0, 0.0)) -> i32), 0);
    let before = room(state().anchor).0.position();
    let mut other = test.room();
    other.floor_height = Some(other.floor_height.unwrap_or(0.0) + 0.5);
    test.set_room(other);
    let mut count = 0;
    wait_until("the overlay follows", || {
        overlays.next_event(overlay);
        count += 1;
        room(state().anchor).0.position().distance(before + Vec3::new(0.0, -0.5, 0.0)) < 1e-4
    });

    for device in [0u32, LEFT, 63] {
        assert_eq!(call!(overlays.0, SetOverlayTransformTrackedDeviceRelative(overlay, device, &at(0.0, 0.1, 0.0)) -> i32), 0);
        assert_eq!(state().anchor, OverlayAnchor::Device { index: device, transform: at(0.0, 0.1, 0.0).0 });
    }
    assert_eq!(call!(overlays.0, SetOverlayTransformTrackedDeviceRelative(overlay, 64u32, &at(0.0, 0.1, 0.0)) -> i32), 19);
    assert_eq!(relative(&mut device, &mut place), 0);
    assert_eq!((device, place), (63, at(0.0, 0.1, 0.0)));
    assert_eq!(get!(overlays, GetOverlayTransformType(overlay) -> i32), 1);
    assert_eq!(call!(overlays.0, GetOverlayTransformAbsolute(overlay, &mut origin, &mut place) -> i32), 18);

    // What OpenVRX can't draw isn't accepted.
    assert_eq!(call!(overlays.0, SetOverlayTransformTrackedDeviceComponent(overlay, LEFT, c"tip".as_ptr()) -> i32), 23);
    assert_eq!(call!(overlays.0, SetOverlayTransformTrackedDeviceComponent(overlay, 64u32, c"tip".as_ptr()) -> i32), 19);
    assert_eq!(get!(overlays, GetOverlayTransformType(overlay) -> i32), 1);
    // No place at all.
    assert_eq!(call!(overlays.0, SetOverlayTransformAbsolute(overlay, 1i32, std::ptr::null::<Matrix34>()) -> i32), 20);
    assert_eq!(call!(overlays.0, SetOverlayTransformAbsolute(overlay, 1i32, &at(f32::NAN, 0.0, 0.0)) -> i32), 0);
    overlays.show(overlay);
    assert!(!state().visible, "nowhere to be seen");
}

#[test]
fn a_picture_for_one_eye_fills_its_view() {
    let test = TestRuntime::start();
    let library = Library::load();
    let game = library.start(OVERLAY).expect("VR starts");
    let overlays = Overlays::of(&game);
    let overlay = overlays.create("eye");
    let pixels = [255u8; 4 * 4 * 2];
    assert_eq!(call!(overlays.0, SetOverlayRaw(overlay, pixels.as_ptr(), 4u32, 2u32, 4u32) -> i32), 0);
    let projection = Projection { left: -1.0, right: 0.5, top: 0.75, bottom: -1.25 };
    assert_eq!(call!(overlays.0, SetOverlayTransformProjection(overlay, 1i32, &at(0.0, 1.5, 0.0), &projection, 1i32) -> i32), 0);
    overlays.show(overlay);
    let record = record(&test, "eye");
    let state = &record.state;
    assert_eq!(state.stereo, OverlayStereo::RightEye);
    let (place, _) = room(state.anchor);
    let middle = place.position() - Vec3::new(0.0, 1.5, 0.0);
    let size = [state.width_m, state.width_m * state.aspect([4, 2]).unwrap()];
    let [right, up] = size.map(|side| side / 2.0);
    let tangents = [middle.x - right, middle.x + right, middle.y + up, middle.y - up].map(|edge| edge / -middle.z);
    for (got, wanted) in tangents.into_iter().zip([-1.0, 0.5, 0.75, -1.25]) {
        assert!((got - wanted).abs() < 1e-4, "{tangents:?}");
    }
    assert_eq!(get!(overlays, GetOverlayTransformType(overlay) -> i32), 8);
    assert_eq!(call!(overlays.0, SetOverlayTransformProjection(overlay, 1i32, &at(0.0, 1.5, 0.0), &projection, 2i32) -> i32), 20);
}

#[test]
fn parts_of_an_overlay_stay_on_it() {
    let test = TestRuntime::start();
    let library = Library::load();
    let game = library.start(OVERLAY).expect("VR starts");
    let overlays = Overlays::of(&game);
    let parent = overlays.create("whole");
    let mut part = 0u64;
    assert_eq!(call!(overlays.0, CreateSubviewOverlay(parent, c"part".as_ptr(), c"A part".as_ptr(), &mut part) -> i32), 0);
    assert_eq!(get!(overlays, GetOverlayTransformType(part) -> i32), 9);
    assert_eq!(call!(overlays.0, CreateSubviewOverlay(5u64, c"other".as_ptr(), c"A part".as_ptr(), &mut part) -> i32), 11);
    let (_, part) = overlays.find("part");
    let pixels = vec![200u8; 4 * 200 * 100];
    assert_eq!(call!(overlays.0, SetOverlayRaw(parent, pixels.as_ptr(), 200u32, 100u32, 4u32) -> i32), 0);
    assert_eq!(call!(overlays.0, SetOverlayRaw(part, pixels.as_ptr(), 50u32, 20u32, 4u32) -> i32), 0);
    assert_eq!(call!(overlays.0, SetOverlayWidthInMeters(parent, 2.0f32) -> i32), 0);
    assert_eq!(call!(overlays.0, SetOverlayTransformAbsolute(parent, 1i32, &at(1.0, 1.0, -2.0)) -> i32), 0);
    assert_eq!(call!(overlays.0, SetSubviewPosition(part, 150.0f32, 10.0f32) -> i32), 0);
    overlays.show(part);
    assert!(!record(&test, "part").state.visible, "the whole isn't");
    overlays.show(parent);
    let state = record(&test, "part").state;
    assert!(state.visible);
    assert_eq!(state.width_m, 0.5);
    // Its right edge is the parent's; its middle is 20 of 100 pixels from
    // the top of a picture one metre high.
    let place = room(state.anchor).0.position();
    assert!(place.distance(Vec3::new(1.75, 1.3, -2.0)) < 1e-4, "{place}");
    assert!(state.sort_order > record(&test, "whole").state.sort_order);
    // It moves along.
    assert_eq!(call!(overlays.0, SetOverlayTransformAbsolute(parent, 1i32, &at(0.0, 0.0, 0.0)) -> i32), 0);
    let place = room(record(&test, "part").state.anchor).0.position();
    assert!(place.distance(Vec3::new(0.75, 0.3, 0.0)) < 1e-4, "{place}");
    assert_eq!(call!(overlays.0, SetSubviewPosition(parent, 0.0f32, 0.0f32) -> i32), 18);
    assert_eq!(call!(overlays.0, DestroyOverlay(parent) -> i32), 0);
    assert!(!record(&test, "part").state.visible);
}

/// A ray in the standing space.
fn hit(overlays: &Overlays, overlay: u64, source: [f32; 3], direction: [f32; 3]) -> Option<IntersectionResults> {
    let ray = IntersectionParams { source: Vector3(source), direction: Vector3(direction), origin: 1 };
    let mut results = IntersectionResults::default();
    call!(overlays.0, ComputeOverlayIntersection(overlay, &ray, &mut results) -> bool).then_some(results)
}

#[test]
fn rays_hit_what_the_user_sees() {
    let _test = TestRuntime::start();
    let library = Library::load();
    let game = library.start(OVERLAY).expect("VR starts");
    let overlays = Overlays::of(&game);
    let overlay = overlays.create("target");
    let pixels = [255u8; 4 * 2];
    assert_eq!(call!(overlays.0, SetOverlayRaw(overlay, pixels.as_ptr(), 2u32, 1u32, 4u32) -> i32), 0);
    assert_eq!(call!(overlays.0, SetOverlayWidthInMeters(overlay, 2.0f32) -> i32), 0);
    assert_eq!(call!(overlays.0, SetOverlayTransformAbsolute(overlay, 1i32, &at(0.0, 1.0, -3.0)) -> i32), 0);
    let ahead = [0.0, 0.0, -1.0];
    assert_eq!(hit(&overlays, overlay, [0.5, 1.25, 0.0], ahead), None, "it isn't shown");
    overlays.show(overlay);
    let results = hit(&overlays, overlay, [0.5, 1.25, 0.0], ahead).expect("a hit");
    assert!((results.distance - 3.0).abs() < 1e-5, "{results:?}");
    assert!((results.uv.0[0] - 0.75).abs() < 1e-5 && (results.uv.0[1] - 0.75).abs() < 1e-5, "{results:?}");
    assert!(Vec3::from_array(results.point.0).distance(Vec3::new(0.5, 1.25, -3.0)) < 1e-5);
    assert!(Vec3::from_array(results.normal.0).distance(Vec3::Z) < 1e-5);
    assert_eq!(hit(&overlays, overlay, [0.5, 1.6, 0.0], ahead), None, "above it");
    assert_eq!(hit(&overlays, overlay, [0.5, 1.25, -5.0], [0.0, 0.0, 1.0]), None, "from behind");

    // Only a part of it can be touched; the numbers are the program's.
    assert_eq!(call!(overlays.0, SetOverlayMouseScale(overlay, &Vector2([200.0, 100.0])) -> i32), 0);
    let mask = [MaskPrimitive { kind: 0, data: [0.0, 0.0, 100.0, 50.0] }];
    assert_eq!(call!(overlays.0, SetOverlayIntersectionMask(overlay, mask.as_ptr(), 1u32, 20u32) -> i32), 0);
    assert!(hit(&overlays, overlay, [-0.5, 1.25, 0.0], ahead).is_some(), "the upper left quarter");
    for outside in [[0.5, 1.25, 0.0], [-0.5, 0.75, 0.0]] {
        assert_eq!(hit(&overlays, overlay, outside, ahead), None, "{outside:?}");
    }
    let set_mask = |kind: i32, count: u32, size: u32| {
        let mask = [MaskPrimitive { kind, data: [0.0; 4] }; 33];
        call!(overlays.0, SetOverlayIntersectionMask(overlay, mask.as_ptr(), count, size) -> i32)
    };
    assert_eq!([set_mask(0, 33, 20), set_mask(5, 1, 20), set_mask(0, 1, 16)], [29, 30, 20]);
    assert_eq!(set_mask(0, 0, 20), 0);
    assert!(hit(&overlays, overlay, [0.5, 1.25, 0.0], ahead).is_some());

    // The place with mouse coordinates: from the lower left corner.
    let mut place = Matrix34::IDENTITY;
    let place_of = |x: f32, y: f32, place: &mut Matrix34| {
        call!(overlays.0, GetTransformForOverlayCoordinates(overlay, 1i32, Vector2([x, y]), place) -> i32)
    };
    assert_eq!(place_of(0.0, 0.0, &mut place), 0);
    assert!(place.position().distance(Vec3::new(-1.0, 0.5, -3.0)) < 1e-5, "{place:?}");
    assert_eq!(place_of(150.0, 100.0, &mut place), 0);
    assert!(place.position().distance(Vec3::new(0.5, 1.5, -3.0)) < 1e-5, "{place:?}");

    // On a curved one the rays end where the place is.
    assert_eq!(call!(overlays.0, SetOverlayCurvature(overlay, 0.25f32) -> i32), 0);
    assert_eq!(place_of(150.0, 75.0, &mut place), 0);
    let there = place.position();
    // A quarter of a circle that is 2 m long has this radius.
    let radius = 2.0 / std::f32::consts::FRAC_PI_2;
    let angle = 0.5 / radius;
    let expected = Vec3::new(radius * angle.sin(), 1.25, -3.0 + radius * (1.0 - angle.cos()));
    assert!(there.distance(expected) < 1e-4, "the edge comes closer: {there}");
    let eye = Vec3::new(0.0, 1.2, 0.0);
    let results = hit(&overlays, overlay, eye.to_array(), (there - eye).to_array()).expect("a hit");
    assert!((results.uv.0[0] - 0.75).abs() < 1e-4 && (results.uv.0[1] - 0.75).abs() < 1e-4, "{results:?}");
    let facing = Quat::from_rotation_y(0.0) * Vec3::from_array(results.normal.0);
    assert!(facing.x < -0.1, "it faces the middle");
}
