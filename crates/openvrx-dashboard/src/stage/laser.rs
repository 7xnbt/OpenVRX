//! What the light of a hand looks like: the ray from the controller to what
//! it points at, and the cursor there.
//!
//! A ray is a thin bright line in a faint glow.  It begins a few centimetres
//! in front of the hand, is brightest soon after, and gets weaker on its way:
//! where it meets something a third of it is left, and where there is nothing
//! it has gone out before it ends.  How that looks depends on how far it
//! reaches, so there is a picture for each of many reaches.  Along the ray
//! they are true to scale, which keeps its beginning the same few centimetres
//! in front of a near panel and of a far one, and what would be behind the
//! end is cut off.
//!
//! Everything is white here.  The overlay gives it its colour.

use std::f32::consts::LN_2;

use glam::{Mat3, Quat, Vec3};
use openvrx_client::space::{Space, TrackingSpace};
use openvrx_ipc::session::{OverlayAnchor, OverlayState};
use openvrx_ipc::shared::{Placement, RoomOrigins};

use super::order;
use crate::geometry::Ray;

/// Pixels of the picture of one ray, and how many pictures are beside and
/// below each other.
const RAY: [u32; 2] = [64, 256];
const RAYS: [u32; 2] = [16, 2];
const COUNT: u32 = RAYS[0] * RAYS[1];
/// Pixels of all of them together.
pub const RAYS_SIZE: [u32; 2] = [RAY[0] * RAYS[0], RAY[1] * RAYS[1]];
/// How many sizes there are of them.  Without smaller ones a ray flickers in
/// the distance.
const RAYS_LEVELS: u32 = 5;
/// Metres the first and the last of them reach.
const REACHES: [f32; 2] = [0.1, 20.0];

/// Metres from the hand to where a ray begins, and to where it is brightest.
const START: f32 = 0.025;
const FULL: f32 = 0.09;
/// The part of it that is left where it meets something.
const LEFT: f32 = 1.0 / 3.0;
/// Width of the bright line in metres close to the hand, and in radians for
/// somebody who looks at it from far away: with 20 pixels for a degree that
/// is two and a half of them, and a thinner line flickers.
const LINE: f32 = 0.0014;
const LINE_SEEN: f32 = 0.0022;
/// Metres from the eye to a hand that points.
const ARM: f32 = 0.5;
/// The glow and the shade around the line: how strong they are, and how much
/// wider.  The shade is what can be seen of a ray in front of white.
const GLOW: (f32, f32) = (0.1, 4.2);
const SHADE: (f32, f32) = (0.75, 2.3);

/// Pixels of a picture of the cursor, each way.
const SPOT: u32 = 128;
/// Pixels of its two pictures together, and how many sizes there are of them.
pub const CURSORS_SIZE: [u32; 2] = [2 * SPOT, SPOT];
const CURSORS_LEVELS: u32 = 5;

/// A picture in all its sizes, each half as large as the one before.  The
/// bytes are those of the overlay's texture, where light is encoded after it
/// was multiplied by alpha.  Drawn on a canvas, where it is the other way
/// round, a faint glow would only have a few steps, and those are seen.
pub type Sizes = Vec<Vec<u8>>;

