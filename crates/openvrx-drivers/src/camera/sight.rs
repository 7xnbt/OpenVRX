//! How far a camera turned from one picture to the next, seen in the pictures
//! themselves.
//!
//! Both pictures are made small and grey.  What the turn does to a point of
//! the picture follows from the lens, so the three angles are found by
//! least squares: the turn after which the pictures differ least (Lucas and
//! Kanade's method, the other way round so that the slopes of the first
//! picture serve for all steps).  How bright the pictures are may change.
//!
//! Not everything in them stands still and is far away.  Hands and
//! controllers go their own way: what differs far more than most of the
//! picture doesn't count.  And a camera that also moves sees near things
//! shift: how it moved is known from the tracking, and how near things are on
//! average is found along with the turn.

use std::ops::Range;

use glam::{Mat3, Quat, Vec3};
use openvrx_core::camera::{Bend, Lens};

/// The shorter side of a small picture has about so many pixels.
const SMALL: usize = 48;
/// Most steps towards the turn.  Three get there from ten degrees away.
const STEPS: usize = 8;
/// Nearer than this (radians) is there.
const THERE: f32 = 2e-4;
/// Entries of the table of the lens.
const TABLE: usize = 256;
/// So much of the picture has to be in both.
const LEAST_SHARED: f32 = 0.4;
/// Pictures that still differ by this part of their own contrast don't show
/// the same.
const MOST_LEFT: f32 = 0.6;
/// So much of what both pictures show has to count.
const LEAST_COUNTED: f32 = 0.5;
/// What differs more than this many times what is usual doesn't count at all
/// (Tukey's weights).
const OUTSIDE: f32 = 4.7;
/// Pixels that differ by less (0 to 255) are the same: that is noise.
const NOISE: f32 = 1.0;
/// How near things usually are, as one over metres, and how far that may be
/// off.
const NEARNESS: f64 = 0.4;
const NEARNESS_OFF: f64 = 0.4;
/// The same if two cameras have told how near they are.
const NEARNESS_KNOWN: f64 = 0.2;
/// How far a part of the picture may be off from the whole: the floor is
/// nearer than the walls.
const PART_OFF: f64 = 0.06;
/// The unknown numbers: three angles, how much more contrast and light the
/// second picture has, and the nearness.
const UNKNOWN: usize = 6;
/// Pictures with less contrast (0 to 255) show nothing.
const LEAST_CONTRAST: f32 = 3.0;

/// A small grey picture.
pub(super) struct Grey(Vec<f32>);

/// One pixel of a small picture.
#[derive(Clone, Copy)]
struct Point {
    /// What it shows, from the camera.  Zero for one outside of the lens.
    ray: Vec3,
    /// How far what it shows moves in the small picture, to the right and
    /// down, for a small turn about each axis.
    moves: [Vec3; 2],
}

/// What a camera's lens does to its small pictures.
pub(super) struct Sight {
    lens: Lens,
    /// The camera's part of the picture in pixels: left, top, width, height.
    part: [usize; 4],
    /// Each pixel of a small picture is so many of the large one, both ways.
    by: usize,
    /// Width and height of a small picture.
    size: [usize; 2],
    points: Vec<Point>,
    /// By how much a direction's x and y are stretched in the picture, by how
    /// far it is from straight ahead (one minus the cosine).
    stretch: Vec<f32>,
    /// Entries of it for a difference of one.
    fine: f32,
    /// The focal lengths and the centre in pixels of a small picture.
    focal: [f32; 2],
    center: [f32; 2],
}

impl Sight {
    /// For a camera whose part of pictures of `size` is `part` (0 to 1).
    /// `None` for pictures too small to see anything.
    pub fn new(lens: Lens, size: [u32; 2], part: [f32; 4]) -> Option<Self> {
        let [left, top, right, bottom] = [0, 1, 2, 3].map(|i| (part[i] * size[i % 2] as f32).round() as usize);
        let [width, height] = [right.checked_sub(left)?, bottom.checked_sub(top)?];
        let by = (width.min(height) / SMALL).max(1);
        let small = [width / by, height / by];
        if small[0].min(small[1]) < SMALL / 2 {
            return None;
        }
        let limit = lens.limit().min(match lens.bend {
            Bend::Straight => 1.2,
            Bend::Fisheye(_) => 1.4,
        });
        let widest = 1.0 - limit.cos();
        let stretch = |entry: usize| {
            let angle = (1.0 - widest * entry as f32 / (TABLE - 1) as f32).clamp(-1.0, 1.0).acos();
            if entry == 0 { 1.0 } else { lens.radius(angle) / angle.sin() }
        };
        let texels = [width as f32 / by as f32, height as f32 / by as f32];
        let mut sight = Self {
            lens,
            part: [left, top, width, height],
            by,
            size: small,
            points: Vec::new(),
            stretch: (0..TABLE).map(stretch).collect(),
            fine: (TABLE - 1) as f32 / widest,
            focal: [lens.focal[0] * texels[0], -lens.focal[1] * texels[1]],
            center: [lens.center[0] * texels[0] - 0.5, lens.center[1] * texels[1] - 0.5],
        };
        let point = |at: usize| sight.point(limit, (at % small[0]) as f32, (at / small[0]) as f32);
        sight.points = (0..small[0] * small[1]).map(point).collect();
        Some(sight)
    }

