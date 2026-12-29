//! The headset's camera and the room around it: everything the camera sees has
//! to be where it is for each eye, although the camera is somewhere else on
//! the head and took its picture a while ago.
//!
//! A made-up room is seen by the cameras of a made-up headset, whose pictures
//! go through everything the compositor does with them.  The pictures don't
//! show the room but tell where in them each point is, so that every pixel of
//! an eye's image says which point of the room it shows, and how far that is
//! from where it should be.  With `OPENVRX_PICTURES` set to a folder, pictures
//! of the room are saved there, to be looked at.

use std::sync::Arc;
use std::time::Duration;

use glam::{Affine3A, Quat, Vec3};
use openvrx_config::CameraConfig;
use openvrx_core::camera::{Bend, CameraFeed, CameraFrame, CameraInfo, FrameLayout, Lens, StreamRequest};
use openvrx_core::display::Fov;
use openvrx_core::pose::Pose;
use openvrx_ipc::shared::Placement;

use super::bench::{byte, facing, light, Bench, Pixels};
use super::camera::{save, screen, AS_IT_IS};
use crate::gpu::AdapterChoice;
use crate::renderer::camera::{CameraLayer, Showing};
use crate::renderer::picture::{CameraPicture, CameraPlace, Drawn, EyeView, RoomShape, Shape};
use crate::renderer::progress::Progress;

/// Half the distance between the eyes.
const EYE: f32 = 0.0315;
/// How far the eyes see to each side, as a tangent.
const SIDE: f32 = 1.2;
const VIEW: Fov = Fov { left: -SIDE, right: SIDE, up: SIDE, down: -SIDE };
const CAMERA: [u32; 2] = [640, 480];
/// The picture is made of so many slopes from black to white each way, to
/// read from an eye's image exactly where in the picture it comes from.
const SLOPES: usize = 12;
const MS: u64 = 1_000_000;

/// A room with a table, a cupboard and somebody's feet: boxes, by their lowest
/// and highest corners.  The first is the room itself, seen from inside.
const ROOM: [[[f32; 3]; 2]; 6] = [
    [[-2.3, 0.0, -2.9], [2.6, 2.5, 1.9]],
    [[-1.7, 0.0, -1.9], [-0.5, 0.74, -1.2]],
    [[1.3, 0.0, -2.9], [2.2, 2.0, -2.4]],
    [[0.7, 0.0, -1.5], [1.1, 0.9, -1.1]],
    [[-0.16, 0.0, -0.3], [-0.06, 0.08, -0.03]],
    [[0.06, 0.0, -0.3], [0.16, 0.08, -0.03]],
];

/// What is seen from `from` in a direction: how far away, which box, and the
/// axis its side faces.
fn seen(from: Vec3, d: Vec3) -> (f32, usize, usize) {
    let mut nearest = (f32::INFINITY, 0, 0);
    for (index, [low, high]) in ROOM.iter().enumerate() {
        let [a, b] = [low, high].map(|corner| (Vec3::from_array(*corner) - from) / d);
        let (enters, leaves) = (a.min(b), a.max(b));
        let t = if index == 0 { leaves.min_element() } else { enters.max_element() };
        let hit = index == 0 || (t > 0.0 && t <= leaves.min_element());
        if hit && t < nearest.0 {
            let sides = if index == 0 { leaves } else { enters };
            nearest = (t, index, (0..3).find(|axis| sides[*axis] == t).unwrap_or(0));
        }
    }
    nearest
}

/// The colour of a point of the room: tiles of a quarter of a metre.
fn color(at: Vec3, index: usize, axis: usize) -> [u8; 4] {
    let tiles = at / 0.25;
    let [a, b] = [[tiles.y, tiles.z], [tiles.x, tiles.z], [tiles.x, tiles.y]][axis];
    let line = [a, b].iter().any(|v| (v - v.round()).abs() < 0.05);
    let [r, g, b] = match (index, axis, at.y < 0.01) {
        (0, _, true) => [120, 95, 70],
        (0, 0, _) => [90, 120, 150],
        (0, 1, _) => [150, 150, 150],
        (0, ..) => [110, 140, 110],
        (4 | 5, ..) => [200, 60, 60],
        (_, 1, _) => [190, 160, 60],
        _ => [150, 110, 40],
    };
    if line {
        [235, 235, 235, 255]
    } else {
        [r, g, b, 255]
    }
}