/// Goes from 0 to 1 while `t` does, without a corner at either end.
pub fn smooth(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// How far a ray has to reach to have a third of its light left after
/// `distance` metres.
pub fn reach_to(distance: f32) -> f32 {
    (distance / (1.0 - LEFT.sqrt())).clamp(REACHES[0], REACHES[1])
}

/// How far a picture reaches.  Each reaches farther than the one before by
/// the same factor.
fn reach_of(picture: u32) -> f32 {
    REACHES[0] * (REACHES[1] / REACHES[0]).powf(picture as f32 / (COUNT - 1) as f32)
}

/// The picture for a ray that reaches this far.  It stays the `last` one as
/// long as that fits, so that a hand at rest never sees two in turns.
pub fn picture_for(reach: f32, last: Option<u32>) -> u32 {
    let exact = (reach / REACHES[0]).ln() / (REACHES[1] / REACHES[0]).ln() * (COUNT - 1) as f32;
    match last {
        Some(last) if (exact - last as f32).abs() < 0.7 => last,
        _ => (exact.round().max(0.0) as u32).min(COUNT - 1),
    }
}

/// Metres from one row of a picture that reaches this far to the next.  The
/// first row is where the ray begins, the last one where it has gone out.
fn row(reach: f32) -> f32 {
    (reach - START) / (RAY[1] - 1) as f32
}

/// Width of the bright line this many metres from the hand.
fn line(along: f32) -> f32 {
    LINE.hypot(LINE_SEEN * ARM.hypot(along))
}

/// Where a ray that reaches this far ends when it meets something.
fn cut(reach: f32) -> f32 {
    reach * (1.0 - LEFT.sqrt())
}

/// Width of a picture that reaches this far, in metres: there is room for the
/// glow all the way to what the ray meets.
fn width(reach: f32) -> f32 {
    9.0 * line(cut(reach))
}

/// How strong a ray that reaches this far is `along` metres from the hand.
fn strength(along: f32, reach: f32) -> f32 {
    // Very short ones have no room for all of the beginning.
    let full = FULL.min(START + 0.3 * (reach - START));
    smooth((along - START) / (full - START)) * (1.0 - along / reach).max(0.0).powi(2)
}

/// Light and alpha of a ray `off` metres beside its middle and `along` metres
/// from the hand.
fn ray(off: f32, along: f32, reach: f32) -> [f32; 2] {
    let width = width(reach);
    // A line needs a few pixels to look like one.
    let line = line(along).max(1.6 * width / RAY[0] as f32);
    let bell = |wider: f32| (-4.0 * LN_2 * (off / line / wider).powi(2)).exp();
    // Nothing is left at the edge of the picture, and nothing of the glow
    // where the ray is cut off: both would be seen as edges.
    let soft = (1.0 - (2.0 * off / width).powi(2)).max(0.0).powi(2);
    let glow = GLOW.0 * bell(GLOW.1) * (1.0 - along / cut(reach)).max(0.0).powi(2);
    let strength = strength(along, reach);
    let light = (bell(1.0) + glow * (1.0 - bell(1.0))) * soft * strength;
    // In front of white this is all there is, so it stays a bit longer.
    let shade = SHADE.0 * bell(SHADE.1) * soft * strength.sqrt();
    [light, over(light, shade)]
}

/// Alpha of something with this much light, that also takes `shade` of what
/// is behind it away.
fn over(light: f32, shade: f32) -> f32 {
    1.0 - (1.0 - light) * (1.0 - shade)
}

/// A picture of white light, given as light and alpha, in all its sizes.
fn sizes(mut pixels: Vec<[f32; 2]>, mut width: usize, count: u32) -> Sizes {
    let byte = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
    let encoded = |v: f32| if v <= 0.003_130_8 { v * 12.92 } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 };
    let mut all = Vec::new();
    for size in 0..count {
        if size > 0 {
            let rows = pixels.chunks_exact(2 * width);
            pixels = rows
                .flat_map(|rows| {
                    let (upper, lower) = rows.split_at(width);
                    let pairs = upper.chunks_exact(2).zip(lower.chunks_exact(2));
                    pairs.map(|(a, b)| std::array::from_fn(|i| (a[0][i] + a[1][i] + b[0][i] + b[1][i]) / 4.0))
                })
                .collect();
            width /= 2;
        }
        let bytes = |[light, alpha]: &[f32; 2]| {
            let white = byte(encoded(*light));
            [white, white, white, byte(*alpha)]
        };
        all.push(pixels.iter().flat_map(bytes).collect());
    }
    all
}

/// The pictures of all rays.
pub fn rays() -> Sizes {
    let [across, down] = RAYS_SIZE.map(|pixels| pixels as usize);
    let mut pixels = vec![[0.0; 2]; across * down];
    for picture in 0..COUNT {
        let reach = reach_of(picture);
        let (left, top) = (picture % RAYS[0] * RAY[0], picture / RAYS[0] * RAY[1]);
        for y in 0..RAY[1] {
            // The upper end is the far one.
            let along = START + (RAY[1] - 1 - y) as f32 * row(reach);
            for x in 0..RAY[0] / 2 {
                let off = (0.5 - (x as f32 + 0.5) / RAY[0] as f32) * width(reach);
                let pixel = ray(off, along, reach);
                for x in [x, RAY[0] - 1 - x] {
                    pixels[(top + y) as usize * across + (left + x) as usize] = pixel;
                }
            }
        }
    }
    sizes(pixels, across, RAYS_LEVELS)
}

/// What the cursor looks like.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cursor {
    /// A dot in a thin ring.
    Ring,
    /// Only a dot, for the desktop, where Windows' own pointer is too.
    Dot,
}

