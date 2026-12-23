//! Images of programs: where they are and what colours they have.

use std::f32::consts::{FRAC_PI_2, PI, TAU};

use glam::{Quat, Vec3};
use openvrx_core::display::Fov;
use openvrx_ipc::shared::Placement;

use super::bench::{byte, close, facing, light, Bench, FOV, MIDDLE, SIDE};
use crate::gpu::AdapterChoice;
use crate::renderer::picture::{Drawn, Look, Sampled, Shape};

/// A small white square on black, its middle at this pixel corner.
fn dot(bench: &Bench, x: u32, y: u32) -> Sampled {
    bench.encoded([SIDE, SIDE], |u, v| if (x - 2..x + 2).contains(&u) && (y - 2..y + 2).contains(&v) { [255; 4] } else { [0, 0, 0, 255] })
}

/// Colours that differ from texel to texel.
fn confetti(x: u32, y: u32) -> [u8; 4] {
    let n = (x * 7919 + y * 104_729) ^ (x * y * 31);
    [n as u8, (n >> 8) as u8, (n >> 3) as u8, 255]
}

fn as_it_is(bench: &mut Bench) {
    let pose = Placement::new(Vec3::new(0.3, 1.7, -2.0), Quat::from_euler(glam::EulerRot::YXZ, 1.1, -0.4, 0.2));
    bench.look(pose);
    let image = bench.encoded([SIDE, SIDE], confetti);
    bench.picture.world.push(Bench::view(image, pose));
    for eye in bench.draw() {
        for y in 0..SIDE {
            for x in 0..SIDE {
                assert_eq!(eye.at(x, y), confetti(x, y)[..3], "at {x}, {y}");
            }
        }
    }
}

#[test]
fn an_image_for_this_very_pose_keeps_every_number() {
    as_it_is(&mut Bench::new());
}

#[test]
fn the_graphics_card_keeps_every_number_too() {
    match Bench::on(AdapterChoice::First, super::bench::display()) {
        Ok(mut bench) => as_it_is(&mut bench),
        Err(e) => eprintln!("skipped: there is no graphics card to draw with ({e})"),
    }
}

/// As in a Valve Index: the panels are turned outwards, programs draw as if
/// they weren't, and what is far ahead has to be in the same direction for
/// both eyes.
#[test]
fn a_straight_picture_is_turned_for_panels_that_are_not() {
    let turn = 5.0f32.to_radians();
    let mut geometry = super::bench::display();
    geometry.straight_cameras = true;
    for (eye, side) in geometry.eyes.iter_mut().zip([1.0, -1.0]) {
        eye.eye_to_head = facing(side * turn, 0.0).rows();
    }
    let mut bench = Bench::with(geometry.clone());
    let head = facing(0.3, -0.1);
    bench.picture.eyes = Some(crate::renderer::plan::eyes_of(&geometry, &head));
    for eye in 0..2 {
        let camera = geometry.camera(eye);
        // A white dot straight ahead of the head, in the picture a program
        // draws with the view it is given.
        let across = |x: f32, from: f32, to: f32| ((x - from) / (to - from) * SIDE as f32).round() as u32;
        let image = dot(&bench, across(0.0, camera.fov.left, camera.fov.right), across(0.0, camera.fov.up, camera.fov.down));
        let drawn_for = head.then(&Placement::from_rows(&camera.eye_to_head));
        bench.picture.world.push(Drawn { eye: Some(eye), shape: Shape::View { fov: camera.fov, drawn_for }, ..Bench::view(image, drawn_for) });
    }
    for (eye, side) in bench.draw().iter().zip([1.0, -1.0]) {
        let [x, y] = eye.center().expect("the dot is seen");
        // The left panel looks to the left, so ahead is on its right.
        let expected = MIDDLE + side * MIDDLE * turn.tan();
        assert!((x - expected).abs() < 1.0 && (y - MIDDLE).abs() < 1.0, "{x}, {y} instead of {expected}, {MIDDLE}");
    }
}

