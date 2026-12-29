//! The headset's camera through its lens.
//!
//! The pictures are those a fisheye lens makes of a grid of straight lines far
//! away; in the headset the lines have to be straight again, and in the
//! directions where they really are.  With `OPENVRX_PICTURES` set to a folder,
//! larger pictures are saved there, to be looked at.

use glam::{Quat, Vec3};
use openvrx_core::camera::{Bend, FrameLayout, Lens};
use openvrx_core::display::{DisplayGeometry, Fov, PixelRect};
use openvrx_ipc::shared::Placement;

use super::bench::{display, facing, Bench, Pixels};
use crate::renderer::picture::{CameraPicture, CameraPlace, CameraTone};

pub const AS_IT_IS: CameraTone = CameraTone { gain: 1.0, lift: 0.0, saturation: 1.0, opacity: 1.0 };
/// How far the cameras of an Index are turned outwards.
const OUTWARDS: f32 = 0.09;

fn lens(center: [f32; 2]) -> Lens {
    Lens::from_pixels([415.0; 2], center, [960; 2], Bend::Fisheye([0.19, 0.03, -0.2, 0.08])).unwrap()
}

/// White lines wherever the tangent to the side or up is a multiple of a
/// quarter, blue on the left, red on the right, more green above.
fn scene(d: Vec3) -> [u8; 4] {
    if d.z > -0.05 {
        return [40, 40, 40, 255];
    }
    let (x, y) = (d.x / -d.z, d.y / -d.z);
    let line = |at: f32| (at - (at * 4.0).round() / 4.0).abs() < 0.016;
    let green = if y > 0.0 { 120 } else { 40 };
    match (line(x) || line(y), x > 0.0) {
        (true, _) => [255; 4],
        (false, true) => [180, green, 50, 255],
        (false, false) => [50, green, 180, 255],
    }
}

/// What a camera that is turned like this sees of the scene at a point of its
/// picture: the lens the other way round.
fn seen(lens: &Lens, turned: Quat, at: [f32; 2]) -> [u8; 4] {
    let (across, up) = ((at[0] - lens.center[0]) / lens.focal[0], (lens.center[1] - at[1]) / lens.focal[1]);
    let radius = across.hypot(up).max(1e-6);
    let (mut low, mut high) = (0.0f32, lens.limit());
    for _ in 0..16 {
        let middle = (low + high) / 2.0;
        if lens.radius(middle) < radius {
            low = middle;
        } else {
            high = middle;
        }
    }
    let (sin, cos) = low.sin_cos();
    scene(turned * Vec3::new(across / radius * sin, up / radius * sin, -cos))
}

pub fn screen(side: u32, fov: Fov) -> DisplayGeometry {
    let mut screen = display();
    screen.window = PixelRect { x: 0, y: 0, width: side * 2, height: side };
    screen.recommended_size = [side; 2];
    for (i, eye) in screen.eyes.iter_mut().enumerate() {
        eye.viewport = PixelRect { x: (side * i as u32) as i32, y: 0, width: side, height: side };
        eye.fov = fov;
    }
    screen
}

pub fn save(name: &str, eye: &Pixels) {
    let Some(folder) = std::env::var_os("OPENVRX_PICTURES") else { return };
    let picture = image::RgbImage::from_fn(eye.size[0], eye.size[1], |x, y| image::Rgb(eye.at(x, y)));
    if let Err(error) = picture.save(std::path::Path::new(&folder).join(format!("camera-{name}.png"))) {
        eprintln!("the picture {name} can't be saved: {error}");
    }
}

/// The colour at a direction of an eye that looks straight ahead.
fn at(eye: &Pixels, fov: Fov, x: f32, y: f32) -> [u8; 3] {
    let place = |part: f32, side: u32| (part * side as f32).clamp(0.0, side as f32 - 1.0) as u32;
    eye.at(place((x - fov.left) / fov.width(), eye.size[0]), place((fov.up - y) / fov.height(), eye.size[1]))
}

/// The grid is where it really is, up to `reach` to every side.
#[track_caller]
fn check_grid(eye: &Pixels, fov: Fov, reach: i32) {
    for step_x in -reach..=reach {
        for step_y in -reach..=reach {
            let (x, y) = (step_x as f32 * 0.125, step_y as f32 * 0.125);
            let [r, g, b] = at(eye, fov, x, y);
            if step_x % 2 == 0 || step_y % 2 == 0 {
                assert!(r > 190 && g > 190 && b > 190, "no line at {x}, {y} but {:?}", [r, g, b]);
            } else {
                assert!(if x > 0.0 { r > b + 60 } else { b > r + 60 }, "the wrong side at {x}, {y}: {:?}", [r, g, b]);
                assert!((g > 80) == (y > 0.0), "upside down at {x}, {y}: {:?}", [r, g, b]);
            }
        }
    }
}

/// Both cameras of a headset like the Index, side by side in one picture.
fn stereo(bench: &Bench, lenses: &[Lens; 2]) -> [CameraPicture; 2] {
    let turned = [OUTWARDS, -OUTWARDS].map(|yaw| facing(yaw, 0.0));
    let image = bench.encoded([1920, 960], |x, y| {
        let camera = (x / 960) as usize;
        seen(&lenses[camera], turned[camera].rotation(), [((x % 960) as f32 + 0.5) / 960.0, (y as f32 + 0.5) / 960.0])
    });
    [0, 1].map(|eye| CameraPicture {
        eye: Some(eye),
        image: image.clone(),
        part: FrameLayout::LeftRight.part(eye),
        tone: AS_IT_IS,
        place: CameraPlace::Around { lens: lenses[eye], taken_at: [turned[eye]; 2], room: None },
    })
}

