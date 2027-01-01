//! One picture of both eyes, for headsets with lenses of many kinds.  All of
//! them are made up; only their proportions are like those of real ones.

use glam::Vec2;
use openvrx_ipc::shared::{MIRROR_UPRIGHT, MIRROR_WHOLE};

use super::super::super::picture::{Drawn, Look, Shape};
use super::*;

/// What can be seen of an image, as how far from its middle it goes in a
/// direction of `x` and `y`, in parts of the image.  The nose is at positive x.
type Lens = fn(Vec2) -> f32;

/// A made-up headset, and what a program draws for it.
struct Headset {
    name: &'static str,
    /// Tangents to the own side, to the nose, up and down.
    fov: [f32; 4],
    /// How far each eye is turned outwards, in degrees.
    cant: f32,
    /// Programs draw with eyes that look straight ahead.
    straight: bool,
    /// What its driver says about the lens, as a mesh.
    mesh: Option<Lens>,
    /// What programs leave out by themselves.
    mask: Option<Lens>,
}

/// A polygon with this many sides whose corners are cut a little.
fn octagon(way: Vec2) -> f32 {
    let side = |n: i32| way.dot(Vec2::from_angle(n as f32 * std::f32::consts::FRAC_PI_4));
    let reach = 0.5 / (0..8).map(side).fold(f32::MIN, f32::max);
    reach.min(0.525)
}

fn round(_: Vec2) -> f32 {
    0.5
}

fn smaller(_: Vec2) -> f32 {
    0.46
}

/// Nearly the whole image, with round corners and one cut off by the nose.
fn rounded(way: Vec2) -> f32 {
    let nose = if way.x > 0.0 && way.y > 0.0 { 0.62 / (way.x + way.y) } else { f32::INFINITY };
    (0.5 / (way.x.abs().powi(6) + way.y.abs().powi(6)).powf(1.0 / 6.0)).min(nose)
}

/// Wide to the own side, narrow towards the nose, and lower than high.
fn skewed(way: Vec2) -> f32 {
    let (across, down) = (if way.x < 0.0 { 0.5 } else { 0.4 }, if way.y > 0.0 { 0.5 } else { 0.38 });
    1.0 / Vec2::new(way.x / across, way.y / down).length()
}

/// Its middle isn't that of the image at all: the image goes on far beyond it
/// towards the nose.
fn aside(way: Vec2) -> f32 {
    let (middle, radius) = (Vec2::new(-0.12, 0.05), 0.24);
    let along = way.dot(middle);
    along + (along * along - middle.length_squared() + radius * radius).sqrt()
}

const HEADSETS: [Headset; 11] = [
    Headset { name: "canted", fov: [1.35, 1.0, 1.15, 1.15], cant: 5.0, straight: false, mesh: Some(octagon), mask: Some(octagon) },
    Headset { name: "canted, straight cameras", fov: [1.35, 1.0, 1.15, 1.15], cant: 5.0, straight: true, mesh: Some(octagon), mask: Some(octagon) },
    Headset { name: "canted, straight, own mask", fov: [1.35, 1.0, 1.15, 1.15], cant: 5.0, straight: true, mesh: None, mask: Some(smaller) },
    Headset { name: "round", fov: [1.35, 1.2, 1.4, 1.4], cant: 0.0, straight: false, mesh: Some(round), mask: Some(round) },
    Headset { name: "round, larger mask", fov: [1.35, 1.2, 1.4, 1.4], cant: 0.0, straight: false, mesh: Some(round), mask: Some(smaller) },
    Headset { name: "round, no mesh", fov: [1.35, 1.2, 1.4, 1.4], cant: 0.0, straight: false, mesh: None, mask: Some(round) },
    Headset { name: "rounded corners", fov: [1.15, 0.95, 1.0, 1.0], cant: 0.0, straight: false, mesh: Some(rounded), mask: Some(rounded) },
    Headset { name: "wide and low", fov: [1.6, 1.1, 1.15, 1.35], cant: 0.0, straight: false, mesh: Some(skewed), mask: Some(skewed) },
    Headset { name: "nothing hidden", fov: [1.2, 1.0, 1.1, 1.1], cant: 0.0, straight: false, mesh: None, mask: None },
    Headset { name: "very lopsided", fov: [2.0, 0.6, 0.9, 1.3], cant: 0.0, straight: false, mesh: Some(skewed), mask: Some(skewed) },
    Headset { name: "off the middle", fov: [1.6, 1.6, 1.4, 1.4], cant: 0.0, straight: false, mesh: Some(aside), mask: Some(aside) },
];

