//! A picture of all directions that has a size: what is drawn is where
//! `openvrx_config::dome` says it is, and stays there when the user walks.
//!
//! With `OPENVRX_PICTURES` set to a folder, larger pictures of OpenVRX's
//! backgrounds are saved there, with and without a size.

use std::f32::consts::{FRAC_PI_2, PI};

use glam::{Quat, Vec3};
use openvrx_assets::backgrounds::{Picture, BACKGROUNDS};
use openvrx_assets::Rgba;
use openvrx_config::{Dome, DomeConfig};
use openvrx_core::display::Fov;
use openvrx_ipc::shared::Placement;

use super::bench::{byte, close, light, Bench, Pixels, MIDDLE, SIDE};
use super::looks::screen;
use crate::renderer::paint::models;
use crate::renderer::picture::{Backdrop, EyeView, Sampled, Surroundings};

/// Where the middle of the play area is: the room isn't where the tracking
/// has its origin, and turned.
fn origin() -> Placement {
    Placement::new(Vec3::new(0.4, -1.1, 0.7), Quat::from_rotation_y(0.6))
}

fn dome(radius: f32, camera_height: f32) -> Dome {
    Dome { radius, camera_height }
}

/// A picture with all its smaller versions: a colour for every direction.
fn picture(bench: &Bench, height: u32, color: impl Fn(Vec3) -> [u8; 3]) -> Sampled {
    let width = height * 2;
    let texel = |x: u32, y: u32| {
        let (around, down) = (((x as f32 + 0.5) / width as f32 - 0.5) * 2.0 * PI, (y as f32 + 0.5) / height as f32 * PI);
        let [r, g, b] = color(Vec3::new(down.sin() * around.sin(), down.cos(), -down.sin() * around.cos()));
        [r, g, b, 255]
    };
    let pixels = (0..height).flat_map(|y| (0..width).flat_map(move |x| texel(x, y))).collect();
    models::picture(&bench.gpu, &Rgba { width, height, pixels }).expect("a picture")
}

fn surrounded(bench: &mut Bench, backdrop: Backdrop) {
    bench.picture.world_weight = 0.0;
    bench.picture.surroundings = Some(Surroundings { backdrop, origin: origin(), brightness: 1.0 });
}

/// Without a size.
fn endless(image: &Sampled) -> Backdrop {
    Backdrop::Panorama([image.clone(), image.clone()])
}

/// Somebody in the room who looks at a point of it.
fn looking_at(eye: Vec3, point: Vec3) -> Placement {
    let ahead = (point - eye).normalize();
    let side = if ahead.y.abs() > 0.999 { Vec3::X } else { ahead.cross(Vec3::Y).normalize() };
    Placement::new(eye, Quat::from_mat3(&glam::Mat3::from_cols(side, side.cross(ahead), -ahead)).normalize())
}

/// What the left eye sees from a place in the room.
fn seen_from(bench: &mut Bench, place: Placement) -> Pixels {
    bench.look(origin().then(&place));
    let [eye, _] = bench.draw();
    eye
}

