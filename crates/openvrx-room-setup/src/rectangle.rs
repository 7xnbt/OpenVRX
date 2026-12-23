//! The largest rectangle that fits into the walls: the play area games ask
//! for (`IVRChaperone::GetPlayAreaSize`), whatever shape the room has.

use std::f32::consts::{FRAC_PI_2, TAU};

use glam::Vec2;

/// How many cells the longer side of the room is divided into while looking
/// for a rectangle.  What is found is then grown to the walls exactly.
const CELLS: f32 = 90.0;
/// Directions that are tried besides those of the walls, in a quarter turn.
const SWEEP: usize = 18;
/// Directions of walls that are tried, longest walls first.
const WALLS: usize = 12;
/// A rectangle in another direction has to be larger by this factor, so that
/// noise doesn't turn a play area away from the longest wall.
const BETTER: f32 = 1.01;
/// Metres that count as nothing.
const NOTHING: f32 = 1e-4;

/// A rectangle on the floor.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rectangle {
    /// Its middle, x and z in the tracking space.
    pub center: Vec2,
    /// Width (along x before it is turned) and depth.
    pub size: Vec2,
    /// How it is turned about the y axis, like
    /// [`crate::RoomSetup::play_area_yaw`].
    pub yaw: f32,
}

impl Rectangle {
    /// Its floor area.
    pub fn area(&self) -> f32 {
        self.size.x * self.size.y
    }

    /// The same rectangle with the side that is nearest to `yaw` as its
    /// front.
    pub fn facing(self, yaw: f32) -> Self {
        let quarters = ((yaw - self.yaw) / FRAC_PI_2).round();
        let size = if quarters.rem_euclid(2.0) == 1.0 { Vec2::new(self.size.y, self.size.x) } else { self.size };
        Self { size, yaw: between_half_turns(self.yaw + quarters * FRAC_PI_2), ..self }
    }
}

/// The same angle between minus and plus half a turn.
pub(crate) fn between_half_turns(angle: f32) -> f32 {
    let turned = angle.rem_euclid(TAU);
    if turned > TAU / 2.0 {
        turned - TAU
    } else {
        turned
    }
}

/// Turn a point on the floor about the y axis.
pub(crate) fn turned(point: Vec2, yaw: f32) -> Vec2 {
    let (sin, cos) = yaw.sin_cos();
    Vec2::new(point.x * cos + point.y * sin, point.y * cos - point.x * sin)
}

/// The least and the largest coordinates of these points, along the sides
/// of a rectangle that is turned like this.
pub(crate) fn extent(points: &[Vec2], yaw: f32) -> Option<(Vec2, Vec2)> {
    let own = || points.iter().map(|point| turned(*point, -yaw));
    Some((own().reduce(Vec2::min)?, own().reduce(Vec2::max)?))
}

/// The edges of a closed polygon.
pub(crate) fn edges(corners: &[Vec2]) -> impl Iterator<Item = (Vec2, Vec2)> + Clone + '_ {
    corners.iter().copied().zip(corners.iter().copied().cycle().skip(1))
}

/// The largest rectangle inside a closed polygon that doesn't cross itself,
/// in whatever direction it is largest.  `None` when there is no room.
pub fn largest_rectangle(corners: &[Vec2]) -> Option<Rectangle> {
    if corners.len() < 3 || corners.iter().any(|c| !c.is_finite()) {
        return None;
    }
    let mut best: Option<Rectangle> = None;
    let consider = |best: &mut Option<Rectangle>, yaw: f32| {
        if let Some(found) = in_direction(corners, yaw) {
            if best.is_none_or(|b| found.area() > b.area() * BETTER) {
                *best = Some(found);
            }
        }
    };
    let mut walls: Vec<(Vec2, Vec2)> = edges(corners).collect();
    walls.sort_by(|a, b| b.0.distance_squared(b.1).total_cmp(&a.0.distance_squared(a.1)));
    let mut tried: Vec<f32> = Vec::new();
    for (from, to) in walls {
        let along = to - from;
        // A wall that runs along x has the yaw 0.
        let yaw = (-along.y.atan2(along.x)).rem_euclid(FRAC_PI_2);
        let is_new = tried.iter().all(|t| (t - yaw).abs().min(FRAC_PI_2 - (t - yaw).abs()) > 0.01);
        if along.length() > NOTHING && is_new && tried.len() < WALLS {
            consider(&mut best, yaw);
            tried.push(yaw);
        }
    }
    let step = FRAC_PI_2 / SWEEP as f32;
    (0..SWEEP).for_each(|i| consider(&mut best, i as f32 * step));
    // Closer around the best one.
    let around = best?.yaw;
    [-0.5, -0.25, 0.25, 0.5].into_iter().for_each(|part| consider(&mut best, around + part * step));
    best
}