    /// Whether it is still right for this.
    pub fn fits(&self, lens: &Lens, size: [u32; 2], part: [f32; 4]) -> bool {
        let edges = [0, 1, 2, 3].map(|i| (part[i] * size[i % 2] as f32).round() as usize);
        self.lens == *lens && self.part == [edges[0], edges[1], edges[2] - edges[0], edges[3] - edges[1]]
    }

    fn point(&self, limit: f32, x: f32, y: f32) -> Point {
        let nothing = Point { ray: Vec3::ZERO, moves: [Vec3::ZERO; 2] };
        let at = [0, 1].map(|i| ([x, y][i] + 0.5) * self.by as f32 / self.part[2 + i] as f32);
        let across = (at[0] - self.lens.center[0]) / self.lens.focal[0];
        let up = (self.lens.center[1] - at[1]) / self.lens.focal[1];
        let radius = across.hypot(up);
        if radius >= self.lens.radius(limit) {
            return nothing;
        }
        let (mut low, mut high) = (0.0, limit);
        for _ in 0..24 {
            let middle = (low + high) / 2.0;
            if self.lens.radius(middle) < radius {
                low = middle;
            } else {
                high = middle;
            }
        }
        let (sin, cos) = low.sin_cos();
        let aside = if radius > 1e-6 { sin / radius } else { 1.0 };
        let ray = Vec3::new(across * aside, up * aside, -cos).normalize();
        const TURN: f32 = 1e-2;
        // At the edge a turn leads out of the table.
        if low > limit - 2.0 * TURN {
            return nothing;
        }
        let moved = |axis: Vec3| {
            let [a, b] = [TURN, -TURN].map(|turn| self.seen(Quat::from_axis_angle(axis, turn) * ray));
            [(a[0] - b[0]) / (2.0 * TURN), (a[1] - b[1]) / (2.0 * TURN)]
        };
        let [x, y, z] = [Vec3::X, Vec3::Y, Vec3::Z].map(moved);
        Point { ray, moves: [Vec3::new(x[0], y[0], z[0]), Vec3::new(x[1], y[1], z[1])] }
    }

    /// Where a direction, as long as one, is in the small picture, in pixels
    /// from the middle of the first.  Not a number outside of the lens.
    /// `Lens::project` says the same and takes a hundred times as long.
    fn seen(&self, ray: Vec3) -> [f32; 2] {
        let entry = ((1.0 + ray.z) * self.fine).max(0.0);
        let whole = entry as usize;
        let [Some(before), Some(after)] = [whole, whole + 1].map(|at| self.stretch.get(at)) else { return [f32::NAN; 2] };
        let stretch = before + (after - before) * (entry - whole as f32);
        [self.center[0] + self.focal[0] * stretch * ray.x, self.center[1] + self.focal[1] * stretch * ray.y]
    }

    /// The small picture of a large one in RGBA, `width` pixels wide.
    pub fn small(&self, rgba: &[u8], width: usize) -> Grey {
        Grey(shrunk(rgba, width, self.part, self.by, self.size))
    }