#[test]
fn turning_the_head_moves_the_image_by_the_right_number_of_pixels() {
    let mut bench = Bench::new();
    let image = dot(&bench, 100, 100);
    bench.picture.world.push(Bench::view(image, Placement::default()));
    // To the left and to the right, up and down.
    for (yaw, pitch) in [(0.05f32, 0.0f32), (-0.2, 0.0), (0.0, 0.1), (0.0, -0.3)] {
        bench.look(facing(yaw, pitch));
        let expected = [MIDDLE + MIDDLE * yaw.tan(), MIDDLE + MIDDLE * pitch.tan()];
        for eye in bench.draw() {
            let found = eye.center().expect("the dot is in view");
            assert!((found[0] - expected[0]).abs() < 0.06 && (found[1] - expected[1]).abs() < 0.06, "{found:?}, not {expected:?}");
        }
    }
}

#[test]
fn any_pose_shows_a_point_in_the_direction_it_was_drawn_in() {
    let mut bench = Bench::new();
    let image = dot(&bench, 60, 130);
    let drawn_for = facing(0.4, -0.3);
    bench.picture.world.push(Bench::view(image, drawn_for));
    let now = Placement::new(Vec3::new(1.0, 2.0, 3.0), Quat::from_euler(glam::EulerRot::YXZ, 0.3, -0.2, 0.15));
    bench.look(now);
    // The dot's direction in the room, seen by the turned eye.
    let seen = now.rotation().inverse() * drawn_for.rotation() * Vec3::new(-0.4, -0.3, -1.0);
    let expected = [MIDDLE - MIDDLE * seen.x / seen.z, MIDDLE + MIDDLE * seen.y / seen.z];
    let found = bench.draw()[0].center().expect("the dot is in view");
    assert!((found[0] - expected[0]).abs() < 0.1 && (found[1] - expected[1]).abs() < 0.1, "{found:?}, not {expected:?}");
}

#[test]
fn a_narrower_view_keeps_its_place_and_leaves_the_rest_black() {
    let mut bench = Bench::new();
    let narrow = Fov { left: -0.5, right: 0.4, up: 0.3, down: -0.6 };
    let mut layer = Bench::view(bench.plain([200, 100, 50, 255]), Placement::default());
    layer.shape = Shape::View { fov: narrow, drawn_for: Placement::default() };
    bench.picture.world.push(layer);
    let [eye, _] = bench.draw();
    assert_eq!(eye.row_span(100), Some((50, 139)));
    assert_eq!(eye.column_span(100), Some((70, 159)));
    assert_eq!(eye.at(100, 100), [200, 100, 50]);
}

#[test]
fn what_is_behind_the_head_is_not_seen() {
    let mut bench = Bench::new();
    let image = bench.plain([255; 4]);
    bench.picture.world.push(Bench::view(image, Placement::default()));
    bench.look(facing(PI, 0.0));
    assert_eq!(bench.draw()[0].lit(), 0);
    // Half a turn to the side there is still a part of it.
    bench.look(facing(FRAC_PI_2 * 0.9, 0.0));
    let (first, last) = bench.draw()[0].row_span(100).expect("the edge of the image");
    assert!(first > 100 && last == SIDE - 1, "{first} to {last}");
}

#[test]
fn blending_adds_up_light_not_numbers() {
    let mut bench = Bench::new();
    let back = [90u8, 160, 30];
    let front = [200u8, 40, 120, 128];
    let alpha = 128.0 / 255.0;
    let base = Bench::view(bench.plain([back[0], back[1], back[2], 255]), Placement::default());
    let over = Bench::view(bench.plain(front), Placement::default());
    let mut check = |look: Look, expected: &dyn Fn(usize) -> f32| {
        bench.picture.world = vec![base.clone(), Drawn { look, ..over.clone() }];
        let wanted = [0, 1, 2].map(|i| byte(expected(i)));
        close(bench.draw()[0].at(100, 100), wanted, 1);
    };
    let (f, b) = (|i: usize| light(front[i]), |i: usize| light(back[i]));
    // The colours are multiplied by alpha already.
    check(Look::default(), &|i| f(i) + b(i) * (1.0 - alpha));
    // They aren't yet.
    check(Look { straight: true, ..Look::default() }, &|i| f(i) * alpha + b(i) * (1.0 - alpha));
    // Alpha means nothing.
    check(Look { opaque: true, ..Look::default() }, &|i| f(i));
    check(Look { opaque: true, straight: true, ..Look::default() }, &|i| f(i));
    // Seen through.
    check(Look { straight: true, opacity: 0.25, ..Look::default() }, &|i| f(i) * alpha * 0.25 + b(i) * (1.0 - alpha * 0.25));
    // Scaled and shifted before anything else happens to it.
    let (scale, bias) = ([0.5, 1.0, 0.25, 0.5], [0.1, 0.0, 0.2, 0.25]);
    check(Look { straight: true, scale, bias, ..Look::default() }, &|i| {
        let a = alpha * 0.5 + 0.25;
        (f(i) * scale[i] + bias[i]) * a + b(i) * (1.0 - a)
    });
}