/// The direction a camera sees at a point of its picture.
fn ray(lens: &Lens, at: [f32; 2]) -> Vec3 {
    let (across, up) = ((at[0] - lens.center[0]) / lens.focal[0], (lens.center[1] - at[1]) / lens.focal[1]);
    let radius = across.hypot(up).max(1e-6);
    let (mut low, mut high) = (0.0f32, lens.limit());
    for _ in 0..22 {
        let middle = (low + high) / 2.0;
        if lens.radius(middle) < radius {
            low = middle;
        } else {
            high = middle;
        }
    }
    let (sin, cos) = low.sin_cos();
    Vec3::new(across / radius * sin, up / radius * sin, -cos)
}

/// A headset with cameras.
struct Headset {
    info: CameraInfo,
    /// How long after its first row the last one of a picture is taken.
    readout_ns: u64,
}

impl Headset {
    /// Two grey cameras that look outwards and down, further apart than the
    /// eyes.
    fn outward() -> Self {
        let lens = |center| Lens::from_pixels([270.0; 2], center, CAMERA, Bend::Fisheye([0.19, 0.023, -0.19, 0.07]));
        let place = |side: f32| {
            let turned = Quat::from_rotation_y(-side * 0.44) * Quat::from_rotation_x(-0.36);
            Some(Affine3A::from_rotation_translation(turned, Vec3::new(side * 0.06, 0.0, -0.062)))
        };
        let info = CameraInfo {
            layout: FrameLayout::LeftRight,
            lens: [lens([321.0, 233.0]), lens([318.0, 226.0])],
            to_head: [place(-1.0), place(1.0)],
        };
        Self { info, readout_ns: 0 }
    }

    /// One camera below the middle that looks down a little, and takes one row
    /// after the other.
    fn single() -> Self {
        let lens = Lens::from_pixels([281.0; 2], [318.0, 236.0], CAMERA, Bend::Fisheye([0.02, 0.01, 0.0, 0.0]));
        let place = Affine3A::from_rotation_translation(Quat::from_rotation_x(-0.436), Vec3::new(0.0, -0.038, -0.074));
        let info = CameraInfo { layout: FrameLayout::Mono, lens: [lens, None], to_head: [Some(place), None] };
        Self { info, readout_ns: 16 * MS }
    }

    /// Where a camera is while it takes a row, 0 to 1.
    fn camera(&self, path: &dyn Fn(f64) -> Placement, taken_ns: u64, camera: usize, row: f32) -> Placement {
        let at_ns = taken_ns as f64 + (f64::from(row) - 0.5) * self.readout_ns as f64;
        let (_, rotation, translation) = self.info.to_head[camera].expect("it is known").to_scale_rotation_translation();
        path(at_ns / 1e9).then(&Placement::new(translation, rotation))
    }

    /// The size of a picture of all cameras.
    fn size(&self) -> [u32; 2] {
        [CAMERA[0] * self.info.layout.cameras() as u32, CAMERA[1]]
    }

    /// The texels of a picture, which are what `texel` says for a camera and a
    /// point of its part.
    fn texels(&self, texel: impl Fn(usize, [f32; 2]) -> [u8; 4]) -> Vec<u8> {
        let size = self.size();
        let point = |x: u32, y: u32| [((x % CAMERA[0]) as f32 + 0.5) / CAMERA[0] as f32, (y as f32 + 0.5) / CAMERA[1] as f32];
        let places = (0..size[1]).flat_map(|y| (0..size[0]).map(move |x| (x, y)));
        places.flat_map(|(x, y)| texel((x / CAMERA[0]) as usize, point(x, y))).collect()
    }