/// The largest one that is turned by `yaw`.
fn in_direction(corners: &[Vec2], yaw: f32) -> Option<Rectangle> {
    let corners: Vec<Vec2> = corners.iter().map(|c| turned(*c, -yaw)).collect();
    let min = corners.iter().copied().reduce(Vec2::min)?;
    let max = corners.iter().copied().reduce(Vec2::max)?;
    let cell = ((max - min).max_element() / CELLS).max(0.005);
    let (columns, rows) = (((max.x - min.x) / cell).ceil() as usize, ((max.y - min.y) / cell).ceil() as usize);
    if columns == 0 || rows == 0 {
        return None;
    }
    let mut largest = (0, [0; 4]);
    // How many free cells there are below each other, up to this row.
    let mut heights = vec![0_usize; columns];
    for row in 0..rows {
        let (top, bottom) = (min.y + row as f32 * cell, min.y + (row + 1) as f32 * cell);
        let free = free_cells(&corners, min.x, cell, columns, top, bottom);
        for (height, free) in heights.iter_mut().zip(free) {
            *height = if free { *height + 1 } else { 0 };
        }
        // The largest rectangle under the heights: a stack of rising ones.
        let mut rising: Vec<(usize, usize)> = Vec::new();
        for column in 0..=columns {
            let height = heights.get(column).copied().unwrap_or(0);
            let mut start = column;
            while let Some((from, tall)) = rising.last().copied().filter(|(_, tall)| *tall > height) {
                let cells = (column - from) * tall;
                if cells > largest.0 {
                    largest = (cells, [from, row + 1 - tall, column, row + 1]);
                }
                start = from;
                rising.pop();
            }
            if height > 0 && rising.last().is_none_or(|(_, tall)| *tall < height) {
                rising.push((start, height));
            }
        }
    }
    let (cells, [left, top, right, bottom]) = largest;
    if cells == 0 {
        return None;
    }
    let at = |column: usize, row: usize| min + Vec2::new(column as f32, row as f32) * cell;
    let (from, to) = grown(&corners, at(left, top), at(right, bottom));
    Some(Rectangle { center: turned((from + to) / 2.0, yaw), size: to - from, yaw })
}

/// Which cells of a row between the heights `top` and `bottom` no wall goes
/// through and that are inside.
fn free_cells(corners: &[Vec2], left: f32, cell: f32, columns: usize, top: f32, bottom: f32) -> Vec<bool> {
    let middle = (top + bottom) / 2.0;
    let mut crossings: Vec<f32> = Vec::new();
    let mut free = vec![true; columns];
    for (a, b) in edges(corners) {
        if (a.y > middle) != (b.y > middle) {
            crossings.push(a.x + (middle - a.y) / (b.y - a.y) * (b.x - a.x));
        }
        // Walls along the row's edge only touch it.
        if let Some((from, to)) = within(a, b, top + NOTHING, bottom - NOTHING) {
            let first = ((from - left + NOTHING) / cell).floor().max(0.0) as usize;
            let last = ((to - left - NOTHING) / cell).floor().max(0.0) as usize;
            // A wall straight between two cells is in neither.
            (first..=last.min(columns.saturating_sub(1))).for_each(|column| free[column] = false);
        }
    }
    for (column, free) in free.iter_mut().enumerate() {
        let center = left + (column as f32 + 0.5) * cell;
        *free &= crossings.iter().filter(|x| **x > center).count() % 2 == 1;
    }
    free
}

/// The smallest and the largest x of the part of a line between two heights.
fn within(a: Vec2, b: Vec2, top: f32, bottom: f32) -> Option<(f32, f32)> {
    let (a, b) = if a.y <= b.y { (a, b) } else { (b, a) };
    if b.y < top || a.y > bottom {
        return None;
    }
    let at = |y: f32| if b.y - a.y < 1e-9 { None } else { Some(a.x + (y - a.y) / (b.y - a.y) * (b.x - a.x)) };
    let from = if a.y < top { at(top)? } else { a.x };
    let to = if b.y > bottom { at(bottom)? } else { b.x };
    Some((from.min(to), from.max(to)))
}