/// The part of an image a lens shows, for the left eye or the right one.
fn reach(lens: Lens, eye: usize, way: Vec2) -> f32 {
    lens(if eye == 0 { way } else { Vec2::new(-way.x, way.y) })
}

impl Headset {
    fn geometry(&self, size: u32) -> DisplayGeometry {
        let mut display = display();
        display.recommended_size = [size, size];
        display.straight_cameras = self.straight;
        let [out, nose, up, down] = self.fov;
        for (n, (eye, side)) in display.eyes.iter_mut().zip([-1.0f32, 1.0]).enumerate() {
            let [left, right] = if n == 0 { [-out, nose] } else { [-nose, out] };
            eye.fov = Fov { left, right, up, down: -down };
            let turn = Quat::from_rotation_y(-side * self.cant.to_radians());
            eye.eye_to_head = Placement::new(Vec3::new(side * 0.032, 0.0, 0.0), turn).rows();
            // What is outside of the lens, as thin wedges.
            const WEDGES: usize = 72;
            let wedge = |lens: Lens, k: usize| {
                let at = |k: usize, times: Option<f32>| {
                    let way = Vec2::from_angle(k as f32 / WEDGES as f32 * std::f32::consts::TAU);
                    (way * times.unwrap_or_else(|| reach(lens, n, way)) + 0.5).to_array()
                };
                [[at(k, None), at(k + 1, None), at(k, Some(2.0))], [at(k + 1, None), at(k, Some(2.0)), at(k + 1, Some(2.0))]].concat()
            };
            eye.hidden_area = self.mesh.map_or(Vec::new(), |lens| (0..WEDGES).flat_map(|k| wedge(lens, k)).collect());
        }
        display
    }
}

/// How bright the room is.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Light {
    /// Nothing in it is anywhere near black.
    Day,
    /// All of it is black but for a few lamps.
    Night,
    /// As by day, but programs darken their images towards the edges.
    Vignette,
}

/// What is seen of a room with patterned walls from a place in a direction.
fn room(from: Vec3, way: Vec3, light: Light) -> [u8; 4] {
    const LEAST: Vec3 = Vec3::new(-2.6, -1.4, -3.2);
    const MOST: Vec3 = Vec3::new(2.4, 1.6, 3.0);
    // The table before the wall ahead.
    let table = (-0.75 - from.y) / way.y;
    let on_table = from + way * table;
    let on_table = (way.y < 0.0 && on_table.x.abs() < 0.9 && on_table.z < -0.7 && on_table.z > -1.7).then_some((on_table, 6usize));
    let (at, face) = on_table.unwrap_or_else(|| {
        let ahead = Vec3::select(way.cmpgt(Vec3::ZERO), MOST, LEAST);
        let far = (ahead - from) / way;
        let axis = if far.x < far.y && far.x < far.z { 0 } else if far.y < far.z { 1 } else { 2 };
        (from + way * far[axis], axis * 2 + usize::from(way[axis] > 0.0))
    });
    let on = match face / 2 {
        0 => Vec2::new(at.z, at.y),
        1 => Vec2::new(at.x, at.z),
        _ => Vec2::new(at.x, at.y),
    };
    if light == Light::Night {
        let lamp = (on - (on / 1.3).round() * 1.3).length() < 0.12 && !matches!(face, 1 | 2 | 6);
        return if lamp { [255, 230, 180, 255] } else { [0, 0, 0, 255] };
    }
    let colors = [[190, 120, 100], [110, 150, 190], [150, 140, 125], [215, 215, 210], [130, 175, 130], [180, 150, 190], [205, 170, 110]];
    let tile = (on / 0.25).floor();
    let lines = (on / 0.25 - tile).min_element() < 0.06;
    let shade = if lines { 0.7 } else if (tile.x + tile.y).rem_euclid(2.0) < 1.0 { 1.0 } else { 0.86 };
    let [r, g, b] = colors[face].map(|c: u8| (f32::from(c) * shade) as u8);
    [r, g, b, 255]
}