#[test]
fn it_is_drawn_where_the_settings_say_it_is() {
    let mut bench = Bench::new();
    // Colours that change with every direction, by about ten in a degree.
    let color = |d: Vec3| d.to_array().map(|part| (128.0 + 100.0 * (part * 6.0).sin()).round() as u8);
    let image = picture(&bench, 512, color);
    let places = [
        // In the middle, beside it, close to the floor, and under it.
        (Vec3::new(0.0, 1.6, 0.0), 0.3, -0.4),
        (Vec3::new(1.3, 1.7, -0.8), 2.4, -0.7),
        (Vec3::new(1.3, 1.7, -0.8), -1.2, 0.5),
        (Vec3::new(-0.9, 0.12, 1.1), 0.9, -0.1),
        (Vec3::new(-0.9, -0.5, 1.1), 0.9, -0.1),
        // Outside of the smallest.
        (Vec3::new(4.5, 1.2, 2.0), 1.1, -0.1),
        (Vec3::new(0.0, 6.0, 5.0), 0.0, -0.9),
    ];
    for dome in [dome(3.0, 1.6), dome(8.0, 0.5), dome(25.0, 1.6), dome(100.0, 3.0)] {
        surrounded(&mut bench, Backdrop::Dome(image.clone(), dome));
        for (eye, yaw, pitch) in places {
            let turn = Quat::from_rotation_y(yaw) * Quat::from_rotation_x(pitch);
            let drawn = seen_from(&mut bench, Placement::new(eye, turn));
            let direction = |x: u32, y: u32| {
                let [right, up] = [(x as f32 + 0.5 - MIDDLE) / MIDDLE, (MIDDLE - y as f32 - 0.5) / MIDDLE];
                dome.direction(eye, turn * Vec3::new(right, up, -1.0).normalize())
            };
            let expected = |x: u32, y: u32| color(direction(x, y));
            // Mesa's software renderer mixes something wrong into single pixels
            // where the picture's ends meet, when it is to look at more than four
            // texels.  Graphics cards don't, with the same programs.
            let seam = |x: u32, y: u32| cfg!(target_os = "linux") && direction(x, y).x.abs() < 0.03 && direction(x, y).z > 0.0;
            let mut compared = 0;
            for (x, y) in (2..SIDE - 2).step_by(7).flat_map(|x| (2..SIDE - 2).step_by(7).map(move |y| (x, y))) {
                // From outside its edge can be seen, and there a pixel shows
                // some of both sides.
                let here = expected(x, y);
                let edge = [(x - 2, y), (x + 2, y), (x, y - 2), (x, y + 2)].iter().any(|(x, y)| {
                    let beside = expected(*x, *y);
                    here.iter().zip(beside).any(|(a, b)| a.abs_diff(b) > 40)
                });
                if !edge && !seam(x, y) {
                    close(drawn.at(x, y), here, 3);
                    compared += 1;
                }
            }
            assert!(compared > 600, "{dome:?} from {eye}: {compared} pixels");
        }
    }
}

/// A black picture with a white disc where somebody at the camera saw this
/// point.
fn marked(bench: &Bench, dome: Dome, point: Vec3) -> Sampled {
    let there = (point - Vec3::Y * dome.camera_height).normalize();
    picture(bench, 1024, |d| if d.angle_between(there) < 0.02 { [255; 3] } else { [0; 3] })
}

#[test]
fn a_mark_on_the_floor_stays_at_its_place_in_the_room() {
    let mut bench = Bench::new();
    let dome = dome(12.0, 1.6);
    let camera = Vec3::new(0.0, 1.6, 0.0);
    let (first, second) = (Vec3::new(-0.6, 1.7, 0.5), Vec3::new(1.1, 1.3, -0.4));
    for point in [Vec3::new(0.8, 0.0, -1.2), Vec3::new(-2.0, 0.0, 0.6)] {
        let image = marked(&bench, dome, point);
        let mut off = |backdrop: &Backdrop, eye: Vec3| {
            surrounded(&mut bench, backdrop.clone());
            let [x, y] = seen_from(&mut bench, looking_at(eye, point)).center().expect("the mark is seen");
            (x - MIDDLE).hypot(y - MIDDLE)
        };
        let scaled = Backdrop::Dome(image.clone(), dome);
        for eye in [camera, first, second] {
            assert!(off(&scaled, eye) < 1.5, "{point} from {eye}: {} pixels off", off(&scaled, eye));
        }
        // Without a size it is at its place only from where the camera was.
        assert!(off(&endless(&image), camera) < 1.5);
        assert!(off(&endless(&image), first) > 10.0, "{point}: it goes along with the user");
    }
}

