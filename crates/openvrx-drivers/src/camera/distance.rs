//! How far away what two cameras see usually is.
//!
//! The cameras of a headset aren't where the eyes are, so what they see can
//! only be put in its right place by knowing how far away it is.  Two
//! cameras know it: a thing is in another direction for each, the more so the
//! nearer it is.
//!
//! The part of the view that both see is laid over with a grid of
//! directions from the middle between them.  For each of a row of distances,
//! both pictures are taken apart the way they would look if everything were
//! that far away ([`Ranger`]).  Around a direction where that is right, the
//! two look alike.  Directions in which nothing stands out, such as a blank
//! wall, or in which several distances fit, don't count.  Of the others the
//! middle one is what is wanted, so hands and controllers in front of the
//! cameras hardly matter.
//!
//! What is wanted is how far away the walls are, level with the floor.  Where
//! that is, the compositor knows by itself.  The cameras look down, so much of
//! what they see is floor and tables, and nearly everything is while the user
//! looks at his feet: what is low is left out, or the walls would come closer
//! each time ([`Ground`]).
//!
//! Everything is counted in nearness, one over metres: that is what
//! directions change by.  [`Usual`] makes a number of it that changes slowly,
//! so that the room doesn't swim when somebody walks up to a wall.

use std::collections::VecDeque;

use glam::{Affine3A, Quat, Vec3};
use openvrx_core::camera::{CameraInfo, Lens};
use openvrx_core::pose::Pose;

use super::sight::shrunk;

/// The grid: so many directions across and down, and how far apart they are,
/// in radians.  It covers 78 by 58 degrees.
const ACROSS: usize = 88;
const DOWN: usize = 66;
const APART: f32 = 0.0155;
/// Pictures are compared in blocks that go so many directions to each side.
const AROUND: usize = 3;
/// The nearest that is looked for, as one over metres.
const NEAREST: f32 = 2.5;
/// From one distance to the next, things move by this part of the grid's
/// spacing.
const FINE: f32 = 0.8;
/// Never more distances than this.
const MOST_LEVELS: usize = 48;
/// Cameras nearer to each other than this (metres) don't tell distances, and
/// farther apart than the second they are something else.
const BETWEEN: std::ops::Range<f32> = 0.02..0.4;
/// How alike the two pictures have to be around a direction, 0 to 1, and by
/// how much more than at any other distance.
const ALIKE: f32 = 0.8;
const CLEARER: f32 = 0.06;
/// What is this near (in distances that are tried) to the best one is the
/// same peak.
const SAME_PEAK: usize = 3;
/// Blocks with less contrast than this (0 to 255) show nothing.
const LEAST_CONTRAST: f32 = 2.5;
/// So many directions have to say something, and this part of those that both
/// cameras see.
const FEWEST: usize = 80;
const LEAST_PART: f32 = 0.04;

/// Lower than this part of the head's height is the floor and what stands on
/// it.
const LOW: f32 = 0.5;
/// How high above the floor a head may be, in metres.  Otherwise the floor
/// isn't where the room says.
const HEAD_HEIGHT: std::ops::Range<f32> = 0.1..2.8;
/// Steeper directions than this (the sine) say nothing about how far away
/// walls are.
const STEEP: f32 = 0.9;

/// The floor as the head sees it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Ground {
    /// Which way is up, as long as one.
    up: Vec3,
    /// How far below the head it is, in metres.
    below: f32,
}

impl Ground {
    /// For a head that was there, and a floor of this height.
    pub fn seen_by(head: &Pose, floor: f32) -> Option<Self> {
        let below = head.position.y - floor;
        (head.result.is_valid() && HEAD_HEIGHT.contains(&below)).then(|| Self { up: head.orientation.inverse() * Vec3::Y, below })
    }

    /// How near, level with the floor, what is so near in this direction from
    /// that place is.  `None` for what is low.
    fn aside(&self, from: Vec3, direction: Vec3, near: f32) -> Option<f32> {
        let up = self.up.dot(direction);
        // How high it is above the low things, times how near it is.
        let above = up + (self.up.dot(from) + self.below * (1.0 - LOW)) * near;
        (up.abs() < STEEP && above > 0.0).then(|| near / (1.0 - up * up).sqrt())
    }
}