/// Push the sides of a rectangle that is inside outwards until they touch a
/// wall.
fn grown(corners: &[Vec2], from: Vec2, to: Vec2) -> (Vec2, Vec2) {
    let swapped: Vec<Vec2> = corners.iter().map(|c| Vec2::new(c.y, c.x)).collect();
    let flip = |v: Vec2| Vec2::new(v.y, v.x);
    let sideways = |corners: &[Vec2], from: Vec2, to: Vec2| {
        let (mut left, mut right) = (f32::NEG_INFINITY, f32::INFINITY);
        for (a, b) in edges(corners) {
            let Some((near, far)) = within(a, b, from.y + NOTHING, to.y - NOTHING) else { continue };
            if (near + far) / 2.0 < (from.x + to.x) / 2.0 {
                left = left.max(far);
            } else {
                right = right.min(near);
            }
        }
        // Never less than what was free already.
        let left = if left.is_finite() { left.min(from.x) } else { from.x };
        let right = if right.is_finite() { right.max(to.x) } else { to.x };
        (Vec2::new(left, from.y), Vec2::new(right, to.y))
    };
    let area = |(from, to): (Vec2, Vec2)| (to.x - from.x) * (to.y - from.y);
    let x_first = {
        let (from, to) = sideways(corners, from, to);
        let (from, to) = sideways(&swapped, flip(from), flip(to));
        (flip(from), flip(to))
    };
    let y_first = {
        let (from, to) = sideways(&swapped, flip(from), flip(to));
        sideways(corners, flip(from), flip(to))
    };
    if area(x_first) >= area(y_first) {
        x_first
    } else {
        y_first
    }
}