    /// How far the camera turned otherwise than `guess` says, which are the
    /// turns that take what the first and the last row of the first picture
    /// show to where the second shows it.  `moved`: how the camera moved from
    /// the first to the second picture, in metres, as the first sees it.
    /// `rows`: the part of the picture that is looked at, 0 to 1.  `near`: how
    /// near things are, if that is known.  `whole`: what was found for all of
    /// the picture, for a part.
    #[allow(clippy::too_many_arguments)]
    pub fn turn(
        &self,
        first: &Grey,
        second: &Grey,
        guess: [Quat; 2],
        moved: Vec3,
        rows: Range<f32>,
        near: Option<f32>,
        whole: Option<Turned>,
    ) -> Option<Turned> {
        let [width, height] = self.size;
        let row = |part: f32| ((part * height as f32).round() as usize).clamp(1, height - 1);
        let rows = row(rows.start)..row(rows.end);
        let a = &first.0;
        let looked = rows.clone().map(|y| self.points[y * width + 1..(y + 1) * width - 1].iter().filter(|p| p.ray != Vec3::ZERO).count()).sum::<usize>();
        // A part shows less, and the room is about as near as for the whole.
        let (usually, off) = near.map_or((NEARNESS, NEARNESS_OFF), |near| (f64::from(near), NEARNESS_KNOWN));
        let (usually, off) = whole.map_or((usually, off), |whole| (whole.nearness, PART_OFF));
        let (mut otherwise, mut nearness) = (whole.map_or(Quat::IDENTITY, |whole| whole.otherwise), usually);
        // The second picture's contrast and light over the first's, less one
        // and nothing.
        let mut light = [0f32; 2];
        let mut pairs: Vec<Pair> = Vec::with_capacity(looked);
        let mut differ = Vec::with_capacity(looked);
        for step in 0..STEPS {
            self.pairs(first, second, rows.clone(), guess.map(|guess| guess * otherwise), moved * nearness as f32, &mut pairs);
            if (pairs.len() as f32) < looked as f32 * LEAST_SHARED || pairs.len() < 100 {
                return None;
            }
            // What is usual: the median of how much they differ, besides the
            // light.
            let besides = |pair: &Pair| pair.off - light[0] * (pair.here - 128.0) - light[1];
            differ.clear();
            differ.extend(pairs.iter().map(besides));
            let middle = if step == 0 { median(&mut differ) } else { 0.0 };
            differ.iter_mut().for_each(|off| *off = (*off - middle).abs());
            let usual = (median(&mut differ) * 1.483).max(NOISE);

            let (mut normal, mut right) = ([[0f64; UNKNOWN]; UNKNOWN], [0f64; UNKNOWN]);
            let (mut counted, mut sum, mut squares) = (0f64, 0f64, 0f64);
            for pair in &pairs {
                let far = (besides(pair) - middle) / (usual * OUTSIDE);
                if far.abs() >= 1.0 {
                    continue;
                }
                let weight = f64::from((1.0 - far * far).powi(2));
                let point = &self.points[pair.at];
                let across = (a[pair.at + 1] - a[pair.at - 1]) * 0.5;
                let down = (a[pair.at + width] - a[pair.at - width]) * 0.5;
                let slope = point.moves[0] * across + point.moves[1] * down;
                // Moving past something near looks like a turn about it.
                let nearer = slope.dot(point.ray.cross(moved));
                let unknown = [slope.x, slope.y, slope.z, pair.here - 128.0, 1.0, nearer].map(f64::from);
                for i in 0..UNKNOWN {
                    right[i] += weight * unknown[i] * f64::from(pair.off);
                    for j in i..UNKNOWN {
                        normal[i][j] += weight * unknown[i] * unknown[j];
                    }
                }
                counted += weight;
                sum += weight * f64::from(pair.here);
                squares += weight * f64::from(pair.here).powi(2);
            }
            // Whoever hardly moves doesn't see how near things are; then it is
            // as usual.
            let sure = f64::from(usual * usual) / (off * off);
            normal[UNKNOWN - 1][UNKNOWN - 1] += sure;
            right[UNKNOWN - 1] += sure * (usually - nearness);
            let found = solved(normal, right)?;
            let still = Vec3::new(found[0] as f32, found[1] as f32, found[2] as f32);
            if !still.is_finite() || still.length() > 0.5 {
                return None;
            }
            otherwise = (otherwise * Quat::from_scaled_axis(-still)).normalize();
            light = [found[3] as f32, found[4] as f32];
            nearness = (nearness + found[5]).clamp(0.0, 5.0);
            // Not before it was clear what doesn't count.
            if step > 0 && still.length() < THERE {
                let contrast = (squares / counted - (sum / counted).powi(2)).max(0.0).sqrt() as f32;
                let same = contrast >= LEAST_CONTRAST && usual < contrast * MOST_LEFT && counted as f32 >= pairs.len() as f32 * LEAST_COUNTED;
                return same.then_some(Turned { otherwise, nearness });
            }
        }
        None
    }