#[test]
fn images_can_be_upside_down_and_have_parts_shown() {
    let mut bench = Bench::new();
    let quarters = |x: u32, y: u32| match (x < 4, y < 4) {
        (true, true) => [255, 0, 0, 255],
        (false, true) => [0, 255, 0, 255],
        (true, false) => [0, 0, 255, 255],
        (false, false) => [255, 255, 255, 255],
    };
    let image = bench.encoded([8, 8], quarters);
    let look = |bounds| Look { bounds, opaque: true, ..Look::default() };
    let mut layer = Bench::view(image, Placement::default());
    let mut corners = |bounds| {
        layer.look = look(bounds);
        bench.picture.world = vec![layer.clone()];
        let [eye, _] = bench.draw();
        [eye.at(10, 10), eye.at(190, 10), eye.at(10, 190), eye.at(190, 190)]
    };
    let (red, green, blue, white) = ([255, 0, 0], [0, 255, 0], [0, 0, 255], [255, 255, 255]);
    assert_eq!(corners([0.0, 0.0, 1.0, 1.0]), [red, green, blue, white]);
    assert_eq!(corners([0.0, 1.0, 1.0, 0.0]), [blue, white, red, green]);
    // One quarter only, and nothing of its neighbours at the edges.
    assert_eq!(corners([0.5, 0.0, 1.0, 0.5]), [green; 4]);
}

#[test]
fn gamma_encoded_numbers_mean_the_same_with_and_without_a_view_that_knows() {
    let mut bench = Bench::new();
    let mut untold = bench.untold([SIDE, SIDE], confetti);
    untold.encoded = true;
    bench.picture.world.push(Bench::view(untold, Placement::default()));
    let [eye, _] = bench.draw();
    for (x, y) in [(0, 0), (17, 93), (111, 42), (199, 199), (63, 150)] {
        let [r, g, b, _] = confetti(x, y);
        close(eye.at(x, y), [r, g, b], 1);
    }
    // Numbers that mean light are shown as that much light.
    let linear = bench.untold([4, 4], |_, _| [128, 64, 10, 255]);
    bench.picture.world = vec![Bench::view(linear, Placement::default())];
    close(bench.draw()[0].at(50, 50), [128u8, 64, 10].map(|c| byte(f32::from(c) / 255.0)), 1);
}

#[test]
fn a_panel_covers_exactly_its_pixels() {
    let mut bench = Bench::new();
    // One metre wide and half a metre high, two metres away: 50 by 25 pixels.
    let panel = Bench::panel(bench.plain([10, 200, 70, 255]), [0.5, 0.25, -2.0], [1.0, 0.5]);
    bench.picture.world.push(panel);
    for eye in bench.draw() {
        assert_eq!(eye.row_span(90), Some((100, 149)));
        assert_eq!(eye.column_span(120), Some((75, 99)));
        assert_eq!(eye.at(120, 90), [10, 200, 70]);
        assert_eq!(eye.lit(), 50 * 25);
    }
}

#[test]
fn a_panel_shows_its_picture_upright_and_its_back_mirrored() {
    let mut bench = Bench::new();
    let image = bench.encoded([2, 2], |x, y| match (x, y) {
        (0, 0) => [255, 0, 0, 255],
        (1, 0) => [0, 255, 0, 255],
        (0, 1) => [0, 0, 255, 255],
        _ => [255, 255, 255, 255],
    });
    bench.picture.world.push(Bench::panel(image, [0.0, 0.0, -1.0], [1.0, 1.0]));
    let corners = |bench: &Bench| {
        let [eye, _] = bench.draw();
        [eye.at(55, 55), eye.at(145, 55), eye.at(55, 145), eye.at(145, 145)]
    };
    let (red, green, blue, white) = ([255, 0, 0], [0, 255, 0], [0, 0, 255], [255, 255, 255]);
    assert_eq!(corners(&bench), [red, green, blue, white]);
    // From behind.
    bench.look(Placement::new(Vec3::new(0.0, 0.0, -2.0), Quat::from_rotation_y(PI)));
    assert_eq!(corners(&bench), [green, red, white, blue]);
}