/// The VR View of a headset in that room.
struct Watched<'a> {
    headset: &'a Headset,
    viewer: Viewer,
    light: Light,
    at_ns: u64,
}

impl<'a> Watched<'a> {
    fn new(headset: &'a Headset, size: u32, light: Light) -> Self {
        let viewer = Viewer { bench: Bench::with(headset.geometry(size)), view: View::default() };
        Self { headset, viewer, light, at_ns: 1_000_000_000 }
    }

    /// Draw what both eyes see, as a program would.
    fn draw(&mut self, head: Quat) {
        let bench = &mut self.viewer.bench;
        let geometry = Arc::clone(&bench.canvas.geometry);
        let head = Placement::new(Vec3::ZERO, head);
        let world = [0, 1].map(|n| {
            let camera = geometry.camera(n);
            let (fov, pose) = (camera.fov, head.then(&Placement::from_rows(&camera.eye_to_head)));
            let size = geometry.recommended_size;
            let image = bench.encoded(size, |x, y| {
                let uv = Vec2::new((x as f32 + 0.5) / size[0] as f32, (y as f32 + 0.5) / size[1] as f32);
                let off = uv - 0.5;
                let left = self.headset.mask.map_or(1.0, |lens| reach(lens, n, off.normalize_or(Vec2::X)) - off.length());
                if left < 0.0 {
                    return [0, 0, 0, 255];
                }
                let way = pose.rotation() * Vec3::new(fov.left + uv.x * fov.width(), fov.up - uv.y * fov.height(), -1.0);
                let mut color = room(pose.translation(), way, self.light);
                if self.light == Light::Vignette {
                    let left = 0.35 + 0.65 * (left / 0.25).clamp(0.0, 1.0).sqrt();
                    color[..3].iter_mut().for_each(|c| *c = (f32::from(*c) * left) as u8);
                }
                color
            });
            Drawn { eye: Some(n), image, look: Look { opaque: true, ..Look::default() }, shape: Shape::View { fov, drawn_for: pose } }
        });
        bench.picture.world = world.into();
        bench.picture.eyes = Some(super::super::super::plan::eyes_of(&geometry, &head));
        bench.painter.draw(&bench.canvas, &bench.picture).expect("drawing works");
    }

    /// What the VR View gets of what was drawn last.
    fn shown(&mut self, request: MirrorRequest, head: Quat) -> Pixels {
        let bench = &self.viewer.bench;
        self.at_ns += 25_000_000;
        self.viewer.view.draw(&bench.painter, &bench.canvas, request, head, false, self.at_ns).expect("the view is drawn");
        let ring = self.viewer.view.ring.as_mut().expect("pictures of a size");
        ring.slots.iter_mut().for_each(|slot| slot.1 = Slot::Free);
        let pixels = bench.read(&ring.small.texture);
        bench.complaints();
        pixels
    }

    fn look(&mut self, request: MirrorRequest, head: Quat) -> Pixels {
        self.draw(head);
        self.shown(request, head)
    }

    /// Somebody looks around in the room for some seconds.
    fn look_around(&mut self, request: MirrorRequest, seconds: f32) -> Pixels {
        let mut last = None;
        for n in 0..(seconds * 10.0) as u32 {
            let head = around(n as f32 / 10.0);
            self.at_ns += 75_000_000;
            last = Some(self.look(request, head));
        }
        last.expect("a picture")
    }
}