#[test]
fn each_eye_sees_it_from_its_own_place() {
    let mut bench = Bench::new();
    let dome = dome(12.0, 1.6);
    let point = Vec3::new(0.3, 0.0, -1.0);
    let image = marked(&bench, dome, point);
    let head = Placement::new(Vec3::new(0.2, 1.5, 0.4), Quat::from_rotation_x(-0.8));
    let eyes = [-0.032, 0.032].map(|x| head.then(&Placement::new(Vec3::new(x, 0.0, 0.0), Quat::IDENTITY)));
    let views = eyes.map(|eye| EyeView { pose: origin().then(&eye), fov: bench.canvas.geometry.eyes[0].fov });
    let mut centers = |backdrop: Backdrop| {
        surrounded(&mut bench, backdrop);
        bench.picture.eyes = Some(views);
        bench.draw().map(|eye| eye.center().expect("the mark is seen")[0])
    };
    // Where a mark that is really there would be.
    let real = eyes.map(|eye| {
        let seen = eye.rotation().inverse() * (point - eye.translation());
        MIDDLE + MIDDLE * seen.x / -seen.z
    });
    assert!(real[0] - real[1] > 3.0, "{real:?}");
    let scaled = centers(Backdrop::Dome(image.clone(), dome));
    for (found, real) in scaled.iter().zip(real) {
        assert!((found - real).abs() < 0.7, "{scaled:?}, expected {real:?}");
    }
    let flat = centers(endless(&image));
    assert!((flat[0] - flat[1]).abs() < 0.2, "endlessly far away it is the same for both: {flat:?}");
}

#[test]
fn from_where_it_was_taken_a_picture_looks_the_same_with_and_without_a_size() {
    let mut bench = Bench::new();
    let image = picture(&bench, 512, |d| d.to_array().map(|part| if (part * 9.0).rem_euclid(2.0) < 1.0 { 200 } else { 60 }));
    let mut seen = |backdrop: Backdrop, eye: Vec3| {
        surrounded(&mut bench, backdrop);
        seen_from(&mut bench, Placement::new(eye, Quat::from_rotation_y(0.7) * Quat::from_rotation_x(-0.2)))
    };
    let camera = Vec3::new(0.0, 1.2, 0.0);
    let (without, with) = (seen(endless(&image), camera), seen(Backdrop::Dome(image.clone(), dome(7.0, 1.2)), camera));
    let differ = |a: &Pixels, b: &Pixels| a.data.iter().zip(&b.data).filter(|(a, b)| a.iter().zip(*b).any(|(a, b)| a.abs_diff(*b) > 6)).count();
    assert!(differ(&without, &with) < 200, "{} of 40000 pixels differ", differ(&without, &with));
    // A step away, only what is endlessly far away is still the same.
    let step = camera + Vec3::new(0.5, 0.1, 0.3);
    assert_eq!(seen(endless(&image), step).data, without.data);
    assert!(differ(&seen(Backdrop::Dome(image.clone(), dome(7.0, 1.2)), step), &with) > 5000);
}

/// Black and white squares, that many around the horizon.
fn squares(bench: &Bench, around: f32) -> Sampled {
    picture(bench, 1024, |d| {
        let (x, y) = (d.x.atan2(-d.z) / (2.0 * PI) + 0.5, d.y.clamp(-1.0, 1.0).acos() / PI);
        let white = ((x * around).floor() + (y * around / 2.0).floor()).rem_euclid(2.0) < 1.0;
        [if white { 255 } else { 0 }; 3]
    })
}