    /// The picture with these texels.
    fn frame(&self, path: &dyn Fn(f64) -> Placement, taken_ns: u64, distance: Option<f32>, rgba: Vec<u8>) -> CameraFrame {
        let head = |row: f64| {
            let there = path((taken_ns as f64 + (row - 0.5) * self.readout_ns as f64) / 1e9);
            Pose { position: there.translation(), orientation: there.rotation(), ..Pose::identity_valid() }
        };
        CameraFrame { size: self.size(), rgba, sequence: 1, received_ns: taken_ns, taken_ns, heads: Some([head(0.0), head(1.0)]), distance }
    }
}

/// What is wrong in what an eye sees.
struct Errors {
    /// For every pixel: where what it shows really is, and how far off from
    /// there it is seen, to the right and up in degrees.
    pixels: Vec<Option<(Vec3, [f32; 2])>>,
}

/// Pixels of an eye's image to a side.
const EYE_SIDE: u32 = 160;

impl Errors {
    /// Of the point of the room, if it is seen: seen by an eye that is there.
    fn of(&self, eye: &Placement, point: Vec3) -> Option<[f32; 2]> {
        let d = eye.rotation().inverse() * (point - eye.translation());
        let at = VIEW.project(d).filter(|at| d.z < 0.0 && at.iter().all(|v| (0.0..1.0).contains(v)))?;
        let [x, y] = at.map(|v| (v * EYE_SIDE as f32) as usize);
        let (there, off) = self.pixels[y * EYE_SIDE as usize + x]?;
        // Something else is in front of it for one of the two.
        (there.distance(point) < 0.12).then_some(off)
    }

    /// How far off everything is, in degrees, smallest first.
    fn sorted(&self) -> Vec<f32> {
        let mut all: Vec<f32> = self.pixels.iter().flatten().map(|(_, off)| off[0].hypot(off[1])).collect();
        all.sort_by(f32::total_cmp);
        all
    }
}

fn share(sorted: &[f32], share: f32) -> f32 {
    sorted[((sorted.len() - 1) as f32 * share) as usize]
}

/// The eyes of a head.
fn eyes(head: &Placement) -> [Placement; 2] {
    [-EYE, EYE].map(|x| head.then(&Placement::new(Vec3::new(x, 0.0, 0.0), Quat::IDENTITY)))
}

/// Puts pictures through everything the compositor does with them.
struct Trial {
    headset: Headset,
    bench: Bench,
    settings: CameraConfig,
    /// What the driver host says about the distance of things.
    distance: Option<f32>,
    /// Height the floor is said to have.
    floor: Option<f32>,
    /// As it was before anything was known about the room.
    turns_only: bool,
    /// The lenses are said to go by the angle alone, as it was before the
    /// driver's numbers for them counted.
    plain_lenses: bool,
    /// By how much the moment at which a picture is said to have been taken is
    /// too early.
    early_ns: u64,
    /// Pictures that tell where in them each point is: three slopes from black
    /// to white each, and a white one.
    slopes: Vec<Vec<u8>>,
}

impl Trial {
    fn new(headset: Headset) -> Self {
        let bench = Bench::with(screen(EYE_SIDE, VIEW));
        let slope = |number: usize, at: [f32; 2]| match number / SLOPES {
            axis @ 0..2 => (at[axis] * SLOPES as f32 - (number % SLOPES) as f32).clamp(0.0, 1.0),
            _ => 1.0,
        };
        let slopes = (0..=SLOPES * 2 / 3).map(|part| {
            headset.texels(|_, at| {
                let [r, g, b] = [0, 1, 2].map(|i| byte(slope(part * 3 + i, at)));
                [r, g, b, 255]
            })
        });
        let slopes = slopes.collect();
        Self { headset, bench, settings: CameraConfig::default(), distance: None, floor: Some(0.0), turns_only: false, plain_lenses: false, early_ns: 0, slopes }
    }