/// Size of the largest rectangle around the origin that no wall reaches into,
/// not turned; zero when the origin is outside.
pub(crate) fn largest_around_origin(corners: &[Vec2]) -> Vec2 {
    if !openvrx_core::math::point_in_polygon(Vec2::ZERO, corners) {
        return Vec2::ZERO;
    }
    // For half a width: how close walls come above and below.
    let half_depth = |half_width: f32| -> f32 {
        let nearest = |(a, b): (Vec2, Vec2)| {
            let flip = |v: Vec2| Vec2::new(v.y, v.x);
            let (near, far) = within(flip(a), flip(b), NOTHING - half_width, half_width - NOTHING)?;
            Some(if near <= 0.0 && far >= 0.0 { 0.0 } else { near.abs().min(far.abs()) })
        };
        edges(corners).filter_map(nearest).fold(f32::INFINITY, f32::min)
    };
    let widest = corners.iter().map(|c| c.x.abs()).fold(0.0, f32::max);
    let steps = 400;
    let samples = (1..=steps).map(|i| widest * i as f32 / steps as f32);
    let best = corners
        .iter()
        .map(|c| c.x.abs())
        .chain(samples)
        .filter(|half| *half > 2.0 * NOTHING)
        .map(|half| Vec2::new(half, half_depth(half)))
        .filter(|half| half.y.is_finite())
        // Of equally large ones, the one that is nearest to a square.
        .reduce(|best, half| {
            let (old, new) = (best.x * best.y, half.x * half.y);
            let squarer = half.min_element() > best.min_element();
            if new > old * 1.0001 || (new > old * 0.9999 && squarer) {
                half
            } else {
                best
            }
        });
    best.map_or(Vec2::ZERO, |half| half * 2.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use openvrx_core::math::signed_distance_to_polygon;

    fn polygon(corners: &[(f32, f32)]) -> Vec<Vec2> {
        corners.iter().map(|(x, z)| Vec2::new(*x, *z)).collect()
    }

    /// Every point of the rectangle's edge is inside the walls.
    fn is_inside(rectangle: &Rectangle, walls: &[Vec2]) -> bool {
        let half = rectangle.size / 2.0;
        let corners = [Vec2::new(-half.x, -half.y), Vec2::new(half.x, -half.y), half, Vec2::new(-half.x, half.y)];
        let corners = corners.map(|c| rectangle.center + turned(c, rectangle.yaw));
        let points: Vec<Vec2> = edges(&corners).flat_map(|(a, b)| (0..=50).map(move |i| a.lerp(b, i as f32 / 50.0))).collect();
        points.iter().all(|p| signed_distance_to_polygon(*p, walls) < 2e-3)
    }

    #[test]
    fn a_rectangular_room_is_its_own_play_area() {
        let walls = polygon(&[(-1.0, -1.5), (2.0, -1.5), (2.0, 0.7), (-1.0, 0.7)]);
        let found = largest_rectangle(&walls).unwrap();
        assert!((found.size - Vec2::new(3.0, 2.2)).length() < 1e-3, "{found:?}");
        assert!((found.center - Vec2::new(0.5, -0.4)).length() < 1e-3, "{found:?}");
        assert!(found.yaw.abs() < 1e-4);
        // Drawn the other way round, and turned.
        for yaw in [0.3_f32, 1.0, -0.7, 2.5] {
            let other: Vec<Vec2> = walls.iter().rev().map(|c| turned(*c, yaw)).collect();
            let found = largest_rectangle(&other).unwrap();
            assert!((found.area() - 6.6).abs() < 1e-2 && is_inside(&found, &other), "{yaw}: {found:?}");
        }
    }

    #[test]
    fn odd_rooms_have_the_largest_rectangle_that_fits() {
        // An L: 4 x 4 m without its upper right 1.5 x 1.5 m.
        let l = polygon(&[(-2.0, -2.0), (0.5, -2.0), (0.5, -0.5), (2.0, -0.5), (2.0, 2.0), (-2.0, 2.0)]);
        let found = largest_rectangle(&l).unwrap();
        assert!((found.area() - 10.0).abs() < 1e-2 && is_inside(&found, &l), "{found:?}");
        // A U: the slot in the middle belongs to nobody.
        let u = polygon(&[(0.0, 0.0), (5.0, 0.0), (5.0, 3.0), (3.0, 3.0), (3.0, 1.0), (2.0, 1.0), (2.0, 3.0), (0.0, 3.0)]);
        let found = largest_rectangle(&u).unwrap();
        assert!((found.area() - 6.0).abs() < 1e-2 && is_inside(&found, &u), "{found:?}");
        // A right-angled triangle: half of it.
        let triangle = polygon(&[(0.0, 0.0), (4.0, 0.0), (0.0, 3.0)]);
        let found = largest_rectangle(&triangle).unwrap();
        assert!(found.area() > 2.9 && found.area() < 3.01 && is_inside(&found, &triangle), "{found:?}");
        // A circle of 2 m across: a square of 2 square metres.
        let circle: Vec<Vec2> = (0..60).map(|i| Vec2::from_angle(i as f32 / 60.0 * TAU)).collect();
        let found = largest_rectangle(&circle).unwrap();
        assert!(found.area() > 1.93 && found.area() < 2.01 && is_inside(&found, &circle), "{found:?}");
        // A narrow corridor across the axes.
        let corridor: Vec<Vec2> = polygon(&[(-3.0, -0.4), (3.0, -0.4), (3.0, 0.4), (-3.0, 0.4)]).iter().map(|c| turned(*c, 0.6)).collect();
        let found = largest_rectangle(&corridor).unwrap();
        assert!((found.area() - 4.8).abs() < 0.02 && is_inside(&found, &corridor), "{found:?}");
    }

    #[test]
    fn there_is_none_without_a_room() {
        assert_eq!(largest_rectangle(&[]), None);
        assert_eq!(largest_rectangle(&polygon(&[(0.0, 0.0), (1.0, 0.0)])), None);
        assert_eq!(largest_rectangle(&polygon(&[(0.0, 0.0), (1.0, 0.0), (2.0, 0.0)])), None, "a line");
        assert_eq!(largest_rectangle(&polygon(&[(0.0, 0.0), (f32::NAN, 0.0), (2.0, 3.0)])), None);
    }

    #[test]
    fn its_front_is_the_side_that_is_faced() {
        let rectangle = Rectangle { center: Vec2::ONE, size: Vec2::new(3.0, 2.0), yaw: 0.2 };
        let same = |a: f32, b: f32| between_half_turns(a - b).abs() < 1e-5;
        let front = rectangle.facing(0.5);
        assert!(same(front.yaw, 0.2) && front.size == rectangle.size);
        let left = rectangle.facing(1.7);
        assert!(same(left.yaw, 0.2 + FRAC_PI_2) && left.size == Vec2::new(2.0, 3.0), "{left:?}");
        let back = rectangle.facing(-3.0);
        assert!(same(back.yaw, 0.2 + 2.0 * FRAC_PI_2) && back.size == rectangle.size, "{back:?}");
        let right = rectangle.facing(-1.2);
        assert!(same(right.yaw, 0.2 - FRAC_PI_2) && right.size == Vec2::new(2.0, 3.0), "{right:?}");
    }

    #[test]
    fn the_largest_one_around_a_place() {
        // Half a metre from the right wall of a 4 x 3 m room.
        let walls = polygon(&[(-3.5, -1.5), (0.5, -1.5), (0.5, 1.5), (-3.5, 1.5)]);
        assert!((largest_around_origin(&walls) - Vec2::new(1.0, 3.0)).length() < 1e-3);
        let l = polygon(&[(-2.0, -2.0), (0.5, -2.0), (0.5, -0.5), (2.0, -0.5), (2.0, 2.0), (-2.0, 2.0)]);
        let size = largest_around_origin(&l);
        assert!((size.x * size.y - 4.0).abs() < 1e-3, "{size:?}");
        let outside: Vec<Vec2> = l.iter().map(|c| *c + Vec2::X * 9.0).collect();
        assert_eq!(largest_around_origin(&outside), Vec2::ZERO);
    }
}