#[test]
fn a_bent_panel_comes_towards_the_viewer_at_its_sides() {
    let mut bench = Bench::new();
    let (width, radius) = (2.0f32, 1.5f32);
    let mut panel = Bench::panel(bench.plain([255; 4]), [0.0, 0.0, -2.5], [width, 0.4]);
    let Shape::Panel { placement, size, .. } = panel.shape else { unreachable!() };
    panel.shape = Shape::Panel { placement, size, bend: 1.0 / radius, tilt: 0.0 };
    bench.picture.world.push(panel);
    let [eye, _] = bench.draw();
    let angle = width / 2.0 / radius;
    let (x, z) = (radius * angle.sin(), -2.5 + radius - radius * angle.cos());
    let expected = MIDDLE * x / -z;
    let (first, last) = eye.row_span(100).expect("the panel");
    assert!((MIDDLE - first as f32 - expected).abs() < 1.0 && (last as f32 + 1.0 - MIDDLE - expected).abs() < 1.0, "{first} to {last}, {expected}");
    // Its sides are closer, so they look higher than its middle.
    let (middle, side) = (eye.column_light(100), eye.column_light(last - 1));
    assert!((middle - 16.0).abs() < 0.1, "{middle}");
    assert!((side - 0.4 / -z * MIDDLE).abs() < 0.2, "{side}");
}

#[test]
fn a_closed_cylinder_goes_all_the_way_round() {
    let mut bench = Bench::new();
    let image = bench.encoded([64, 4], |x, _| if x < 32 { [255, 0, 0, 255] } else { [0, 255, 0, 255] });
    let radius = 2.0;
    let mut panel = Bench::panel(image, [0.0, 0.0, -radius], [TAU * radius, 1.0]);
    let Shape::Panel { placement, size, .. } = panel.shape else { unreachable!() };
    panel.shape = Shape::Panel { placement, size, bend: 1.0 / radius, tilt: 0.0 };
    bench.picture.world.push(panel);
    // Ahead is the middle of the picture, behind its edges meet.
    for (yaw, left, right) in [(0.0, [255, 0, 0], [0, 255, 0]), (PI, [0, 255, 0], [255, 0, 0])] {
        bench.look(facing(yaw, 0.0));
        let [eye, _] = bench.draw();
        assert_eq!((eye.at(60, 100), eye.at(140, 100)), (left, right), "looking at {yaw}");
        assert_eq!(eye.row_span(100), Some((0, SIDE - 1)), "there is no seam");
    }
}

#[test]
fn a_panel_is_tilted_before_it_is_bent() {
    let mut bench = Bench::new();
    let mut panel = Bench::panel(bench.plain([255; 4]), [0.0, 0.0, -2.0], [1.0, 1.0]);
    let Shape::Panel { placement, size, .. } = panel.shape else { unreachable!() };
    let tilt = 0.5f32;
    panel.shape = Shape::Panel { placement, size, bend: 0.0, tilt };
    bench.picture.world.push(panel);
    let [eye, _] = bench.draw();
    // The top leans towards the viewer, so it is wider and higher up.
    let (top, bottom) = eye.column_span(100).expect("the panel");
    let height = |side: f32| MIDDLE * 0.5 * tilt.cos() / (2.0 - side * 0.5 * tilt.sin());
    assert!((MIDDLE - top as f32 - height(1.0)).abs() < 1.0 && (bottom as f32 + 1.0 - MIDDLE - height(-1.0)).abs() < 1.0, "{top} to {bottom}");
    let wide = |y: u32| eye.row_span(y).map(|(a, b)| b + 1 - a).expect("the panel");
    assert!(wide(top + 2) > wide(bottom - 2) + 5);
}