#[test]
fn there_is_no_seam_where_the_edges_of_the_picture_meet() {
    let mut bench = Bench::new();
    let image = squares(&bench, 64.0);
    surrounded(&mut bench, Backdrop::Dome(image, dome(6.0, 1.6)));
    // For somebody on the axis it is the same ahead and behind, on the floor
    // and above it.
    let mut towards = |yaw: f32| {
        let eye = seen_from(&mut bench, Placement::new(Vec3::new(0.0, 1.1, 0.0), Quat::from_rotation_y(yaw) * Quat::from_rotation_x(-0.3)));
        (0..SIDE).flat_map(|y| (0..SIDE).map(move |x| (x, y))).map(|(x, y)| eye.at(x, y)[1]).collect::<Vec<u8>>()
    };
    let (ahead, behind) = (towards(0.0), towards(PI));
    let differ = ahead.iter().zip(&behind).filter(|(a, b)| a.abs_diff(**b) > 40).count();
    assert!(differ < 60, "{differ} of 40000 pixels differ");
}

#[test]
fn the_ground_at_the_feet_is_as_sharp_as_the_picture() {
    let mut bench = Bench::new();
    // Rings around the feet, 2.25 degrees each: 3.9 pixels.
    let image = picture(&bench, 1024, |d| [if (d.angle_between(Vec3::NEG_Y) / 0.03927).rem_euclid(2.0) < 1.0 { 255 } else { 0 }; 3]);
    surrounded(&mut bench, Backdrop::Dome(image, dome(20.0, 1.6)));
    let down = Quat::from_rotation_x(-FRAC_PI_2);
    let eye = seen_from(&mut bench, Placement::new(Vec3::new(0.0, 1.6, 0.0), down));
    for ring in 0..8u32 {
        let from = MIDDLE * ((ring as f32 + 0.5) * 0.03927).tan();
        for turn in [0.0f32, 0.9, 2.2, 4.0] {
            let found = eye.at((MIDDLE + from * turn.cos()) as u32, (MIDDLE + from * turn.sin()) as u32);
            let white = light(found[1]) > 0.5;
            assert_eq!(white, ring % 2 == 0, "ring {ring}: {found:?}");
        }
    }
    // Close to the middle of the disc it is whole.
    close(eye.at(100, 100), [255; 3], 12);
    close(eye.at(98, 101), [255; 3], 12);
}

#[test]
fn it_is_as_bright_as_the_user_wants() {
    let mut bench = Bench::new();
    let image = bench.plain([180, 90, 30, 255]);
    surrounded(&mut bench, Backdrop::Dome(image, dome(10.0, 1.6)));
    let place = Placement::new(Vec3::new(1.0, 1.7, 0.0), Quat::IDENTITY);
    close(seen_from(&mut bench, place).at(60, 150), [180, 90, 30], 2);
    bench.picture.surroundings.as_mut().expect("surroundings").brightness = 0.5;
    close(seen_from(&mut bench, place).at(60, 150), [180, 90, 30].map(|c| byte(light(c) * 0.5)), 2);
}

/// Pictures to look at, only made when somebody wants to.
#[test]
fn pictures_of_every_background() {
    let Some(folder) = std::env::var_os("OPENVRX_PICTURES").map(std::path::PathBuf::from) else { return };
    let mut bench = Bench::with(screen(1000, 760, Fov { left: -1.0, right: 1.0, up: 0.76, down: -0.76 }));
    let stock = DomeConfig { enabled: true, ..DomeConfig::default() }.dome().expect("it is on");
    for background in &BACKGROUNDS {
        let image = Picture::Included(background).load().expect("it is included");
        let image = models::picture(&bench.gpu, &image).expect("a picture");
        for (name, backdrop) in [("off", endless(&image)), ("on", Backdrop::Dome(image.clone(), stock))] {
            surrounded(&mut bench, backdrop);
            for (at, eye) in [("a", Vec3::new(0.0, 1.65, 0.0)), ("b", Vec3::new(1.5, 1.65, -1.0))] {
                let seen = seen_from(&mut bench, Placement::new(eye, Quat::from_rotation_x(-0.35)));
                let [width, height] = seen.size;
                let picture = image::RgbImage::from_fn(width, height, |x, y| image::Rgb(seen.at(x, y)));
                picture.save(folder.join(format!("headset-{}-{name}-{at}.png", background.name))).expect("it can be saved");
            }
        }
    }
}