    /// Every point of the first picture that the second shows too, once what
    /// the first and the last row show was turned like this.  `aside`: how
    /// far the camera moved, over how far away things are.
    fn pairs(&self, first: &Grey, second: &Grey, rows: Range<usize>, turns: [Quat; 2], aside: Vec3, pairs: &mut Vec<Pair>) {
        let [width, height] = self.size;
        let (a, b) = (&first.0, &second.0);
        pairs.clear();
        for y in rows {
            let turn = Mat3::from_quat(turns[0].lerp(turns[1], (y as f32 + 0.5) / height as f32));
            let row = a.iter().zip(&self.points).enumerate().take((y + 1) * width - 1).skip(y * width + 1);
            for (at, (here, Point { ray, .. })) in row {
                if *ray == Vec3::ZERO {
                    continue;
                }
                let [u, v] = self.seen(turn * (*ray - aside).normalize());
                // Also false for what isn't a number.
                if !(u >= 0.0 && v >= 0.0 && u < (width - 1) as f32 && v < (height - 1) as f32) {
                    continue;
                }
                let (left_of, above) = (u as usize, v as usize);
                let (fx, fy) = (u - left_of as f32, v - above as f32);
                let corner = above * width + left_of;
                let top = b[corner] + (b[corner + 1] - b[corner]) * fx;
                let bottom = b[corner + width] + (b[corner + width + 1] - b[corner + width]) * fx;
                pairs.push(Pair { at, here: *here, off: top + (bottom - top) * fy - here });
            }
        }
    }
}

/// A part (left, top, width, height) of a picture in RGBA that is `width`
/// pixels wide, small and grey: `size` pixels, each `by` of the large one both
/// ways.
pub(super) fn shrunk(rgba: &[u8], width: usize, part: [usize; 4], by: usize, size: [usize; 2]) -> Vec<f32> {
    let [left, top, ..] = part;
    let [across, down] = size;
    // Every other row is plenty, and half the work.
    let rows = (0..by).step_by(2);
    let count = (rows.clone().count() * by) as f32;
    let mut grey = vec![0f32; across * down];
    for (y, line) in grey.chunks_exact_mut(across).enumerate() {
        for row in rows.clone() {
            let start = ((top + y * by + row) * width + left) * 4;
            let Some(texels) = rgba.get(start..start + across * by * 4) else { continue };
            for (sum, block) in line.iter_mut().zip(texels.chunks_exact(by * 4)) {
                // Green is most of the brightness.
                *sum += block.chunks_exact(4).map(|texel| u32::from(texel[1])).sum::<u32>() as f32;
            }
        }
        line.iter_mut().for_each(|sum| *sum /= count);
    }
    grey
}

/// What two pictures show.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Turned {
    /// How the camera turned otherwise than expected.  Goes before that.
    pub otherwise: Quat,
    /// How near things are on average, as one over metres.
    nearness: f64,
}

/// One point that both pictures show.
struct Pair {
    /// Its place in the first.
    at: usize,
    /// How bright it is there, and how much brighter in the second.
    here: f32,
    off: f32,
}

fn median(values: &mut [f32]) -> f32 {
    let middle = values.len() / 2;
    *values.select_nth_unstable_by(middle, f32::total_cmp).1
}