    /// A layer that gets its pictures from the returned feed.
    fn layer(&self) -> (Arc<CameraFeed>, CameraLayer) {
        let feed = Arc::new(CameraFeed::default());
        feed.set_allowed(true, StreamRequest::default());
        feed.set_shown(true);
        let mut info = self.headset.info.clone();
        if self.plain_lenses {
            info.lens = info.lens.map(|lens| lens.map(|lens| Lens { bend: Bend::Fisheye([0.0; 4]), ..lens }));
        }
        feed.set_info(Some(info));
        (Arc::clone(&feed), CameraLayer::new(feed))
    }

    /// Show a picture to a head.
    fn draw(&mut self, layer: &mut CameraLayer, head: &Placement, now_ns: u64) -> [Pixels; 2] {
        layer.refresh(&self.bench.gpu, &self.settings, false, now_ns).expect("the picture is taken");
        self.bench.picture.camera.clear();
        let showing = Showing { shown: true, dashboard: false, near_edge: 0.0 };
        layer.place(&self.settings, showing, head, self.floor, now_ns, &mut self.bench.picture.camera);
        if self.turns_only {
            for camera in &mut self.bench.picture.camera {
                if let CameraPlace::Around { room, .. } = &mut camera.place {
                    *room = None;
                }
            }
        }
        let fov = self.bench.canvas.geometry.eyes[0].fov;
        self.bench.picture.eyes = Some(eyes(head).map(|pose| EyeView { pose, fov }));
        self.bench.draw()
    }

    /// What both eyes see at `now_ns` of a picture that was taken at
    /// `taken_ns`.
    fn errors(&mut self, path: &dyn Fn(f64) -> Placement, taken_ns: u64, now_ns: u64) -> [Errors; 2] {
        let head = path(now_ns as f64 / 1e9);
        let pixels = (EYE_SIDE * EYE_SIDE) as usize;
        let mut places = [0, 1].map(|_| vec![[0.0f32; 2]; pixels]);
        let mut covered = [0, 1].map(|_| vec![true; pixels]);
        let (feed, mut layer) = self.layer();
        let said = |secs: f64| path(secs - self.early_ns as f64 / 1e9);
        let frames: Vec<CameraFrame> =
            self.slopes.iter().map(|slope| self.headset.frame(&said, taken_ns, self.distance, slope.clone())).collect();
        for (part, frame) in frames.into_iter().enumerate() {
            feed.publish(frame);
            let drawn = self.draw(&mut layer, &head, now_ns);
            for (eye, image) in drawn.iter().enumerate() {
                for at in 0..pixels {
                    let color = image.at(at as u32 % EYE_SIDE, at as u32 / EYE_SIDE);
                    if part * 3 >= SLOPES * 2 {
                        covered[eye][at] = color == [255; 3];
                        continue;
                    }
                    for (i, c) in color.iter().enumerate() {
                        places[eye][at][(part * 3 + i) / SLOPES] += light(*c) / SLOPES as f32;
                    }
                }
            }
        }
        let cameras = self.headset.info.layout.cameras();
        [0, 1].map(|eye| {
            let (camera, pose) = (eye.min(cameras - 1), eyes(&head)[eye]);
            let lens = self.headset.info.lens[camera].expect("it is known");
            let error = |at: usize| {
                let place = places[eye][at];
                let camera = self.headset.camera(path, taken_ns, camera, place[1]);
                let d = camera.rotation() * ray(&lens, place);
                let point = camera.translation() + d * seen(camera.translation(), d).0;
                let real = pose.rotation().inverse() * (point - pose.translation());
                let [x, y] = [at as u32 % EYE_SIDE, at as u32 / EYE_SIDE].map(|v| (v as f32 + 0.5) / EYE_SIDE as f32);
                let shown = Vec3::new(VIEW.left + x * VIEW.width(), VIEW.up - y * VIEW.height(), -1.0).normalize();
                let real = real.normalize();
                let across = Vec3::Y.cross(-real).normalize();
                let off = [shown.dot(across), shown.dot(across.cross(real))].map(|sin| sin.clamp(-1.0, 1.0).asin().to_degrees());
                (point, [off[0], off[1]])
            };
            Errors { pixels: (0..pixels).map(|at| covered[eye][at].then(|| error(at))).collect() }
        })
    }
}