#[test]
fn a_sphere_shows_directions_where_they_are() {
    let mut bench = Bench::new();
    // A picture of everything; a dot 30 degrees to the right and 20 up.
    let (across, up) = (30f32.to_radians(), 20f32.to_radians());
    let image = bench.encoded([720, 360], |x, y| if (418..422).contains(&x) && (138..142).contains(&y) { [255; 4] } else { [0, 0, 0, 255] });
    let sphere = |radius, across, upper, lower| Drawn {
        eye: None,
        image: image.clone(),
        look: Look { opaque: true, ..Look::default() },
        shape: Shape::Sphere { placement: Placement::default(), radius, across, upper, lower },
    };
    bench.picture.world = vec![sphere(0.0, TAU, FRAC_PI_2, -FRAC_PI_2)];
    let direction = |eye: Vec3, radius: f32| {
        let on_it = Vec3::new(across.sin() * up.cos(), up.sin(), -across.cos() * up.cos()) * radius - eye;
        [MIDDLE - MIDDLE * on_it.x / on_it.z, MIDDLE + MIDDLE * on_it.y / on_it.z]
    };
    let near = |found: Option<[f32; 2]>, expected: [f32; 2]| {
        let found = found.expect("the dot is in view");
        assert!((found[0] - expected[0]).abs() < 0.3 && (found[1] - expected[1]).abs() < 0.3, "{found:?}, not {expected:?}");
    };
    near(bench.draw()[0].center(), direction(Vec3::ZERO, 1.0));
    // Infinitely far away: walking changes nothing.
    let aside = Vec3::new(0.5, 0.2, 0.3);
    bench.look(Placement::new(aside, Quat::IDENTITY));
    near(bench.draw()[0].center(), direction(Vec3::ZERO, 1.0));
    // Two metres away it does.
    bench.picture.world = vec![sphere(2.0, TAU, FRAC_PI_2, -FRAC_PI_2)];
    near(bench.draw()[0].center(), direction(aside, 2.0));
}

#[test]
fn a_part_of_a_sphere_ends_where_it_should() {
    let mut bench = Bench::new();
    let image = bench.plain([255; 4]);
    let (across, upper, lower) = (40f32.to_radians(), 10f32.to_radians(), -25f32.to_radians());
    let shape = Shape::Sphere { placement: Placement::default(), radius: 0.0, across, upper, lower };
    bench.picture.world = vec![Drawn { eye: None, image, look: Look::default(), shape }];
    let [eye, _] = bench.draw();
    let edge = |angle: f32| MIDDLE * angle.tan();
    let (left, right) = eye.row_span(100).expect("the picture");
    assert!((left as f32 - (MIDDLE - edge(across / 2.0))).abs() <= 1.0 && (right as f32 + 1.0 - (MIDDLE + edge(across / 2.0))).abs() <= 1.0);
    let (top, bottom) = eye.column_span(100).expect("the picture");
    assert!((top as f32 - (MIDDLE - edge(upper))).abs() <= 1.0, "{top}");
    assert!((bottom as f32 + 1.0 - (MIDDLE - edge(lower))).abs() <= 1.0, "{bottom}");
}

#[test]
fn layers_for_one_eye_are_hidden_from_the_other() {
    let mut bench = Bench::new();
    let mut left = Bench::view(bench.plain([255, 0, 0, 255]), Placement::default());
    left.eye = Some(0);
    let mut right = Bench::view(bench.plain([0, 0, 255, 255]), Placement::default());
    right.eye = Some(1);
    bench.picture.world = vec![left, right];
    let [l, r] = bench.draw();
    assert_eq!((l.at(100, 100), r.at(100, 100)), ([255, 0, 0], [0, 0, 255]));
}

#[test]
fn each_eye_sees_a_panel_from_its_own_place() {
    let mut bench = Bench::new();
    let panel = Bench::panel(bench.plain([255; 4]), [0.0, 0.0, -1.0], [0.2, 0.2]);
    bench.picture.world.push(panel);
    let eye = |x: f32| crate::renderer::picture::EyeView { pose: Placement::new(Vec3::new(x, 0.0, 0.0), Quat::IDENTITY), fov: FOV };
    bench.picture.eyes = Some([eye(-0.03), eye(0.03)]);
    let [l, r] = bench.draw();
    assert_eq!((l.row_span(100), r.row_span(100)), (Some((93, 112)), Some((87, 106))));
}

#[test]
fn large_images_are_averaged_when_they_are_shown_small() {
    let mut bench = Bench::new();
    // Lines of one texel, seen three to four to a pixel: an even grey.
    let image = bench.encoded([800, 800], |x, _| if x % 2 == 0 { [255; 4] } else { [0, 0, 0, 255] });
    bench.picture.world.push(Bench::panel(image, [0.0, 0.0, -2.0], [4.0, 4.0]));
    let [eye, _] = bench.draw();
    let grey = byte(0.5);
    for x in 20..180 {
        close(eye.at(x, 77), [grey; 3], 12);
    }
}