impl Cursor {
    /// Which part of the pictures it is.
    pub fn bounds(self) -> [f32; 4] {
        let left = self as u32 as f32 / 2.0;
        [left, 0.0, left + 0.5, 1.0]
    }

    /// Light and alpha of it this far from its middle; 1 is its edge.
    fn at(self, off: f32) -> [f32; 2] {
        let bell = |from: f32, width: f32| (-((off - from) / width).powi(2)).exp();
        let dot = if self == Cursor::Ring { 0.27 } else { 0.37 };
        let mut light = 1.0 - smooth((off - dot) / 0.07 + 0.5);
        let mut shade = 0.8 * if off < dot { 1.0 } else { bell(dot, 0.24) };
        if self == Cursor::Ring {
            light = light.max(0.42 * bell(0.65, 0.04));
            shade = over(shade, 0.45 * bell(0.65, 0.18));
        }
        [light, over(light, shade * (1.0 - smooth((off - 0.8) / 0.2)))]
    }
}

/// Both pictures of the cursor.
pub fn cursors() -> Sizes {
    let middle = SPOT as f32 / 2.0;
    let row = |y: u32| {
        let of = move |cursor: Cursor| (0..SPOT).map(move |x| cursor.at((x as f32 + 0.5 - middle).hypot(y as f32 + 0.5 - middle) / middle));
        of(Cursor::Ring).chain(of(Cursor::Dot))
    };
    sizes((0..SPOT).flat_map(row).collect(), CURSORS_SIZE[0] as usize, CURSORS_LEVELS)
}

/// How far the light of a hand goes.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Shine {
    /// Metres after which it has gone out.
    pub reach: f32,
    /// Metres after which it is cut off, because it meets something.
    pub end: f32,
    /// The picture for that reach, from [`picture_for`].
    pub picture: u32,
}