/// How a head moves that looks around slowly.
fn around(t: f32) -> Quat {
    Quat::from_rotation_y((t * 0.9).sin() * 0.14) * Quat::from_rotation_x((t * 0.63).sin() * 0.1 - 0.05) * Quat::from_rotation_z((t * 0.4).sin() * 0.03)
}

/// The shapes of window that are tried, and the whole picture.
const SHAPES: [(&str, [u32; 2], u32); 4] =
    [("16x9", [16, 9], 0), ("4x3", [4, 3], 0), ("21x9", [21, 9], 0), ("whole", [16, 9], MIRROR_WHOLE)];

fn combined([width, height]: [u32; 2], high: u32, flags: u32) -> MirrorRequest {
    MirrorRequest { width: high * width / height, height: high, flags: flags | MIRROR_COMBINED, margin: 0.0, ..STEADY }
}

/// How large the images are in the tests that nobody looks at.
const SMALL: u32 = 200;
/// Long enough for somebody who looks around to have it learnt.
const A_WHILE_S: f32 = 10.0;

impl Headset {
    /// Whether the driver says all about what programs leave out.
    fn is_told(&self) -> bool {
        let ways = || (0..64).map(|n| Vec2::from_angle(n as f32 / 64.0 * std::f32::consts::TAU));
        match (self.mesh, self.mask) {
            (Some(mesh), Some(mask)) => ways().all(|way| (mesh(way) - mask(way)).abs() < 1e-4),
            (None, None) => true,
            _ => false,
        }
    }
}

impl Watched<'_> {
    /// The window the picture has while the head keeps still.
    fn window(&mut self, shape: f32, flags: u32) -> Window {
        let known = self.viewer.view.eyes.as_mut().expect("a picture was drawn");
        known.joined.as_mut().expect("both eyes as one").pair.window(&combined([16, 9], 90, flags), shape)
    }
}

/// The least light in a picture, and where it is.
fn darkest_place(pixels: &Pixels) -> (u8, [u32; 2]) {
    let places = (0..pixels.size[1]).flat_map(|y| (0..pixels.size[0]).map(move |x| [x, y]));
    places.map(|[x, y]| (pixels.at(x, y).into_iter().max().unwrap_or(0), [x, y])).min().expect("a pixel")
}

/// No colour of the room by day is darker than this, neither where images go
/// over into each other nor where a line is.
const NEVER_DARKER: u8 = 95;

#[test]
fn nothing_that_a_lens_hides_is_ever_in_the_picture() {
    for headset in &HEADSETS {
        let mut watched = Watched::new(headset, SMALL, Light::Day);
        if !headset.is_told() {
            watched.look_around(combined([16, 9], 72, 0), A_WHILE_S);
        }
        for (name, shape, flags) in SHAPES {
            let still = combined(shape, 72, flags);
            let steady = MirrorRequest { margin: 0.05, flags: still.flags | MIRROR_STEADY | MIRROR_UPRIGHT, ..still };
            let mut look = |what: &str, request: MirrorRequest, head: Quat| {
                let (light, at) = darkest_place(&watched.look(request, head));
                assert!(light >= NEVER_DARKER, "{}, {name}, {what}: {light} at {at:?}", headset.name);
            };
            look("still", still, Quat::IDENTITY);
            look("straight ahead in the middle", MirrorRequest { flags: still.flags | MIRROR_SYMMETRIC, ..still }, Quat::IDENTITY);
            for n in 0..8 {
                look("while the head turns", steady, around(n as f32 * 0.35));
            }
        }
    }
}