/// A head that stands and looks ahead and down a little.
fn standing(_: f64) -> Placement {
    Placement::new(Vec3::new(0.05, 1.62, 0.1), Quat::from_rotation_x(-0.25))
}

/// How much too far apart or too close together the eyes see the points of
/// the room, in degrees, sorted by size.  That is what makes things look too
/// near or too far away.
fn depth_errors(head: &Placement, seen: &[Errors; 2]) -> Vec<f32> {
    let right = eyes(head)[1];
    let of = |(point, left): &(Vec3, [f32; 2])| Some((left[0] - seen[1].of(&right, *point)?[0]).abs());
    let mut all: Vec<f32> = seen[0].pixels.iter().flatten().filter_map(of).collect();
    all.sort_by(f32::total_cmp);
    all
}

fn told(what: &str, sorted: &[f32]) {
    eprintln!("{what}: half within {:.2}°, 90 % within {:.2}°, of {} points", share(sorted, 0.5), share(sorted, 0.9), sorted.len());
}

/// How it was before anything was known about the room, and how it is.
fn before_and_now(trial: &mut Trial, what: &str, taken_ns: u64, now_ns: u64) -> [Vec<f32>; 4] {
    let mut all = Vec::new();
    for turns_only in [true, false] {
        trial.turns_only = turns_only;
        let errors = trial.errors(&standing, taken_ns, now_ns);
        for (kind, sorted) in [("places", errors[0].sorted()), ("depth", depth_errors(&standing(0.0), &errors))] {
            let when = if turns_only { "before" } else { "now" };
            told(&format!("{what}, {kind}, {when}"), &sorted);
            assert!(sorted.len() > 10_000, "the camera hardly sees anything");
            all.push(sorted);
        }
    }
    all.try_into().expect("there are four")
}

#[test]
fn both_eyes_see_the_room_where_it_is_and_as_deep_as_it_is() {
    // Cameras twice as far apart as the eyes; once the driver host has found
    // out how far away things are, and once it hasn't.
    for distance in [None, Some(3.2)] {
        let mut trial = Trial::new(Headset::outward());
        trial.distance = distance;
        let [places_before, depth_before, places, depth] =
            before_and_now(&mut trial, &format!("two cameras, {distance:?}"), 1000 * MS, 1040 * MS);
        assert!(share(&places, 0.5) < 0.15 && share(&places, 0.9) < 0.35);
        assert!(share(&depth, 0.5) < 0.15 && share(&depth, 0.9) < 0.5);
        assert!(share(&places_before, 0.5) > 0.6 && share(&depth_before, 0.5) > 0.9, "this test sees no difference");
    }
}

#[test]
fn one_camera_for_both_eyes_gives_depth_too() {
    let mut trial = Trial::new(Headset::single());
    let [_, depth_before, places, depth] = before_and_now(&mut trial, "one camera", 1000 * MS, 1040 * MS);
    assert!(share(&places, 0.5) < 0.25 && share(&depth, 0.5) < 0.25 && share(&depth, 0.9) < 0.5);
    assert!(share(&depth_before, 0.5) > 0.9, "this test sees no difference");
}