/// What a beam is fixed to.
#[derive(Debug, Clone, Copy)]
pub enum BeamOn<'a> {
    /// The controller with this number, which is here.  The beam moves with
    /// the hand without any delay, and trembles with it.
    Controller(u32, &'a Placement),
    /// The room, for a hand that is calm: the beam is as steady as the
    /// pointer at its end.
    Room(&'a RoomOrigins),
}

/// The appearance of a beam.  Its flat side is turned towards the eye.
pub fn beam(on: BeamOn<'_>, ray: &Ray, shine: &Shine, eye: Vec3, color: [f32; 4]) -> OverlayState {
    let whole = reach_of(shine.picture);
    // The picture is made a bit larger or smaller, so that it reaches exactly
    // as far as it should.
    let scale = shine.reach / whole;
    let (row, width) = (row(whole) * scale, width(whole) * scale);
    let start = START * scale - row / 2.0;
    let end = shine.end.min(shine.reach).max(start + row);
    let middle = ray.at((start + end) / 2.0);
    let along = ray.direction;
    let side = along.cross(eye - middle).try_normalize().unwrap_or_else(|| along.any_orthonormal_vector());
    let turn = Quat::from_mat3(&Mat3::from_cols(side, along, side.cross(along)));
    let placement = Placement::new(middle, turn.normalize());
    let anchor = match on {
        BeamOn::Controller(index, controller) => OverlayAnchor::Device { index, transform: controller.inverse().then(&placement).rows() },
        BeamOn::Room(room) => OverlayAnchor::Room { transform: TrackingSpace::new(room, 1.0).to_app(Space::Standing, &placement).rows(), seated: false },
    };
    let [left, bottom] = [(shine.picture % RAYS[0]) as f32 / RAYS[0] as f32, (shine.picture / RAYS[0] + 1) as f32 / RAYS[1] as f32];
    let shown = (end - start) / row / RAYS_SIZE[1] as f32;
    OverlayState {
        visible: true,
        anchor,
        width_m: width,
        color,
        bounds: [left, bottom - shown, left + 1.0 / RAYS[0] as f32, bottom],
        texel_aspect: width / RAY[0] as f32 / row,
        sort_order: order::BEAM,
        premultiplied: true,
        ..OverlayState::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A ray along the z axis, seen from above.
    const EYE: Vec3 = Vec3::new(0.0, 0.5, 0.0);
    const AHEAD: Ray = Ray { origin: Vec3::ZERO, direction: Vec3::NEG_Z };

    fn shine(reach: f32, end: f32) -> Shine {
        Shine { reach, end, picture: picture_for(reach, None) }
    }

    fn to_something(distance: f32) -> Shine {
        shine(reach_to(distance), distance)
    }

    /// A beam as it is drawn: the light `along` metres from the hand and `off`
    /// metres beside the middle.
    struct Drawn {
        state: OverlayState,
        pixels: Vec<u8>,
    }

    impl Drawn {
        fn new(shine: Shine) -> Self {
            let room = RoomOrigins::default();
            Self { state: beam(BeamOn::Room(&room), &AHEAD, &shine, EYE, [1.0; 4]), pixels: rays().swap_remove(0) }
        }

        /// Where it begins and ends, from the hand.
        fn ends(&self) -> [f32; 2] {
            let OverlayAnchor::Room { transform, .. } = &self.state.anchor else { panic!("it is in the room") };
            let middle = -Placement::from_rows(transform).translation().z;
            let half = self.state.width_m * self.state.aspect(RAYS_SIZE).expect("it has a size") / 2.0;
            [middle - half, middle + half]
        }

        fn light(&self, along: f32, off: f32) -> f32 {
            let [start, end] = self.ends();
            let [u0, v0, u1, v1] = self.state.bounds;
            let u = u0 + (u1 - u0) * (0.5 + off / self.state.width_m);
            let v = v1 + (v0 - v1) * (along - start) / (end - start);
            if !(start..=end).contains(&along) || !(u0..=u1).contains(&u) {
                return 0.0;
            }
            // Between the middles of the four pixels around it.
            let (x, y) = (u * RAYS_SIZE[0] as f32 - 0.5, v * RAYS_SIZE[1] as f32 - 0.5);
            let read = |x: f32, y: f32| {
                let at = (y.clamp(0.0, RAYS_SIZE[1] as f32 - 1.0) as usize * RAYS_SIZE[0] as usize + x as usize) * 4;
                openvrx_brand::color::Rgb(self.pixels[at], 0, 0).to_linear()[0]
            };
            let (fx, fy) = (x - x.floor(), y - y.floor());
            let (x, y) = (x.floor(), y.floor());
            let row = |y: f32| read(x, y) * (1.0 - fx) + read(x + 1.0, y) * fx;
            row(y) * (1.0 - fy) + row(y + 1.0) * fy
        }
    }

    #[test]
    fn a_ray_begins_the_same_few_centimetres_from_the_hand_however_long_it_is() {
        for shine in [to_something(0.3), to_something(1.0), to_something(5.0), shine(0.3, 0.3), shine(1.0, 1.0), shine(5.0, 5.0)] {
            let ray = Drawn::new(shine);
            assert!(ray.light(0.02, 0.0) < 0.01, "nothing right in front of the hand: {} {shine:?}", ray.light(0.02, 0.0));
            // Soon after it is as bright as it gets.
            let brightest = (0..200).map(|step| ray.light(step as f32 * 0.0025, 0.0)).fold(0.0, f32::max);
            let half = (0..200).map(|step| step as f32 * 0.0025).find(|along| ray.light(*along, 0.0) > brightest / 2.0).unwrap();
            assert!((0.03..0.075).contains(&half), "it is half as bright {half} m from the hand, {shine:?}");
            assert!(ray.light(0.12, 0.0) > 0.85 * brightest || shine.reach < 0.5, "{shine:?}");
            assert!(brightest > 0.45, "{brightest} {shine:?}");
        }
    }

    #[test]
    fn a_ray_ends_exactly_at_what_it_meets_with_a_third_of_its_light() {
        for distance in [0.2, 0.5, 1.3, 2.7, 8.0] {
            let ray = Drawn::new(to_something(distance));
            assert!((ray.ends()[1] - distance).abs() < 1e-4, "{:?} {distance}", ray.ends());
            let left = ray.light(distance - 1e-3, 0.0);
            assert!((left - 1.0 / 3.0).abs() < 0.03, "{left} is left after {distance} m");
            // On its way it only gets weaker, and never suddenly.
            let first = 0.12_f32.min(distance * 0.7);
            let along = |step: u32| first + (distance * 0.999 - first) * step as f32 / 100.0;
            let lights: Vec<f32> = (0..=100).map(|step| ray.light(along(step), 0.0)).collect();
            assert!(lights.windows(2).all(|pair| pair[1] <= pair[0] + 0.012 && pair[1] > pair[0] - 0.03), "{distance}: {lights:?}");
        }
        // Too far away for a third.
        assert!((Drawn::new(to_something(15.0)).ends()[1] - 15.0).abs() < 1e-3);
    }

    #[test]
    fn a_ray_to_nothing_has_gone_out_where_it_ends() {
        for reach in [0.1, 0.4, 2.5, 10.0] {
            let ray = Drawn::new(shine(reach, reach));
            assert!((ray.ends()[1] - reach).abs() < 1e-4);
            assert!(ray.light(reach * 0.93, 0.0) < 0.012 && ray.light(reach * 0.5, 0.0) > 0.12, "{reach}");
        }
    }

    #[test]
    fn a_ray_is_soft_at_its_sides_and_has_no_edge() {
        for shine in [to_something(0.5), to_something(4.0), shine(2.5, 2.5)] {
            let ray = Drawn::new(shine);
            for along in [0.1, shine.end * 0.5, shine.end * 0.95] {
                let half = ray.state.width_m / 2.0;
                let lights: Vec<f32> = (0..=60).map(|step| ray.light(along, half * step as f32 / 60.0)).collect();
                assert!(lights.windows(2).all(|pair| pair[1] <= pair[0] + 1e-4), "it only gets weaker: {lights:?}");
                assert!(lights[58] < 0.001, "nothing is left at the edge: {lights:?}");
            }
            // The glow is there, it is faint, and no edge of it is left at the end.
            let glow = |along: f32| ray.light(along, line(along) * 1.7) / ray.light(along, 0.0);
            assert!((0.02..0.12).contains(&glow(0.1)) && glow(cut(shine.reach) * 0.98) < 0.002, "{} {shine:?}", glow(0.1));
        }
    }

    #[test]
    fn a_ray_looks_as_wide_far_away_as_close_to_the_eye() {
        for distance in [1.0, 2.0, 4.0, 8.0] {
            let seen = line(distance) / ARM.hypot(distance);
            // A pixel of a headset with 20 of them for a degree.
            let pixels = seen / (1.0_f32 / 20.0).to_radians();
            assert!((2.0..3.0).contains(&pixels), "{pixels} pixels after {distance} m");
        }
        assert!(line(0.1) < 0.003, "and it is slim at the hand");
    }

    #[test]
    fn every_smaller_size_has_as_much_light_as_the_first() {
        for (sizes, [width, height]) in [(rays(), RAYS_SIZE), (cursors(), CURSORS_SIZE)] {
            let light = |bytes: &[u8]| bytes.chunks_exact(4).map(|p| openvrx_brand::color::Rgb(p[0], p[1], p[2]).to_linear()[0]).sum::<f32>();
            let whole = light(&sizes[0]) / (width * height) as f32;
            for (size, bytes) in sizes.iter().enumerate() {
                let count = (width >> size) * (height >> size);
                assert_eq!(bytes.len() as u32, count * 4);
                assert!((light(bytes) / count as f32 / whole - 1.0).abs() < 0.02, "size {size}");
            }
        }
    }

    #[test]
    fn there_is_a_picture_for_every_reach_and_a_calm_hand_keeps_its_own() {
        let mut last = None;
        let mut changes = 0;
        for step in 0..2000 {
            let reach = REACHES[0] * 1.002_67_f32.powi(step);
            if reach > REACHES[1] {
                break;
            }
            let picture = picture_for(reach, last);
            changes += u32::from(last.is_some_and(|last| last != picture));
            last = Some(picture);
            assert!((reach / reach_of(picture)).ln().abs() < 0.14, "{reach} m with the picture for {} m", reach_of(picture));
        }
        assert_eq!((last, changes), (Some(COUNT - 1), COUNT - 1), "each once");
        // A trembling hand between two of them.
        let between = (reach_of(10) * reach_of(11)).sqrt();
        let first = picture_for(between * 1.01, None);
        assert_eq!(picture_for(between * 0.99, Some(first)), first);
        assert_eq!(picture_for(between * 1.01, Some(first)), first);
        assert_ne!(picture_for(between * 0.99, None), first);
    }

    #[test]
    fn a_beam_goes_from_the_hand_to_what_it_points_at() {
        let controller = Placement::new(Vec3::new(0.3, 1.0, -0.2), Quat::from_rotation_y(0.4) * Quat::from_rotation_x(-0.6));
        let ray = Ray::along(&controller);
        let eye = Vec3::new(0.0, 1.7, 0.1);
        let shine = to_something(1.5);
        let place = |state: &OverlayState| match &state.anchor {
            OverlayAnchor::Room { transform, .. } | OverlayAnchor::Device { transform, .. } => Placement::from_rows(transform),
        };
        let state = beam(BeamOn::Controller(2, &controller), &ray, &shine, eye, [1.0; 4]);
        // Fixed to the room it is in the same place.
        let floor = Placement::new(Vec3::new(1.0, -0.3, 0.5), Quat::from_rotation_y(0.7));
        let room = RoomOrigins { standing: floor, ..RoomOrigins::default() };
        let still = beam(BeamOn::Room(&room), &ray, &shine, eye, [1.0; 4]);
        let (world, there) = (controller.then(&place(&state)), floor.then(&place(&still)));
        assert!(there.translation().abs_diff_eq(world.translation(), 1e-4), "{there:?} {world:?}");
        assert!(there.rotation().angle_between(world.rotation()) < 1e-2);
        let height = state.width_m * state.aspect(RAYS_SIZE).unwrap();
        let end = |sign: f32| world.translation() + world.rotation() * Vec3::Y * height / 2.0 * sign;
        assert!(end(-1.0).distance(ray.origin) < 0.03, "{}", end(-1.0));
        assert!(end(1.0).abs_diff_eq(ray.at(1.5), 1e-4), "{}", end(1.0));
        // The eye sees its front.
        assert!((world.rotation() * Vec3::Z).dot(eye - world.translation()) > 0.0);
        assert!((world.rotation() * Vec3::X).dot(eye - world.translation()).abs() < 1e-4);
    }

    #[test]
    fn a_beam_that_points_at_the_eye_or_touches_a_panel_still_has_numbers() {
        let controller = Placement::new(Vec3::new(0.0, 1.7, -1.0), Quat::from_rotation_y(std::f32::consts::PI));
        for distance in [0.0, 0.01, 0.05, 300.0] {
            let shine = to_something(distance);
            let state = beam(BeamOn::Controller(1, &controller), &Ray::along(&controller), &shine, Vec3::new(0.0, 1.7, 0.0), [1.0; 4]);
            let OverlayAnchor::Device { transform, .. } = &state.anchor else { panic!("it hangs on the controller") };
            assert!(Placement::from_rows(transform).is_finite(), "{distance}");
            let height = state.width_m * state.aspect(RAYS_SIZE).expect("it has a size");
            assert!(state.width_m > 0.0 && height.is_finite() && height > 0.0, "{distance}: {height}");
            let [u0, v0, u1, v1] = state.bounds;
            assert!(0.0 <= u0 && u0 < u1 && u1 <= 1.0 && 0.0 <= v0 && v0 < v1 && v1 <= 1.0, "{distance}: {:?}", state.bounds);
        }
    }

    #[test]
    fn the_cursor_is_a_light_dot_that_a_dark_rim_sets_off_from_white() {
        for (cursor, dot) in [(Cursor::Ring, 0.27), (Cursor::Dot, 0.37)] {
            // What is seen of it in front of white.
            let on_white = |off: f32| cursor.at(off)[0] + 1.0 - cursor.at(off)[1];
            assert!(cursor.at(0.0)[0] > 0.99 && on_white(0.0) > 0.99, "white in its middle");
            assert!(on_white(dot + 0.09) < 0.6, "and dark around it: {}", on_white(dot + 0.09));
            assert!(cursor.at(0.98).iter().all(|v| *v < 0.01) && cursor.at(1.0)[1] < 1e-6, "nothing is left at its edge");
        }
        assert!(Cursor::Ring.at(0.65)[0] > 0.4 && Cursor::Ring.at(0.48)[0] < 0.05, "one has a ring");
        assert!(Cursor::Dot.at(0.65)[0] < 0.05, "and one doesn't");
        let pixels = cursors().swap_remove(0);
        assert_eq!(pixels.len() as u32, CURSORS_SIZE[0] * CURSORS_SIZE[1] * 4);
        for cursor in [Cursor::Ring, Cursor::Dot] {
            let [u0, v0, u1, v1] = cursor.bounds();
            let at = [(u0 + u1) / 2.0 * CURSORS_SIZE[0] as f32, (v0 + v1) / 2.0 * CURSORS_SIZE[1] as f32].map(|v| v as usize);
            assert_eq!(pixels[(at[1] * CURSORS_SIZE[0] as usize + at[0]) * 4..][..4], [255; 4], "{cursor:?}");
        }
    }
}
