//! What a program draws arrives at the compositor: the right colours at the
//! right place.
//!
//! The scenes that take a [`Drawing`] are played with every graphics API,
//! see [`super::apis`].

use openvrx_ipc::shared::{
    Layer, Placement, LAYER_BLEND, LAYER_CYLINDER, LAYER_DEPTH, LAYER_EQUIRECT, LAYER_HEAD_LOCKED, LAYER_PROJECTION, LAYER_QUAD,
    LAYER_UNPREMULTIPLIED,
};
use openvrx_openxr::sys::*;

use crate::app::{layer, link, placement, pose, same_pose, App, Canvas, Wants};
use crate::host::{play, Setup};
use crate::painter::{Drawing, Part};
use crate::world::{Limits, Motion, World, HEADSET};

/// Two pictures in two slices, each with another upper and lower half.
const HALVES: [[[f32; 4]; 2]; 2] = [[[1.0, 0.0, 0.0, 1.0], [0.0, 1.0, 0.0, 1.0]], [[0.0, 0.0, 1.0, 1.0], [0.5, 1.0, 1.0, 1.0]]];
/// What the bytes of these colours are in a gamma-encoded format.
const BYTES: [[[u8; 4]; 2]; 2] = [[[255, 0, 0, 255], [0, 255, 0, 255]], [[0, 0, 255, 255], [188, 255, 255, 255]]];
/// What is outside of the part of an image that is shown.
const ELSEWHERE: [f32; 4] = [1.0, 0.0, 1.0, 1.0];

/// Corners and the middle of the upper and lower half of a picture.
const UPPER: [[f32; 2]; 3] = [[0.0, 0.0], [1.0, 0.0], [0.5, 0.25]];
const LOWER: [[f32; 2]; 3] = [[0.0, 1.0], [1.0, 1.0], [0.5, 0.75]];

/// Fails unless the halves of a view show these bytes.
#[track_caller]
fn shows_halves(world: &World, canvas: &Canvas, shown: &Layer, eye: usize, bytes: [[u8; 4]; 2]) {
    for (places, bytes) in [(UPPER, bytes[0]), (LOWER, bytes[1])] {
        for place in places {
            assert_eq!(canvas.seen_at(world, &shown.views[eye], place), bytes, "view {eye}, at {place:?}");
        }
    }
}

fn tangents(fov: XrFovf) -> [f32; 4] {
    [fov.angle_left, fov.angle_right, fov.angle_up, fov.angle_down].map(f32::tan)
}

/// Two lists of numbers that differ by less than rounding makes.
#[track_caller]
fn same_numbers(found: &[f32], wanted: &[f32], what: &str) {
    let same = found.len() == wanted.len() && found.iter().zip(wanted).all(|(a, b)| a == b || (a - b).abs() <= 1e-4 * b.abs().max(1.0));
    assert!(same, "{what}: {found:?} instead of {wanted:?}");
}

/// A program draws both eyes into the slices of one swapchain, and does it
/// right with every API: colours, rows, poses, fields of view.
pub fn both_eyes(world: &World, drawing: Drawing) {
    let mut app = App::focused(&Wants::default(), drawing);
    let canvas = app.canvas([64, 48, 2]);
    let space = app.space(XR_REFERENCE_SPACE_TYPE_LOCAL);
    let stage = app.space(XR_REFERENCE_SPACE_TYPE_STAGE);
    for _ in 0..5 {
        app.poll();
        let frame = app.begin_frame();
        assert_eq!(frame.should_render, XR_TRUE);
        let (_, views) = app.eyes(space, frame.predicted_display_time);
        let [upper, lower] = app.halves(&canvas);
        let parts = [0, 1].map(|eye| [(eye, upper, HALVES[eye as usize][0]), (eye, lower, HALVES[eye as usize][1])]);
        app.paint(&canvas, parts.as_flattened());
        let eyes = [0, 1].map(|eye: usize| XrCompositionLayerProjectionView {
            pose: views[eye].pose,
            fov: views[eye].fov,
            sub_image: canvas.sub_image(eye as u32),
            ..Default::default()
        });
        let projection = XrCompositionLayerProjection { space, view_count: 2, views: eyes.as_ptr(), ..Default::default() };
        app.end_frame(&frame, &[layer(&projection)]);

        let arrived = world.frame(frame.predicted_display_time);
        let [shown] = arrived.layers() else { panic!("{} layers arrived", arrived.layer_count) };
        assert_eq!((shown.kind, shown.flags, shown.eye, shown.color_scale), (LAYER_PROJECTION, 0, 0, [1.0; 4]));
        // The stage of the made-up room is where its coordinates begin.
        let (_, real) = app.eyes(stage, frame.predicted_display_time);
        for eye in 0..2 {
            same_pose(&shown.views[eye].pose, &placement(&real[eye].pose), "an eye");
            same_numbers(&shown.views[eye].fov, &tangents(views[eye].fov), "what it sees");
            shows_halves(world, &canvas, shown, eye, BYTES[eye]);
        }
        let [left, right] = [0, 1].map(|eye| Placement::translation(&shown.views[eye].pose));
        assert!((left.distance(right) - 0.063).abs() < 1e-4 && (left.y - 1.7).abs() < 1e-4, "{left} and {right}");
    }
    app.leave();
}