#[test]
fn a_dark_room_changes_nothing() {
    for headset in &HEADSETS {
        let mut watched = Watched::new(headset, SMALL, Light::Night);
        let request = combined([16, 9], 36, 0);
        watched.look(request, Quat::IDENTITY);
        let windows = |watched: &mut Watched| SHAPES.map(|(_, [w, h], flags)| watched.window(w as f32 / h as f32, flags));
        let before = windows(&mut watched);
        for _ in 0..2 {
            watched.look_around(request, A_WHILE_S / 2.0);
            assert_eq!(windows(&mut watched), before, "{}", headset.name);
        }
    }
}

#[test]
fn both_eyes_show_clearly_more_than_one_of_every_headset() {
    for headset in &HEADSETS {
        let mut watched = Watched::new(headset, SMALL, Light::Day);
        watched.look(combined([16, 9], 36, 0), Quat::IDENTITY);
        if !headset.is_told() {
            watched.look_around(combined([16, 9], 36, 0), A_WHILE_S);
        }
        let known = watched.viewer.view.eyes.as_ref().expect("a picture was drawn");
        // One eye alone, without what it doesn't show either.
        let rims = known.joined.as_ref().expect("both eyes as one").ends.now;
        let one = known.eyes[0].ending(&rims[0], [SMALL; 2]);
        for (name, [width, height], flags) in SHAPES {
            let shape = width as f32 / height as f32;
            let alone = one.window(&MirrorRequest { flags: MIRROR_STEADY, ..STEADY }, shape).edges;
            let both = watched.window(shape, flags).edges;
            let more = (both.width() * both.height()) / (alone.width() * alone.height());
            println!("{}, {name}: {more:.2} times as much, {:.2} wide instead of {:.2}", headset.name, both.width(), alone.width());
            // Least where both eyes of a round lens see nearly the same.
            assert!(more > 1.08, "{}, {name}: {more}", headset.name);
        }
    }
}

/// How many pixels what the right eye adds is beside of where the left one would
/// see it, at most, in any of some bands from the top to the table.
fn beside(shown: &Pixels, edges: Fov) -> i32 {
    const BANDS: u32 = 5;
    const FARTHEST: i32 = 9;
    let [width, height] = shown.size;
    // The table is left out: it is much closer than what is behind it.
    let band = height * 5 / 9 / BANDS;
    let wanted = |x: i32, y: u32| {
        let uv = Vec2::new((x as f32 + 0.5) / width as f32, (y as f32 + 0.5) / height as f32);
        let way = Vec3::new(edges.left + uv.x * edges.width(), edges.up - uv.y * edges.height(), -1.0);
        f32::from(room(Vec3::new(-0.032, 0.0, 0.0), way, Light::Day)[1])
    };
    let off = |n: u32, shift: i32| {
        // However bright it is.
        let (mut own, mut both, mut others) = (0.0, 0.0, 0.0);
        for y in n * band..(n + 1) * band {
            for x in width * 2 / 3..width * 9 / 10 {
                let (a, b) = (f32::from(shown.at(x, y)[1]), wanted(x as i32 + shift, y));
                (own, both, others) = (own + a * a, both + a * b, others + b * b);
            }
        }
        own - both * both / others
    };
    let best = |n: u32| (-FARTHEST..=FARTHEST).min_by(|a, b| off(n, *a).total_cmp(&off(n, *b))).unwrap_or(FARTHEST);
    (0..BANDS).map(|n| best(n).abs()).max().unwrap_or(FARTHEST)
}

#[test]
fn the_lines_go_on_from_one_eye_to_the_other() {
    for headset in HEADSETS.iter().filter(|headset| headset.is_told()) {
        for light in [Light::Day, Light::Vignette] {
            let mut watched = Watched::new(headset, SMALL * 2, light);
            let request = combined([16, 9], 288, 0);
            let mut look = |times: usize| (0..times).map(|_| watched.look(request, Quat::IDENTITY)).last().expect("a picture");
            let shown = [look(3), look(25)];
            let edges = watched.window(16.0 / 9.0, 0).edges;
            let off = shown.map(|shown| beside(&shown, edges));
            println!("{}, {light:?}: {off:?} pixels of 512", headset.name);
            assert!(off.iter().all(|off| *off <= 2), "{}, {light:?}: {off:?}", headset.name);
        }
    }
}