/// How near what two cameras see usually is, as one over metres.  Not known
/// if they don't show it clearly.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(super) struct Near {
    /// Everything they see.
    pub seen: Option<f32>,
    /// What isn't low, level with the floor: the walls and what is as high.
    /// The same as everything if nobody knows where the floor is.
    pub walls: Option<f32>,
}

/// Tells distances from the pictures of two cameras.
pub(super) struct Ranger {
    info: CameraInfo,
    size: [u32; 2],
    /// Each pixel of the small pictures is so many of the large one.
    by: usize,
    /// Each camera's part of the picture in pixels, and the small pictures'
    /// width and height.
    parts: [[usize; 4]; 2],
    small: [usize; 2],
    /// The middle between the cameras, and the directions from there, as the
    /// head sees them.
    middle: Vec3,
    directions: Vec<Vec3>,
    /// The nearness of each level.
    levels: Vec<f32>,
    /// For each level, for each camera, for each direction: where it is in
    /// the small picture.  Not a number outside of it.
    places: Vec<[Vec<[f32; 2]>; 2]>,
}

impl Ranger {
    /// `None` for cameras that can't tell distances.  `size`: of a whole
    /// picture.
    pub fn new(info: &CameraInfo, size: [u32; 2]) -> Option<Self> {
        let ([Some(left), Some(right)], [Some(left_at), Some(right_at)]) = (info.lens, info.to_head) else { return None };
        let between = Vec3::from(right_at.translation - left_at.translation).length();
        if info.layout.cameras() < 2 || !BETWEEN.contains(&between) {
            return None;
        }
        let parts = [0, 1].map(|camera| {
            let part = info.layout.part(camera);
            let [x0, y0, x1, y1] = [0, 1, 2, 3].map(|i| (part[i] * size[i % 2] as f32).round() as usize);
            [x0, y0, x1 - x0, y1 - y0]
        });
        let focal = left.focal[0] * parts[0][2] as f32;
        let by = (focal * APART * 0.75).round().max(1.0) as usize;
        let small = [parts[0][2] / by, parts[0][3] / by];
        if small[0].min(small[1]) < 24 {
            return None;
        }
        let step = (FINE * APART / between).max(NEAREST / (MOST_LEVELS - 2) as f32);
        // One beyond the farthest, or its peak wouldn't have two sides.
        let levels: Vec<f32> = (-1..=(NEAREST / step).ceil() as i32).map(|level| level as f32 * step).collect();
        let (middle, view) = view(&left_at, &right_at)?;
        let directions: Vec<Vec3> = (0..ACROSS * DOWN)
            .map(|at| {
                let yaw = ((at % ACROSS) as f32 + 0.5 - ACROSS as f32 / 2.0) * -APART;
                let pitch = ((at / ACROSS) as f32 + 0.5 - DOWN as f32 / 2.0) * -APART;
                view * Quat::from_rotation_y(yaw) * Quat::from_rotation_x(pitch) * Vec3::NEG_Z
            })
            .collect();
        let place = |to_head: &Affine3A, lens: Lens, part: [usize; 4]| {
            let from_head = to_head.inverse();
            let (limit, middle) = (lens.limit(), from_head.transform_point3(middle));
            let pixels = [part[2] as f32 / by as f32, part[3] as f32 / by as f32];
            let inside = move |at: [f32; 2]| at[0] >= 0.0 && at[1] >= 0.0 && at[0] < (small[0] - 1) as f32 && at[1] < (small[1] - 1) as f32;
            move |direction: Vec3, near: f32| {
                // A point so far away, seen from here, whose length doesn't
                // matter: this also holds infinitely far away.
                let ray = from_head.transform_vector3(direction) + middle * near;
                lens.project_within(ray, limit)
                    .map(|at| [at[0] * pixels[0] - 0.5, at[1] * pixels[1] - 0.5])
                    .filter(|at| inside(*at))
                    .unwrap_or([f32::NAN; 2])
            }
        };
        let (left, right) = (place(&left_at, left, parts[0]), place(&right_at, right, parts[1]));
        let places = levels
            .iter()
            .map(|near| [directions.iter().map(|d| left(*d, *near)).collect(), directions.iter().map(|d| right(*d, *near)).collect()])
            .collect();
        Some(Self { info: info.clone(), size, by, parts, small, middle, directions, levels, places })
    }

    /// Whether it is still right for these cameras.
    pub fn fits(&self, info: &CameraInfo, size: [u32; 2]) -> bool {
        self.size == size && self.info == *info
    }