/// Both eyes side by side in one image that is larger than they are, as
/// older engines do it, and a picture in front of the world that covers a
/// part of another one.
pub fn parts_of_images(world: &World, drawing: Drawing) {
    let mut app = App::focused(&Wants::default(), drawing);
    let wide = app.canvas([160, 64, 1]);
    let sheet = app.canvas([64, 64, 3]);
    let (local, head) = (app.space(XR_REFERENCE_SPACE_TYPE_LOCAL), app.space(XR_REFERENCE_SPACE_TYPE_VIEW));
    app.poll();
    let frame = app.begin_frame();
    let (_, views) = app.eyes(local, frame.predicted_display_time);
    // x, y, width, height: neither begins at a corner.
    let rects = [[8, 16, 64, 40], [80, 4, 72, 60]];
    let halves = |[x, y, width, height]: [u32; 4]| {
        let (first, second) = ([x, y, width, height / 2], [x, y + height / 2, width, height / 2]);
        if app.painter().is_bottom_up() {
            [second, first]
        } else {
            [first, second]
        }
    };
    let mut parts = vec![(0, [0, 0, 160, 64], ELSEWHERE)];
    for eye in 0..2 {
        parts.extend(halves(rects[eye]).iter().zip(HALVES[eye]).map(|(rect, colour)| (0, *rect, colour)));
    }
    app.paint(&wide, &parts);
    let part = [4, 24, 20, 30];
    let mut parts = vec![(2, [0, 0, 64, 64], ELSEWHERE)];
    parts.extend(halves(part).iter().zip(HALVES[1]).map(|(rect, colour)| (2, *rect, colour)));
    app.paint(&sheet, &parts);

    let eyes = [0, 1].map(|eye: usize| XrCompositionLayerProjectionView {
        pose: views[eye].pose,
        fov: views[eye].fov,
        sub_image: wide.part_of(0, rects[eye]),
        ..Default::default()
    });
    let projection = XrCompositionLayerProjection { space: local, view_count: 2, views: eyes.as_ptr(), ..Default::default() };
    let place = pose([0.1, -0.2, -1.5], glam::Quat::from_rotation_y(0.3));
    let quad = XrCompositionLayerQuad {
        layer_flags: XR_COMPOSITION_LAYER_BLEND_TEXTURE_SOURCE_ALPHA_BIT,
        space: head,
        eye_visibility: XR_EYE_VISIBILITY_RIGHT,
        sub_image: sheet.part_of(2, part),
        pose: place,
        size: XrExtent2Df { width: 0.5, height: 0.75 },
        ..Default::default()
    };
    app.end_frame(&frame, &[layer(&projection), layer(&quad)]);

    let arrived = world.frame(frame.predicted_display_time);
    let [eyes, sign] = arrived.layers() else { panic!("{} layers arrived", arrived.layer_count) };
    for (eye, colour) in BYTES.into_iter().enumerate() {
        shows_halves(world, &wide, eyes, eye, colour);
        assert_eq!(eyes.views[eye].image.slice, 0);
    }
    assert_eq!((sign.kind, sign.flags, sign.eye), (LAYER_QUAD, LAYER_BLEND | LAYER_HEAD_LOCKED, 2));
    assert_eq!((sign.size, sign.views[0].image.slice), ([0.5, 0.75], 2));
    same_pose(&sign.placement, &placement(&place), "a sign that stays with the head");
    shows_halves(world, &sheet, sign, 0, BYTES[1]);
    app.leave();
}