/// Which way to go when things look too near depends on the headset, so the
/// words beside the setting don't say one.
#[test]
fn a_room_taken_to_be_farther_away_looks_nearer_with_two_cameras_and_farther_with_one() {
    for (headset, two) in [(Headset::outward(), true), (Headset::single(), false)] {
        let mut trial = Trial::new(headset);
        let nearer = [1.5, 5.0].map(|chosen| {
            trial.settings.room_distance = chosen;
            let seen = trial.errors(&standing, 1000 * MS, 1040 * MS);
            let right = eyes(&standing(0.0))[1];
            // Seen farther to the right by the left eye: that looks nearer.
            // The floor is where it is.
            let high = seen[0].pixels.iter().flatten().filter(|(point, _)| point.y > 0.9);
            let mut all: Vec<f32> = high.filter_map(|(point, left)| Some(left[0] - seen[1].of(&right, *point)?[0])).collect();
            all.sort_by(f32::total_cmp);
            share(&all, 0.5)
        });
        eprintln!("two cameras {two}: nearer by {nearer:.2?} degrees with 1.5 and 5 m");
        assert_eq!(nearer[1] > nearer[0] + 0.3, two);
        assert_eq!(nearer[1] < nearer[0] - 0.3, !two);
    }
}

#[test]
fn without_a_floor_it_is_still_better_than_infinitely_far_away() {
    let mut trial = Trial::new(Headset::outward());
    // The room isn't set up.
    trial.floor = None;
    let [places_before, depth_before, places, depth] = before_and_now(&mut trial, "no floor", 1000 * MS, 1040 * MS);
    assert!(share(&places, 0.5) < share(&places_before, 0.5) * 0.5 && share(&depth, 0.5) < share(&depth_before, 0.5) * 0.5);
}

/// Somebody who walks to the side and turns, both rather quickly.
fn walking(secs: f64) -> Placement {
    let moved = (secs - 1.0) as f32;
    Placement::new(Vec3::new(0.7 * moved, 1.62 + 0.1 * moved, 0.1), Quat::from_rotation_y(0.8 * moved) * Quat::from_rotation_x(-0.25))
}

/// What a moving head sees of three pictures, 30 a second, at 90 refreshes a
/// second, in degrees and sorted by size: how far off things are, how much too
/// near or too far away they look, and how far each of them goes to and fro in
/// the room from one refresh to the next.
fn while_moving(trial: &mut Trial, path: &dyn Fn(f64) -> Placement) -> [Vec<f32>; 3] {
    // Points of the room straight ahead and around there.
    let eye = eyes(&path(1.05))[0];
    let points: Vec<Vec3> = (0..169)
        .map(|at| Vec3::new((at % 13) as f32 / 12.0 - 0.5, (at / 13) as f32 / 12.0 - 0.7, -1.0).normalize())
        .map(|d| eye.rotation() * d)
        .map(|d| eye.translation() + d * seen(eye.translation(), d).0)
        .collect();
    let (mut places, mut depth) = (Vec::new(), Vec::new());
    let refreshes = (0..7).map(|refresh| {
        let (taken_ns, now_ns) = ((1000 + refresh / 3 * 33) * MS, 1040 * MS + refresh * 11 * MS);
        let (head, errors) = (path(now_ns as f64 / 1e9), trial.errors(path, taken_ns, now_ns));
        places.extend(errors[0].sorted());
        depth.extend(depth_errors(&head, &errors));
        points.iter().map(|point| errors[0].of(&eyes(&head)[0], *point)).collect()
    });
    let off: Vec<Vec<Option<[f32; 2]>>> = refreshes.collect();
    let pairs = off.windows(2).flat_map(|pair| pair[0].iter().zip(&pair[1]).filter_map(|(a, b)| a.as_ref().zip(b.as_ref())));
    let mut all = [places, depth, pairs.map(|(a, b)| (a[0] - b[0]).hypot(a[1] - b[1])).collect()];
    all.iter_mut().for_each(|sorted| sorted.sort_by(f32::total_cmp));
    all
}

#[test]
fn things_stand_still_between_the_pictures_while_the_head_moves() {
    let mut trial = Trial::new(Headset::outward());
    let mut jumps = [true, false].map(|turns_only| {
        trial.turns_only = turns_only;
        let [.., jumps] = while_moving(&mut trial, &walking);
        told(if turns_only { "from refresh to refresh, before" } else { "from refresh to refresh, now" }, &jumps);
        jumps
    });
    let [before, now] = &mut jumps;
    assert!(now.len() > 400, "{}", now.len());
    assert!(share(before, 0.5) > 0.15 && share(before, 0.9) > 0.3, "this test sees no difference");
    assert!(share(now, 0.5) < 0.06 && share(now, 0.9) < 0.12);
}