    /// How near what both cameras see usually is.
    pub fn look(&self, rgba: &[u8], ground: Option<Ground>) -> Near {
        let pictures = self.parts.map(|part| shrunk(rgba, self.size[0] as usize, part, self.by, self.small));
        let mut alike = vec![f32::NEG_INFINITY; self.levels.len() * ACROSS * DOWN];
        let mut seen = vec![false; ACROSS * DOWN];
        let mut blocks = Blocks::default();
        for (places, alike) in self.places.iter().zip(alike.chunks_exact_mut(ACROSS * DOWN)) {
            blocks.compare([0, 1].map(|camera| self.taken_apart(&pictures[camera], &places[camera])), alike);
            seen.iter_mut().zip(&*alike).for_each(|(seen, alike)| *seen |= *alike > f32::NEG_INFINITY);
        }
        let near: Vec<(usize, f32)> = (0..ACROSS * DOWN).filter_map(|at| Some((at, self.nearness(&alike, at)?))).collect();
        let both = seen.iter().filter(|seen| **seen).count();
        let usual = |mut near: Vec<f32>| {
            let enough = near.len() >= FEWEST && near.len() as f32 >= both as f32 * LEAST_PART;
            let middle = near.len() / 2;
            enough.then(|| near.select_nth_unstable_by(middle, f32::total_cmp).1.max(0.0))
        };
        let seen = usual(near.iter().map(|(_, near)| *near).collect());
        let walls = ground.map_or(seen, |ground| {
            usual(near.iter().filter_map(|(at, near)| ground.aside(self.middle, self.directions[*at], *near)).collect())
        });
        Near { seen, walls }
    }

    /// What a small picture shows at each of these places.
    fn taken_apart(&self, picture: &[f32], places: &[[f32; 2]]) -> Vec<f32> {
        let width = self.small[0];
        places
            .iter()
            .map(|[x, y]| {
                if x.is_nan() {
                    return f32::NAN;
                }
                let (left, above) = (*x as usize, *y as usize);
                let (fx, fy) = (x - left as f32, y - above as f32);
                let at = above * width + left;
                let top = picture[at] + (picture[at + 1] - picture[at]) * fx;
                let bottom = picture[at + width] + (picture[at + width + 1] - picture[at + width]) * fx;
                top + (bottom - top) * fy
            })
            .collect()
    }

    /// How near what is in one direction is, if that is clear.
    fn nearness(&self, alike: &[f32], at: usize) -> Option<f32> {
        let of = |level: usize| alike[level * ACROSS * DOWN + at];
        let best = (0..self.levels.len()).max_by(|a, b| of(*a).total_cmp(&of(*b)))?;
        if of(best) < ALIKE || best == 0 || best + 1 == self.levels.len() {
            return None;
        }
        let other = (0..self.levels.len()).filter(|level| level.abs_diff(best) > SAME_PEAK).map(of).fold(f32::NEG_INFINITY, f32::max);
        let (before, top, after) = (of(best - 1), of(best), of(best + 1));
        if other > top - CLEARER || before == f32::NEG_INFINITY || after == f32::NEG_INFINITY {
            return None;
        }
        // The top of a parabola through the three.
        let beside = (after - before) / (2.0 * (2.0 * top - before - after)).max(1e-6);
        Some(self.levels[best] + beside.clamp(-0.5, 0.5) * (self.levels[1] - self.levels[0]))
    }
}

/// The middle between two cameras, and how somebody would look from there who
/// sees as much of both as possible.
fn view(left: &Affine3A, right: &Affine3A) -> Option<(Vec3, Quat)> {
    let ahead = [left, right].map(|place| place.transform_vector3(Vec3::NEG_Z).normalize());
    // Cameras that look away from each other see nothing together.
    if ahead[0].dot(ahead[1]) < 0.1 {
        return None;
    }
    let back = -(ahead[0] + ahead[1]).normalize();
    let across = Vec3::Y.cross(back).try_normalize()?;
    let turn = glam::Mat3::from_cols(across, back.cross(across), back);
    Some((Vec3::from(left.translation + right.translation) / 2.0, Quat::from_mat3(&turn)))
}

/// Compares two pictures block by block.
#[derive(Default)]
struct Blocks {
    sums: [Vec<f32>; 6],
    row: Vec<f32>,
}