/// What is drawn for a space that belongs to the head stays in front of it:
/// the compositor doesn't turn it when the head moves on.
#[test]
fn eyes_can_stay_with_the_head() {
    play(Setup::default(), |world| {
        // In this world everything is half as large.
        world.set_limits(Limits { world_scale: 0.5, field_of_view: 1.0, render_scale: 1.0, frame_rate_cap: 0.0 });
        world.set_motion(HEADSET, Motion::at([0.5, 1.5, -0.2]).turned(glam::Quat::from_rotation_y(1.0)));
        let mut app = App::focused(&Wants::default(), Drawing::Direct3D11);
        let canvas = app.canvas([32, 32, 2]);
        app.paint(&canvas, &[(0, [0, 0, 32, 32], HALVES[0][0]), (1, [0, 0, 32, 32], HALVES[1][0])]);
        let tilt = glam::Quat::from_rotation_x(0.2);
        let head = app.space_at(XR_REFERENCE_SPACE_TYPE_VIEW, pose([0.0, 0.1, 0.0], tilt));
        app.poll();
        let frame = app.begin_frame();
        let (_, views) = app.eyes(head, frame.predicted_display_time);
        let eyes = [0, 1].map(|eye: usize| XrCompositionLayerProjectionView {
            pose: views[eye].pose,
            fov: views[eye].fov,
            sub_image: canvas.sub_image(eye as u32),
            ..Default::default()
        });
        let projection = XrCompositionLayerProjection { space: head, view_count: 2, views: eyes.as_ptr(), ..Default::default() };
        app.end_frame(&frame, &[layer(&projection)]);
        let arrived = world.frame(frame.predicted_display_time);
        let [shown] = arrived.layers() else { panic!("{} layers arrived", arrived.layer_count) };
        assert_eq!((shown.kind, shown.flags), (LAYER_PROJECTION, LAYER_HEAD_LOCKED));
        for (view, side) in shown.views.iter().zip([-1.0, 1.0]) {
            // Where the eyes are in a real head.
            same_pose(&view.pose, &Placement::new(glam::Vec3::X * 0.0315 * side, glam::Quat::IDENTITY), "an eye");
        }
        app.leave();
    });
}

/// Every shape a picture can have, where it belongs in the room.
#[test]
fn every_shape_of_layer_arrives() {
    play(Setup::default(), |world| {
        let extensions = [
            "XR_KHR_composition_layer_cylinder",
            "XR_KHR_composition_layer_equirect",
            "XR_KHR_composition_layer_equirect2",
            "XR_KHR_composition_layer_color_scale_bias",
        ];
        let mut app = App::focused(&Wants { extensions: &extensions, ..Default::default() }, Drawing::Direct3D11);
        let canvas = app.canvas([32, 16, 1]);
        let (local, stage) = (app.space(XR_REFERENCE_SPACE_TYPE_LOCAL), app.space(XR_REFERENCE_SPACE_TYPE_STAGE));
        let [upper, lower] = app.halves(&canvas);
        app.paint(&canvas, &[(0, upper, HALVES[0][0]), (0, lower, HALVES[0][1])]);
        app.poll();
        let frame = app.begin_frame();
        let place = pose([0.3, 0.2, -2.0], glam::Quat::from_euler(glam::EulerRot::YXZ, 0.4, -0.2, 0.1));
        let tint = XrCompositionLayerColorScaleBiasKHR {
            color_scale: XrColor4f { r: 0.5, g: 1.0, b: 1.0, a: 0.75 },
            color_bias: XrColor4f { r: 0.1, g: 0.0, b: -0.1, a: 0.0 },
            ..Default::default()
        };
        let cylinder = XrCompositionLayerCylinderKHR {
            next: link(&tint),
            layer_flags: XR_COMPOSITION_LAYER_BLEND_TEXTURE_SOURCE_ALPHA_BIT | XR_COMPOSITION_LAYER_UNPREMULTIPLIED_ALPHA_BIT,
            space: local,
            eye_visibility: XR_EYE_VISIBILITY_LEFT,
            sub_image: canvas.sub_image(0),
            pose: place,
            radius: 2.5,
            central_angle: 1.25,
            aspect_ratio: 2.0,
            ..Default::default()
        };
        let sphere = XrCompositionLayerEquirect2KHR {
            space: local,
            sub_image: canvas.sub_image(0),
            pose: place,
            radius: 0.0,
            central_horizontal_angle: 3.0,
            upper_vertical_angle: 1.0,
            lower_vertical_angle: -0.5,
            ..Default::default()
        };
        // The whole picture all around, as 360 degree photos are shown.
        let around = XrCompositionLayerEquirectKHR {
            space: local,
            sub_image: canvas.sub_image(0),
            pose: place,
            radius: 5.0,
            scale: XrVector2f { x: 1.0, y: 1.0 },
            ..Default::default()
        };
        app.end_frame(&frame, &[layer(&around), layer(&sphere), layer(&cylinder)]);

        let arrived = world.frame(frame.predicted_display_time);
        let [whole, part, curved] = arrived.layers() else { panic!("{} layers arrived", arrived.layer_count) };
        let (origin, _) = app.locate(local, stage, frame.predicted_display_time);
        let real = placement(&origin.pose).then(&placement(&place));
        for shown in [part, curved] {
            same_pose(&shown.placement, &real, "a layer");
        }
        for shown in [whole, part, curved] {
            shows_halves(world, &canvas, shown, 0, BYTES[0]);
        }
        assert_eq!((curved.kind, curved.flags, curved.eye), (LAYER_CYLINDER, LAYER_BLEND | LAYER_UNPREMULTIPLIED, 1));
        assert_eq!(curved.shape, [2.5, 1.25, 2.0, 0.0]);
        assert_eq!((curved.color_scale, curved.color_bias), ([0.5, 1.0, 1.0, 0.75], [0.1, 0.0, -0.1, 0.0]));
        assert_eq!((part.kind, part.flags, part.eye, part.color_scale), (LAYER_EQUIRECT, 0, 0, [1.0; 4]));
        assert_eq!(part.shape, [1000.0, 3.0, 1.0, -0.5], "a radius of 0 means infinitely far away");
        let half = std::f32::consts::FRAC_PI_2;
        same_numbers(&whole.shape, &[5.0, 4.0 * half, half, -half], "a whole sphere");
        same_numbers(&whole.placement.position, &real.position, "its centre");
        assert_eq!(whole.kind, LAYER_EQUIRECT);
        app.leave();
    });
}