/// Somebody who only turns, with a hundred degrees a second.
fn turning(secs: f64) -> Placement {
    Placement::new(Vec3::new(0.0, 1.62, 0.1), Quat::from_rotation_y(1.75 * (secs - 1.0) as f32) * Quat::from_rotation_x(-0.25))
}

/// Somebody who only goes to the side, with a metre a second.
fn aside(secs: f64) -> Placement {
    Placement::new(Vec3::new((secs - 1.0) as f32, 1.62, 0.1), Quat::from_rotation_x(-0.25))
}

#[test]
fn one_camera_that_takes_row_after_row_keeps_the_room_in_its_place_too() {
    let mut trial = Trial::new(Headset::single());
    let ways: [(&str, &dyn Fn(f64) -> Placement); 2] = [("turning", &turning), ("going aside", &aside)];
    for (what, path) in ways {
        let all = while_moving(&mut trial, path);
        for (kind, sorted) in ["places", "depth", "from refresh to refresh"].iter().zip(&all) {
            told(&format!("one camera, {what}, {kind}"), sorted);
        }
        // Rows in the wrong order would be off by up to three degrees.
        assert!(share(&all[0], 0.5) < 0.25 && share(&all[0], 0.9) < 0.65 && share(&all[2], 0.9) < 0.2, "{what}");
    }
}

/// Everything together: the lenses, the room, and a delay that is off by as
/// much as the driver host's was in the one and is in the other.
#[test]
fn the_room_is_steady_and_in_its_place_for_a_head_that_turns_or_walks() {
    let mut trial = Trial::new(Headset::outward());
    let ways: [(&str, &dyn Fn(f64) -> Placement); 2] = [("turning", &turning), ("going aside", &aside)];
    for (what, path) in ways {
        let [before, now] = [(true, 4 * MS), (false, MS)].map(|(before, early_ns)| {
            (trial.turns_only, trial.plain_lenses, trial.early_ns) = (before, before, early_ns);
            let all = while_moving(&mut trial, path);
            for (kind, sorted) in ["places", "depth", "from refresh to refresh"].iter().zip(&all) {
                told(&format!("{what}, {kind}, {}", if before { "before" } else { "now" }), sorted);
            }
            all.map(|sorted| [share(&sorted, 0.5), share(&sorted, 0.9)])
        });
        let ([places, depth, steps], [places_before, depth_before, steps_before]) = (now, before);
        assert!(places[0] < 0.25 && depth[0] < 0.2 && depth[1] < 0.6 && steps[1] < 0.2, "{what}: {now:?}");
        assert!(places_before[0] > 2.0 && depth_before[0] > 2.0 && steps_before[1] > steps[1] * 2.0, "this test sees no difference: {before:?}");
    }
}