#[test]
fn straight_lines_are_straight_and_where_they_are_in_both_eyes() {
    let fov = Fov { left: -1.25, right: 1.25, up: 1.25, down: -1.25 };
    let mut bench = Bench::with(screen(900, fov));
    let lenses = [lens([474.0, 486.0]), lens([483.0, 477.0])];
    bench.look(Placement::default());
    bench.picture.camera = stereo(&bench, &lenses).to_vec();
    let eyes = bench.draw();
    for (eye, name) in eyes.iter().zip(["index-left", "index-right"]) {
        save(name, eye);
        check_grid(eye, fov, 9);
    }
    // The head has turned since: the room stays where it is.
    let turned = facing(0.2, -0.1);
    bench.look(turned);
    let [left, _] = bench.draw();
    for (x, y) in [(0.25, 0.25), (-0.5, 0.0), (0.75, -0.25)] {
        let seen = turned.rotation().inverse() * Vec3::new(x, y, -1.0);
        let [r, g, b] = at(&left, fov, seen.x / -seen.z, seen.y / -seen.z);
        assert!(r > 190 && g > 190 && b > 190, "no line at {x}, {y} but {:?}", [r, g, b]);
    }
}

#[test]
fn a_picture_that_was_taken_row_by_row_is_straight() {
    let fov = Fov { left: -1.0, right: 1.0, up: 1.0, down: -1.0 };
    let mut bench = Bench::with(screen(800, fov));
    let lens = lens([474.0, 486.0]);
    // The head turns by four degrees while the picture is taken: 15 ms at a
    // quick turn.
    let rows = [facing(0.035, -0.01), facing(-0.035, 0.01)];
    let image = bench.encoded([960, 960], |x, y| {
        let turned = rows[0].rotation().slerp(rows[1].rotation(), (y as f32 + 0.5) / 960.0);
        seen(&lens, turned, [(x as f32 + 0.5) / 960.0, (y as f32 + 0.5) / 960.0])
    });
    bench.look(Placement::default());
    let place = CameraPlace::Around { lens, taken_at: rows, room: None };
    bench.picture.camera = vec![CameraPicture { eye: None, image, part: [0.0, 0.0, 1.0, 1.0], tone: AS_IT_IS, place }];
    let eyes = bench.draw();
    save("row-by-row", &eyes[0]);
    check_grid(&eyes[0], fov, 7);
}

#[test]
fn a_screen_shows_the_camera_without_distortion_and_in_its_shape() {
    let fov = Fov { left: -1.0, right: 1.0, up: 1.0, down: -1.0 };
    let mut bench = Bench::with(screen(800, fov));
    let lens = lens([474.0, 486.0]);
    let image = bench.encoded([960, 960], |x, y| seen(&lens, Quat::IDENTITY, [(x as f32 + 0.5) / 960.0, (y as f32 + 0.5) / 960.0]));
    let shows = lens.flat_view();
    // One metre away and one tangent to a metre: everything at its angle.
    let [x, y] = [(shows.left + shows.right) / 2.0, (shows.up + shows.down) / 2.0];
    let placement = Placement::new(Vec3::new(x, y, -1.0), Quat::IDENTITY);
    let place = CameraPlace::Screen { placement, size: [shows.width(), shows.height()], lens: Some((lens, shows)) };
    bench.look(Placement::default());
    bench.picture.camera = vec![CameraPicture { eye: None, image, part: [0.0, 0.0, 1.0, 1.0], tone: AS_IT_IS, place }];
    let eyes = bench.draw();
    save("screen", &eyes[0]);
    check_grid(&eyes[0], fov, 7);
}

#[test]
fn without_a_lens_the_picture_is_shown_as_it_is() {
    let mut bench = Bench::new();
    // Left red, right green; the second camera is blue and mustn't be seen.
    let image = bench.encoded([80, 20], |x, _| match x {
        0..20 => [255, 0, 0, 255],
        20..40 => [0, 255, 0, 255],
        _ => [0, 0, 255, 255],
    });
    let place = CameraPlace::Screen { placement: Placement::new(Vec3::NEG_Z, Quat::IDENTITY), size: [1.0, 0.5], lens: None };
    let black_and_white = CameraTone { saturation: 0.0, ..AS_IT_IS };
    let picture = CameraPicture { eye: None, image, part: FrameLayout::LeftRight.part(0), tone: AS_IT_IS, place };
    bench.picture.camera = vec![picture.clone()];
    let [eye, _] = bench.draw();
    // The screen goes from 50 to 150 and from 75 to 125.
    assert_eq!((eye.at(70, 100), eye.at(130, 100)), ([255, 0, 0], [0, 255, 0]));
    assert_eq!((eye.at(148, 100)[2], eye.at(100, 70), eye.at(45, 100)), (0, [0; 3], [0; 3]));
    bench.picture.camera = vec![CameraPicture { tone: black_and_white, ..picture }];
    let [r, g, b] = bench.draw()[0].at(70, 100);
    assert!(r == g && g == b && r > 0, "{:?}", [r, g, b]);
}