#[test]
fn what_was_learnt_is_still_known_when_the_view_opens_again() {
    let headset = HEADSETS.iter().find(|headset| headset.name == "canted, straight, own mask").expect("a headset without a mesh");
    let mut watched = Watched::new(headset, SMALL, Light::Day);
    let request = combined([16, 9], 72, 0);
    assert!(darkest_place(&watched.look(request, Quat::IDENTITY)).0 < 10, "nobody can know it at first");
    watched.look_around(request, A_WHILE_S);
    let learnt = watched.window(16.0 / 9.0, 0);
    let block = zeroed();
    // Nobody looks.
    assert!(watched.viewer.view.wanted(&block, 60_000_000_000, 11_111_111).is_none());
    assert!(watched.viewer.view.eyes.is_none());
    assert!(darkest_place(&watched.look(request, Quat::IDENTITY)).0 >= NEVER_DARKER, "nothing black in the first picture");
    assert_eq!(watched.window(16.0 / 9.0, 0), learnt);
    // Another headset is another thing.
    let other = DisplayGeometry { refresh_hz: 72.0, ..headset.geometry(SMALL) };
    watched.viewer.bench.canvas.geometry = Arc::new(other);
    watched.look(request, Quat::IDENTITY);
    assert_ne!(watched.window(16.0 / 9.0, 0), learnt);
}

#[test]
fn what_was_learnt_stays_when_somebody_turns_the_ipd_knob() {
    let headset = HEADSETS.iter().find(|headset| headset.name == "canted, straight, own mask").expect("a headset without a mesh");
    let mut watched = Watched::new(headset, SMALL, Light::Day);
    let request = combined([16, 9], 72, 0);
    watched.look_around(request, A_WHILE_S);
    let turn = |millimetres: f32, watched: &mut Watched| {
        let mut geometry = headset.geometry(SMALL);
        geometry.eyes[0].eye_to_head[0][3] -= millimetres / 2000.0;
        geometry.eyes[1].eye_to_head[0][3] += millimetres / 2000.0;
        assert!(watched.viewer.bench.canvas.move_eyes(&Arc::new(geometry)), "the images still fit");
    };
    for step in 1..=5 {
        turn(step as f32 * 0.1, &mut watched);
        assert!(darkest_place(&watched.look(request, Quat::IDENTITY)).0 >= NEVER_DARKER, "nothing black after step {step}");
    }
    let known = watched.viewer.view.eyes.as_ref().expect("a picture was drawn");
    assert!(Arc::ptr_eq(&known.of, &watched.viewer.bench.canvas.geometry), "but it is drawn for the new places");
    // Also when nobody looked meanwhile.
    assert!(watched.viewer.view.wanted(&zeroed(), 60_000_000_000, 11_111_111).is_none());
    turn(2.0, &mut watched);
    assert!(darkest_place(&watched.look(request, Quat::IDENTITY)).0 >= NEVER_DARKER, "nothing black in the first picture");
}

#[test]
fn the_pictures_keep_their_size_while_the_window_eases() {
    let headset = HEADSETS.iter().find(|headset| headset.name == "canted, straight, own mask").expect("a headset without a mesh");
    let mut watched = Watched::new(headset, SMALL, Light::Day);
    // Larger than the images, so that the picture has as many pixels as the
    // window shows of them.
    let request = combined([16, 9], 720, 0);
    let mut sizes = vec![watched.look(request, Quat::IDENTITY).size];
    for n in 0..(A_WHILE_S * 40.0) as u32 {
        let head = around(n as f32 / 40.0);
        // The room doesn't matter while nothing is learnt.
        let size = if n % 4 == 0 { watched.look(request, head) } else { watched.shown(request, head) }.size;
        if sizes.last() != Some(&size) {
            sizes.push(size);
        }
    }
    assert_eq!(sizes.len(), 2, "one before and one after it was learnt, or every picture on its way is lost: {sizes:?}");
}