/// Solve the equations of a least-squares fit, of whose matrix only the
/// upper right half is filled in: the other is the same.  `None` if they
/// don't say enough.
fn solved(mut rows: [[f64; UNKNOWN]; UNKNOWN], mut right: [f64; UNKNOWN]) -> Option<[f64; UNKNOWN]> {
    let scale: [f64; UNKNOWN] = std::array::from_fn(|i| rows[i][i]);
    for i in 0..UNKNOWN {
        let pivot = rows[i][i];
        // The matrix is one of squares: this only gets smaller, and nothing
        // is left where one unknown can't be told from the others.
        if !pivot.is_finite() || pivot <= scale[i] * 1e-6 {
            return None;
        }
        let (above, below) = rows.split_at_mut(i + 1);
        let row = &above[i];
        for (at, below) in (i + 1..UNKNOWN).zip(below) {
            let factor = row[at] / pivot;
            for (value, above) in below[at..].iter_mut().zip(&row[at..]) {
                *value -= factor * above;
            }
            right[at] -= factor * right[i];
        }
    }
    let mut found = [0.0; UNKNOWN];
    for i in (0..UNKNOWN).rev() {
        let known: f64 = (i + 1..UNKNOWN).map(|j| rows[i][j] * found[j]).sum();
        found[i] = (right[i] - known) / rows[i][i];
    }
    Some(found)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lens() -> Lens {
        Lens::from_pixels([281.0; 2], [301.0, 236.0], [612, 460], Bend::Fisheye([0.02, 0.01, 0.0, 0.0])).unwrap()
    }

    /// What a camera that is turned like this sees of waves all around, as
    /// bright as `light` says.
    fn film(sight: &Sight, turned: Quat, light: impl Fn(f32) -> f32) -> Grey {
        let room = |d: Vec3| (d.x * 7.0 + d.y * 3.0).sin() + (d.y * 9.0 - d.z * 4.0).sin() + (d.x * 17.0 - d.y * 13.0).sin() * 0.6;
        Grey(sight.points.iter().map(|point| light(128.0 + 40.0 * room(turned * point.ray))).collect())
    }

    #[test]
    fn the_table_says_what_the_lens_does() {
        let lens = lens();
        let sight = Sight::new(lens, [612, 460], [0.0, 0.0, 1.0, 1.0]).unwrap();
        assert_eq!((sight.by, sight.size), (9, [68, 51]));
        let inside = sight.points.iter().enumerate().filter(|(_, point)| point.ray != Vec3::ZERO);
        let mut checked = 0;
        for (at, point) in inside {
            let [x, y] = sight.seen(point.ray);
            assert!((x - (at % 68) as f32).abs() < 0.01 && (y - (at / 68) as f32).abs() < 0.01, "{at}: {x} {y}");
            let real = lens.project(point.ray).unwrap();
            assert!((real[0] * 68.0 - 0.5 - x).abs() < 0.01 && (real[1] * 460.0 / 9.0 - 0.5 - y).abs() < 0.01, "{at}");
            checked += 1;
        }
        assert!(checked > 3000, "{checked}");
        assert!(sight.seen(Vec3::Z)[0].is_nan(), "nothing is behind it");
    }

    #[test]
    fn a_turn_is_seen_whatever_the_light_does() {
        let sight = Sight::new(lens(), [612, 460], [0.0, 0.0, 1.0, 1.0]).unwrap();
        let first = film(&sight, Quat::IDENTITY, |light| light);
        for (yaw, pitch, roll) in [(0.04f32, 0.0, 0.0), (-0.03, 0.05, 0.0), (0.02, -0.02, 0.06)] {
            let turned = Quat::from_rotation_y(yaw) * Quat::from_rotation_x(pitch) * Quat::from_rotation_z(roll);
            // From what the first shows to where the second does.
            let real = turned.inverse();
            let second = film(&sight, turned, |light| light * 0.8 + 11.0);
            for rows in [0.0..1.0, 0.0..0.5, 0.5..1.0] {
                let near = Quat::from_rotation_y(0.01);
                let seen = sight.turn(&first, &second, [near; 2], Vec3::ZERO, rows, None, None).expect("the pictures overlap").otherwise;
                let off = 2.0 * ((near * seen).inverse() * real).xyz().length();
                assert!(off < 0.0015, "off by {off} at {yaw} {pitch} {roll}");
            }
        }
    }

    #[test]
    fn a_blank_wall_and_another_picture_say_nothing() {
        let sight = Sight::new(lens(), [612, 460], [0.0, 0.0, 1.0, 1.0]).unwrap();
        let guess = [Quat::IDENTITY; 2];
        let blank = film(&sight, Quat::IDENTITY, |_| 90.0);
        assert_eq!(sight.turn(&blank, &blank, guess, Vec3::ZERO, 0.0..1.0, None, None), None);
        let (first, other) = (film(&sight, Quat::IDENTITY, |light| light), film(&sight, Quat::from_rotation_y(1.5), |light| light));
        assert_eq!(sight.turn(&first, &other, guess, Vec3::ZERO, 0.0..1.0, None, None), None);
        assert!(Sight::new(lens(), [4, 2], [0.0, 0.0, 1.0, 1.0]).is_none(), "too small to see anything");
    }

    #[test]
    fn the_small_picture_is_the_large_one_of_one_camera() {
        // Two cameras side by side: the second is all bright.
        let sight = Sight::new(lens(), [960, 480], [0.0, 0.0, 0.5, 1.0]).unwrap();
        let rgba: Vec<u8> = (0..480 * 960).flat_map(|at| [0, if at % 960 < 480 { (at / 960 / 2) as u8 } else { 255 }, 0, 255]).collect();
        let small = sight.small(&rgba, 960);
        let [width, height] = sight.size;
        assert_eq!((small.0.len(), sight.by), (width * height, 10));
        assert!(small.0.iter().enumerate().all(|(at, light)| (light - ((at / width) * 5) as f32 - 2.0).abs() < 1.0));
    }
}