impl Blocks {
    /// How alike the two are around each direction, from -1 to 1, whatever
    /// their light and contrast.  Minus infinity where one shows nothing.
    fn compare(&mut self, [a, b]: [Vec<f32>; 2], alike: &mut [f32]) {
        for sums in &mut self.sums {
            sums.clear();
        }
        for (a, b) in a.iter().zip(&b) {
            // Around the middle grey the squares lose less.
            let (a, b, one) = if a.is_nan() || b.is_nan() { (0.0, 0.0, 0.0) } else { (a - 64.0, b - 64.0, 1.0) };
            for (sums, value) in self.sums.iter_mut().zip([one, a, b, a * a, b * b, a * b]) {
                sums.push(value);
            }
        }
        for sums in &mut self.sums {
            summed(sums, &mut self.row);
        }
        let whole = ((2 * AROUND + 1) * (2 * AROUND + 1)) as f32;
        let [ones, a, b, aa, bb, ab] = &self.sums;
        for (at, alike) in alike.iter_mut().enumerate() {
            *alike = f32::NEG_INFINITY;
            // Whole blocks only.
            if ones[at] < whole - 0.5 {
                continue;
            }
            let (mean_a, mean_b) = (a[at] / whole, b[at] / whole);
            let (var_a, var_b) = (aa[at] / whole - mean_a * mean_a, bb[at] / whole - mean_b * mean_b);
            if var_a.min(var_b) >= LEAST_CONTRAST * LEAST_CONTRAST {
                *alike = (ab[at] / whole - mean_a * mean_b) / (var_a * var_b).sqrt();
            }
        }
    }
}

/// Put the sum of the block around it in place of each value.  Beyond the
/// edges there is nothing.
fn summed(values: &mut [f32], row: &mut Vec<f32>) {
    for line in values.chunks_exact_mut(ACROSS) {
        row.clear();
        row.extend_from_slice(line);
        for (x, value) in line.iter_mut().enumerate() {
            *value = row[x.saturating_sub(AROUND)..(x + AROUND + 1).min(ACROSS)].iter().sum();
        }
    }
    row.clear();
    row.extend_from_slice(values);
    for y in 0..DOWN {
        let line = &mut values[y * ACROSS..(y + 1) * ACROSS];
        line.fill(0.0);
        for other in y.saturating_sub(AROUND)..(y + AROUND + 1).min(DOWN) {
            line.iter_mut().zip(&row[other * ACROSS..]).for_each(|(sum, value)| *sum += value);
        }
    }
}

/// Nothing nearer or farther than this (metres) is told.
const NEAR_AND_FAR: [f32; 2] = [0.7, 6.0];
/// The middle one of so many answers counts, and so many are enough to begin
/// with.
const ANSWERS: usize = 5;
const FIRST: usize = 2;
/// After so many looks in a row without an answer nothing is known any more.
const MISSED: u32 = 12;
/// In this many seconds it comes two thirds closer to a new distance, but
/// never by more nearness (one over metres) a second than the second number:
/// with cameras six centimetres from the eyes that moves near things by less
/// than half a degree a second.
const SLOWLY: f32 = 1.5;
const MOST_CHANGE: f32 = 0.12;

/// How far away things usually are, changing slowly.
#[derive(Default)]
pub(super) struct Usual {
    answers: VecDeque<f32>,
    missed: u32,
    now: Option<f32>,
    /// When it was asked last.
    asked_ns: u64,
}

impl Usual {
    /// The cameras were looked at: how near things are, if they said it.
    pub fn answered(&mut self, near: Option<f32>) {
        let Some(near) = near.filter(|near| near.is_finite()) else {
            self.missed += 1;
            if self.missed >= MISSED {
                (self.now, self.missed) = (None, 0);
                self.answers.clear();
            }
            return;
        };
        self.missed = 0;
        if self.answers.len() == ANSWERS {
            self.answers.pop_front();
        }
        self.answers.push_back(near.clamp(1.0 / NEAR_AND_FAR[1], 1.0 / NEAR_AND_FAR[0]));
    }

    /// The distance in metres that was used last.
    pub fn now(&self) -> Option<f32> {
        self.now.map(|near| 1.0 / near)
    }