#[test]
fn a_view_that_waits_goes_on_while_the_window_eases() {
    let headset = HEADSETS.iter().find(|headset| headset.name == "canted, straight, own mask").expect("a headset without a mesh");
    let mut watched = Watched::new(headset, SMALL, Light::Day);
    // Smaller than the images, so that those that wait are made smaller too.
    let request = MirrorRequest { latency_ms: 100, ..combined([16, 9], 72, MIRROR_STEADY) };
    let (mut came, mut last) = (Vec::new(), None);
    for n in 0..(A_WHILE_S * 40.0) as u32 {
        let head = around(n as f32 / 40.0);
        if n % 4 == 0 {
            watched.draw(head);
        }
        watched.shown(request, head);
        let next = watched.viewer.view.ring.as_ref().map(|ring| ring.next);
        came.push(next != last);
        last = next;
    }
    let first = watched.viewer.view.eyes.as_ref().and_then(|known| known.joined.as_ref()).expect("both eyes as one").ends.now;
    assert!(first[0][0] < 0.48, "it is learnt: {first:?}");
    let missing: Vec<usize> = came.iter().enumerate().skip(8).filter(|(_, came)| !**came).map(|(n, _)| n).collect();
    assert!(missing.is_empty(), "the view stands still at {missing:?}");
}

/// Pictures of all of them, by day and by night, for people to look at:
/// `OVX_VIEW_PICTURES` names the folder.
#[test]
#[ignore = "only makes pictures"]
fn pictures_of_all_headsets() {
    let folder = std::path::PathBuf::from(std::env::var_os("OVX_VIEW_PICTURES").expect("OVX_VIEW_PICTURES is missing"));
    let only = std::env::var("OVX_VIEW_ONLY").unwrap_or_default();
    const HIGH: u32 = 300;
    for headset in HEADSETS.iter().filter(|headset| headset.name.contains(&only)) {
        for light in [Light::Day, Light::Night, Light::Vignette] {
            // Each row another shape: at first, after a while, and turned.
            let mut watched = Watched::new(headset, 700, light);
            let mut rows: Vec<Vec<Pixels>> = Vec::new();
            for (n, (_, shape, flags)) in SHAPES.into_iter().enumerate() {
                let request = combined(shape, HIGH, flags);
                let first = watched.look(request, Quat::IDENTITY);
                watched.look_around(request, if n == 0 { 8.0 } else { 0.2 });
                let after = watched.look(request, Quat::IDENTITY);
                let steady = MirrorRequest { margin: 0.05, flags: request.flags | MIRROR_STEADY | MIRROR_UPRIGHT, ..request };
                let turned = watched.look_around(steady, 1.0);
                rows.push(vec![first, after, turned]);
            }
            let widths = [0, 1, 2].map(|n| rows.iter().map(|row| row[n].size[0] + 6).max().unwrap_or(0));
            let size = [widths.iter().sum::<u32>(), rows.iter().map(|row| row.iter().map(|p| p.size[1]).max().unwrap_or(0) + 6).sum::<u32>()];
            let mut sheet = image::RgbImage::from_pixel(size[0], size[1], image::Rgb([255, 0, 255]));
            let mut top = 0;
            for row in &rows {
                let mut left = 0;
                for (pixels, width) in row.iter().zip(widths) {
                    for (n, pixel) in pixels.data.iter().enumerate() {
                        sheet.put_pixel(left + n as u32 % pixels.size[0], top + n as u32 / pixels.size[0], image::Rgb([pixel[0], pixel[1], pixel[2]]));
                    }
                    left += width;
                }
                top += row.iter().map(|p| p.size[1]).max().unwrap_or(0) + 6;
            }
            sheet.save(folder.join(format!("{}-{light:?}.png", headset.name.replace(", ", "-").replace(' ', "_")))).expect("a picture is saved");
        }
    }
}