/// Not a check: pictures for whoever wants to see what the numbers mean.  What
/// the left eye should see, what it saw, and what it sees.
#[test]
fn pictures_of_the_room() {
    if std::env::var_os("OPENVRX_PICTURES").is_none() {
        return;
    }
    let (taken_ns, now_ns) = (1000 * MS, 1060 * MS);
    for (name, headset) in [("outward", Headset::outward()), ("single", Headset::single())] {
        let mut trial = Trial::new(headset);
        trial.bench = Bench::with(screen(760, VIEW));
        let head = walking(now_ns as f64 / 1e9);
        let look = |from: &Placement, d: Vec3| {
            let d = from.rotation() * d;
            let (away, index, axis) = seen(from.translation(), d);
            color(from.translation() + d * away, index, axis)
        };
        let real = trial.bench.encoded([760; 2], |x, y| {
            let [x, y] = [x, y].map(|v| (v as f32 + 0.5) / 760.0 * 2.0 * SIDE - SIDE);
            look(&eyes(&head)[0], Vec3::new(x, -y, -1.0))
        });
        trial.bench.picture.eyes = Some([EyeView { pose: Placement::default(), fov: VIEW }; 2]);
        trial.bench.picture.world =
            vec![Drawn { shape: Shape::View { fov: VIEW, drawn_for: Placement::default() }, ..Bench::view(real, Placement::default()) }];
        save(&format!("{name}-real"), &trial.bench.draw()[0]);
        trial.bench.picture.world.clear();
        let headset = &trial.headset;
        let texels = headset.texels(|camera, at| {
            look(&headset.camera(&walking, taken_ns, camera, at[1]), ray(&headset.info.lens[camera].expect("it is known"), at))
        });
        let frame = headset.frame(&walking, taken_ns, None, texels);
        for (turns_only, what) in [(true, "before"), (false, "now")] {
            trial.turns_only = turns_only;
            let (feed, mut layer) = trial.layer();
            feed.publish(frame.clone());
            for (eye, image) in ["left", "right"].iter().zip(trial.draw(&mut layer, &head, now_ns)) {
                save(&format!("{name}-{what}-{eye}"), &image);
            }
        }
    }
}

/// How long the graphics card needs for the camera all around in both eyes of
/// a headset with 1718 by 1680 pixels each.
#[test]
#[ignore = "measures the graphics card, which needs a PC that does nothing else"]
fn how_long_the_camera_takes_on_the_card() {
    let fov = Fov { left: -1.23, right: 1.23, up: 1.23, down: -1.23 };
    let mut bench = match Bench::on(AdapterChoice::First, screen(1700, fov)) {
        Ok(bench) => bench,
        Err(e) => return eprintln!("skipped: there is no graphics card to try it on ({e})"),
    };
    let lens = Lens::from_pixels([270.0; 2], [320.0, 233.0], [640, 480], Bend::Fisheye([0.19, 0.023, -0.19, 0.07])).unwrap();
    let image = bench.encoded([1280, 480], |x, y| [(x * 7) as u8, (y * 5) as u8, (x ^ y) as u8, 255]);
    bench.look(facing(0.05, 0.02));
    let around = |known: bool, by_rows: bool| {
        [-1.0f32, 1.0].map(|side| {
            let taken_at = Placement::new(
                Vec3::new(side * 0.06, 0.0, -0.06),
                Quat::from_rotation_y(-side * 0.45) * Quat::from_rotation_x(-0.35),
            );
            let last = if by_rows { facing(0.01, 0.0).then(&taken_at) } else { taken_at };
            let room = known.then_some(RoomShape { middle: Vec3::ZERO, distance: 2.5, floor: Some(-1.6) });
            let (place, eye) = (CameraPlace::Around { lens, taken_at: [taken_at, last], room }, usize::from(side > 0.0));
            CameraPicture { eye: Some(eye), image: image.clone(), part: FrameLayout::LeftRight.part(eye), tone: AS_IT_IS, place }
        })
    };
    let mut progress = Progress::new(&bench.gpu).expect("a fence and queries");
    let mut took = |bench: &Bench| {
        let mut all: Vec<Duration> = Vec::new();
        while all.len() < 1500 {
            progress.begin();
            bench.painter.draw(&bench.canvas, &bench.picture).expect("drawing works");
            let work = progress.end().expect("signalling works");
            // SAFETY: plain COM call on this thread's context.
            unsafe { bench.gpu.context.Flush() };
            while progress.done() < work {
                std::hint::spin_loop();
            }
            while let Some((_, measured)) = progress.measured() {
                all.extend(measured);
            }
        }
        // The first ones wake the card up.
        let mut last = all.split_off(500);
        last.sort_unstable();
        last[last.len() / 2].as_secs_f64() * 1e6
    };
    for round in 0..3 {
        for (known, by_rows) in [(false, true), (false, false), (true, false), (true, true)] {
            bench.picture.camera = around(known, by_rows).to_vec();
            eprintln!("round {round}, room {known}, by rows {by_rows}: {:.0} µs", took(&bench));
        }
    }
}