    /// The distance in metres to use for a picture that came at this time.
    pub fn at(&mut self, at_ns: u64) -> Option<f32> {
        let seconds = (at_ns.saturating_sub(std::mem::replace(&mut self.asked_ns, at_ns)) as f32 / 1e9).min(0.2);
        if self.answers.len() >= FIRST {
            let mut sorted: Vec<f32> = self.answers.iter().copied().collect();
            sorted.sort_unstable_by(f32::total_cmp);
            let wanted = (sorted[(sorted.len() - 1) / 2] + sorted[sorted.len() / 2]) / 2.0;
            let now = self.now.unwrap_or(wanted);
            let step = (wanted - now) * (1.0 - (-seconds / SLOWLY).exp());
            self.now = Some(now + step.clamp(-MOST_CHANGE * seconds, MOST_CHANGE * seconds));
        }
        self.now()
    }
}

#[cfg(test)]
mod tests {
    use super::super::clock::tests::Dice;
    use super::super::room::{Head, Pair, Room, S, START};
    use super::*;

    /// How near what both cameras see really is, the middle of all.
    fn truth(pair: &Pair, room: &Room, head: &openvrx_core::pose::Pose) -> f32 {
        let [left, right] = pair.info.to_head.map(Option::unwrap);
        let (middle, view) = view(&left, &right).unwrap();
        let from = head.position + head.orientation * middle;
        let sees = |camera: usize, d: Vec3| {
            let ray = pair.info.to_head[camera].unwrap().inverse().transform_vector3(d);
            pair.info.lens[camera].unwrap().project(ray).is_some_and(|at| at.iter().all(|v| (0.0..1.0).contains(v)))
        };
        let mut near: Vec<f32> = (0..ACROSS * DOWN)
            .filter_map(|at| {
                let yaw = ((at % ACROSS) as f32 + 0.5 - ACROSS as f32 / 2.0) * -APART;
                let pitch = ((at / ACROSS) as f32 + 0.5 - DOWN as f32 / 2.0) * -APART;
                let d = view * Quat::from_rotation_y(yaw) * Quat::from_rotation_x(pitch) * Vec3::NEG_Z;
                (sees(0, d) && sees(1, d)).then(|| 1.0 / room.far(from, head.orientation * d))
            })
            .collect();
        near.sort_unstable_by(f32::total_cmp);
        near[near.len() / 2]
    }

    #[test]
    fn the_usual_distance_of_a_room_is_seen() {
        let (room, large, head) = (Room::new(), Room::empty(1.6), Head::new(4, 0.7));
        let mut took = Vec::new();
        for (what, room, light, noise) in [("a room", &room, 1.0, 6.0), ("dark", &room, 0.25, 6.0), ("a hall", &large, 1.0, 6.0)] {
            let mut pair = Pair::new(1, 1);
            (pair.light, pair.noise) = (light, noise);
            let ranger = Ranger::new(&pair.info, pair.size).expect("two cameras");
            let mut dice = Dice(9);
            for n in 0..2 {
                let head = head.pose(START + S + n * 3 * S);
                let rgba = pair.film(room, &head, &mut dice);
                let start = std::time::Instant::now();
                let near = ranger.look(&rgba, None).seen;
                took.push(start.elapsed().as_secs_f32() * 1000.0);
                let truth = truth(&pair, room, &head);
                println!("{what}: {:.2} m, really {:.2} m", 1.0 / near.unwrap_or(f32::NAN), 1.0 / truth);
                let near = near.expect("it is clear");
                assert!((near - truth).abs() < 0.06, "{what}: {near} instead of {truth} per metre");
            }
        }
        println!("a look takes {took:.1?} ms, {} levels", Ranger::new(&Pair::new(1, 1).info, [1280, 480]).unwrap().levels.len());
    }

    #[test]
    fn the_walls_are_as_far_away_however_much_of_the_floor_is_seen() {
        let (pair, room, mut dice) = (Pair::new(1, 1), Room::empty(1.6), Dice(5));
        let ranger = Ranger::new(&pair.info, pair.size).unwrap();
        // Four metres ahead is a wall; the head looks ahead, down, at its feet.
        let mut look = |pitch: f32| {
            let head = Pose { position: Vec3::new(0.0, 1.6, 0.0), orientation: Quat::from_rotation_x(pitch), ..Pose::identity_valid() };
            let near = ranger.look(&pair.film(&room, &head, &mut dice), Some(Ground::seen_by(&head, 0.0).unwrap()));
            println!("looking {:.0} degrees up: {near:?}", pitch.to_degrees());
            near
        };
        let (ahead, down, feet) = (look(0.0), look(-0.17), look(-0.8));
        for near in [ahead, down] {
            assert!((near.walls.expect("they are seen") - 0.25).abs() < 0.04, "{near:?}");
        }
        assert!(down.seen.unwrap() > ahead.seen.unwrap() + 0.04 && feet.seen.unwrap() > 0.45, "much of it is floor");
        assert_eq!(feet.walls, None, "there are none to be seen");
    }