/// Depth comes along with the colours, with the distances it stands for.
pub fn depth(world: &World, drawing: Drawing) {
    let mut app = App::focused(&Wants { extensions: &["XR_KHR_composition_layer_depth"], ..Default::default() }, drawing);
    let colours = app.canvas([64, 48, 2]);
    let depths = app.create(&app.canvas_info([64, 48, 2], app.painter().depth_format()));
    let space = app.space(XR_REFERENCE_SPACE_TYPE_LOCAL);
    // Minimum, maximum, near and far, and the distances of 0 and 1.
    let ranges = [
        ([0.0, 1.0, 0.1, 100.0], [0.1, 100.0]),
        // Reversed without an end, as modern engines draw.
        ([0.0, 1.0, f32::INFINITY, 0.05], [f32::INFINITY, 0.05]),
        ([0.0, 1.0, 50.0, 0.2], [50.0, 0.2]),
    ];
    for ([min_depth, max_depth, near_z, far_z], distances) in ranges {
        app.poll();
        let frame = app.begin_frame();
        let (_, views) = app.eyes(space, frame.predicted_display_time);
        app.paint(&colours, &[(0, [0, 0, 64, 48], HALVES[0][0]), (1, [0, 0, 64, 48], HALVES[0][1])]);
        let index = app.acquire(&depths);
        for slice in 0..2 {
            let part = Part { image: depths.images[index as usize], format: depths.format, slice, mip: 0, rect: [0, 0, 64, 48] };
            app.painter().fill_depth(&part, 0.5);
        }
        app.release(&depths);
        let infos = [0, 1].map(|eye| XrCompositionLayerDepthInfoKHR {
            sub_image: depths.sub_image(eye),
            min_depth,
            max_depth,
            near_z,
            far_z,
            ..Default::default()
        });
        let eyes = [0, 1].map(|eye: usize| XrCompositionLayerProjectionView {
            next: link(&infos[eye]),
            pose: views[eye].pose,
            fov: views[eye].fov,
            sub_image: colours.sub_image(eye as u32),
            ..Default::default()
        });
        let projection = XrCompositionLayerProjection { space, view_count: 2, views: eyes.as_ptr(), ..Default::default() };
        app.end_frame(&frame, &[layer(&projection)]);
        let arrived = world.frame(frame.predicted_display_time);
        let shown = &arrived.layers()[0];
        assert_eq!((shown.flags, arrived.layer_count), (LAYER_DEPTH, 1));
        for eye in 0..2 {
            let view = &shown.views[eye];
            same_numbers(&[view.depth_near, view.depth_far], &distances, "the distances of 0 and 1");
            assert_eq!((view.depth.slice, view.image.slice), (eye as u32, eye as u32));
            assert!(view.depth.swapchain != view.image.swapchain && view.depth.swapchain != 0);
        }
    }
    app.leave();
}

#[test]
fn a_frame_may_be_empty() {
    play(Setup::default(), |world| {
        let mut app = App::focused(&Wants::default(), Drawing::Direct3D11);
        let frame = app.begin_frame();
        app.end_frame(&frame, &[]);
        assert_eq!(world.frame(frame.predicted_display_time).layer_count, 0);
        // A layer that has no size isn't an error, and isn't shown either.
        let (canvas, space) = (app.canvas([8, 8, 1]), app.space(XR_REFERENCE_SPACE_TYPE_LOCAL));
        app.paint(&canvas, &[(0, [0, 0, 8, 8], ELSEWHERE)]);
        let frame = app.begin_frame();
        let quad = XrCompositionLayerQuad { space, sub_image: canvas.sub_image(0), pose: XrPosef::IDENTITY, ..Default::default() };
        app.end_frame(&frame, &[layer(&quad)]);
        assert_eq!(world.frame(frame.predicted_display_time).layer_count, 0);
        app.poll();
        app.leave();
    });
}