    #[test]
    fn a_floor_that_cant_be_there_doesnt_count() {
        let head = |y: f32, result| Pose { position: Vec3::Y * y, result, ..Pose::identity_valid() };
        use openvrx_core::pose::TrackingResult::{OutOfRange, Valid};
        assert!(Ground::seen_by(&head(1.6, Valid), 0.0).is_some());
        for (y, result, floor) in [(1.6, OutOfRange, 0.0), (1.6, Valid, 1.6), (1.6, Valid, -3.0), (1.6, Valid, f32::NAN), (f32::NAN, Valid, 0.0)] {
            assert_eq!(Ground::seen_by(&head(y, result), floor), None, "{y} {result:?} {floor}");
        }
    }

    #[test]
    fn a_blank_wall_the_dark_and_a_single_camera_say_nothing() {
        let pair = Pair::new(1, 1);
        let ranger = Ranger::new(&pair.info, pair.size).unwrap();
        let mut dice = Dice(3);
        let blank: Vec<u8> = (0..1280 * 480).flat_map(|_| [100 + (dice.roll() * 12.0) as u8; 4]).collect();
        assert_eq!(ranger.look(&blank, None), Near::default());
        assert_eq!(ranger.look(&vec![0; 1280 * 480 * 4], None), Near::default());
        assert_eq!(ranger.look(&[], None), Near::default());
        // A hand covers one of them.
        let mut covered = pair.film(&Room::new(), &Head::new(1, 1.0).pose(START + 9 * S), &mut dice);
        assert!(ranger.look(&covered, None).seen.is_some());
        covered.chunks_exact_mut(1280 * 4).for_each(|row| row[640 * 4..].fill(9));
        assert_eq!(ranger.look(&covered, None), Near::default());
        let single = CameraInfo { lens: [pair.info.lens[0], None], ..pair.info.clone() };
        assert!(Ranger::new(&single, pair.size).is_none());
        let unplaced = CameraInfo { to_head: [None; 2], ..pair.info.clone() };
        assert!(Ranger::new(&unplaced, pair.size).is_none());
        let together = CameraInfo { to_head: [pair.info.to_head[0]; 2], ..pair.info.clone() };
        assert!(Ranger::new(&together, pair.size).is_none(), "both at the same place");
    }

    #[test]
    fn the_distance_changes_slowly_and_goes_when_it_isnt_clear_any_more() {
        let mut usual = Usual::default();
        let mut now_ns = 5 * S;
        let mut next = |usual: &mut Usual| {
            now_ns += S / 30;
            usual.at(now_ns)
        };
        assert_eq!(next(&mut usual), None);
        usual.answered(Some(0.5));
        assert_eq!(next(&mut usual), None, "one answer isn't enough");
        usual.answered(Some(0.5));
        assert_eq!(next(&mut usual), Some(2.0));
        // Once something else, as when a hand is in front of a camera.
        usual.answered(Some(3.0));
        assert_eq!(next(&mut usual), Some(2.0));
        // Somebody walks up to a wall.
        let mut last = 0.5;
        for look in 0..60 {
            usual.answered(Some(3.0));
            for _ in 0..10 {
                let near = 1.0 / next(&mut usual).unwrap();
                assert!((near - last).abs() < 0.0045, "{last} to {near} at once");
                last = near;
            }
            assert!(look != 1 || last < 0.7, "{last}");
        }
        assert!((1.0 / last - 0.7).abs() < 0.01, "never nearer than that: {last}");
        for _ in 0..MISSED - 1 {
            usual.answered(None);
        }
        assert!(next(&mut usual).is_some(), "it is still about right");
        usual.answered(None);
        assert_eq!(next(&mut usual), None);
        for _ in 0..5 {
            usual.answered(Some(0.0));
        }
        assert_eq!(next(&mut usual), Some(6.0), "never farther than that");
    }
}
