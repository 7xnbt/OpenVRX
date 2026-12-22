//! The parts of an image that a lens hides, and the part it shows.
//!
//! Headsets describe what can't be seen as triangles.  Programs draw those
//! first to save the work for the pixels behind them, or draw only what is
//! left.  Points here are places in an image: 0..1 from its upper left
//! corner.

use std::f32::consts::{PI, TAU};

/// A place in an image.
pub type Point = [f32; 2];

/// Corners that [`outline`] gives the visible part.
pub const OUTLINE_CORNERS: usize = 96;

/// The corners of a whole image, in order around it.
const IMAGE: [Point; 4] = [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]];
const MIDDLE: Point = [0.5, 0.5];

fn cross(a: Point, b: Point) -> f32 {
    a[0] * b[1] - a[1] * b[0]
}

fn minus(a: Point, b: Point) -> Point {
    [a[0] - b[0], a[1] - b[1]]
}

/// How far from `origin` a ray meets the side from `a` to `b`.
fn meets(origin: Point, direction: Point, a: Point, b: Point) -> Option<f32> {
    let side = minus(b, a);
    let divisor = cross(direction, side);
    if divisor.abs() < 1e-9 {
        return None;
    }
    let to_side = minus(a, origin);
    let (along, on_side) = (cross(to_side, side) / divisor, cross(to_side, direction) / divisor);
    (along > 0.0 && (-1e-4..=1.0001).contains(&on_side)).then_some(along)
}

/// The edge of what can be seen: around the middle of the image, as far as
/// nothing is hidden.  Headsets hide corners and edges, so every point that
/// can be seen can be seen from the middle.
///
/// Always [`OUTLINE_CORNERS`] points, or none when nothing is hidden.
pub fn outline(hidden: &[Point]) -> Vec<Point> {
    if hidden.len() < 3 {
        return Vec::new();
    }
    let sides = |corners: &[Point], count: usize| (0..count).map(|i| (corners[i], corners[(i + 1) % count])).collect::<Vec<_>>();
    let image = sides(&IMAGE, 4);
    let hidden: Vec<_> = hidden.chunks_exact(3).flat_map(|triangle| sides(triangle, 3)).collect();
    (0..OUTLINE_CORNERS)
        .map(|corner| {
            let (sin, cos) = (TAU * corner as f32 / OUTLINE_CORNERS as f32).sin_cos();
            let direction = [cos, sin];
            let nearest = |sides: &[(Point, Point)], end: f32| {
                sides.iter().filter_map(|(a, b)| meets(MIDDLE, direction, *a, *b)).fold(end, f32::min)
            };
            let edge = nearest(&image, 1.0);
            // A little further out than what is hidden, so that the straight
            // lines between the corners cut nothing off that can be seen.
            let reach = (nearest(&hidden, edge) / (PI / OUTLINE_CORNERS as f32).cos()).min(edge);
            [MIDDLE[0] + cos * reach, MIDDLE[1] + sin * reach]
        })
        .collect()
}

/// Triangles without what is outside of the image.
pub fn clipped(triangles: &[Point]) -> Vec<Point> {
    let mut result = Vec::with_capacity(triangles.len());
    for triangle in triangles.chunks_exact(3) {
        let mut shape = triangle.to_vec();
        for (axis, limit, sign) in [(0, 0.0, 1.0), (0, 1.0, -1.0), (1, 0.0, 1.0), (1, 1.0, -1.0)] {
            shape = cut(&shape, axis, limit, sign);
        }
        for i in 2..shape.len() {
            result.extend([shape[0], shape[i - 1], shape[i]]);
        }
    }
    result
}

/// The part of a shape where `sign * point[axis]` is at least `sign * limit`.
fn cut(shape: &[Point], axis: usize, limit: f32, sign: f32) -> Vec<Point> {
    let inside = |p: &Point| (p[axis] - limit) * sign;
    let mut result = Vec::with_capacity(shape.len() + 1);
    for (i, b) in shape.iter().enumerate() {
        let a = &shape[(i + shape.len() - 1) % shape.len()];
        let (from, to) = (inside(a), inside(b));
        if (from < 0.0) != (to < 0.0) {
            let share = from / (from - to);
            let mut crossing = [a[0] + (b[0] - a[0]) * share, a[1] + (b[1] - a[1]) * share];
            crossing[axis] = limit;
            result.push(crossing);
        }
        if to >= 0.0 {
            result.push(*b);
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    fn area(points: &[Point]) -> f32 {
        points.chunks_exact(3).map(|t| cross(minus(t[1], t[0]), minus(t[2], t[0])).abs() / 2.0).sum()
    }

    fn fan(outline: &[Point]) -> Vec<Point> {
        (0..outline.len()).flat_map(|i| [MIDDLE, outline[i], outline[(i + 1) % outline.len()]]).collect()
    }

    #[test]
    fn what_is_hidden_and_what_is_seen_make_the_whole_image() {
        // All four corners, each up to a quarter of the sides.
        let q = 0.25;
        let hidden: Vec<Point> = vec![
            [0.0, 0.0], [q, 0.0], [0.0, q],
            [1.0, 0.0], [1.0 - q, 0.0], [1.0, q],
            [1.0, 1.0], [1.0 - q, 1.0], [1.0, 1.0 - q],
            [0.0, 1.0], [q, 1.0], [0.0, 1.0 - q],
        ];
        let outline = outline(&hidden);
        assert_eq!(outline.len(), OUTLINE_CORNERS);
        assert!(outline.iter().flatten().all(|v| (-1e-5..=1.00001).contains(v)), "{outline:?}");
        let (seen, hidden) = (area(&fan(&outline)), area(&hidden));
        assert!((hidden - 0.125).abs() < 1e-6);
        // Never less than what can be seen, and hardly more.
        assert!((0.0..0.005).contains(&(seen + hidden - 1.0)), "{seen} + {hidden}");
    }

    #[test]
    fn nothing_hidden_has_no_outline() {
        assert!(outline(&[]).is_empty());
        assert!(outline(&[[0.0, 0.0], [1.0, 0.0]]).is_empty());
    }

    #[test]
    fn triangles_end_at_the_edge_of_the_image() {
        let inside = [[0.1, 0.1], [0.4, 0.1], [0.1, 0.4]];
        assert_eq!(area(&clipped(&inside)), area(&inside));
        assert!(clipped(&[[-0.5, 0.0], [-0.1, 0.0], [-0.1, 1.0]]).is_empty());
        // Twice the image in size, with a corner of it at each side.
        let around = clipped(&[[-1.0, 0.0], [1.0, 0.0], [1.0, 2.0]]);
        assert!(around.iter().flatten().all(|v| (0.0..=1.0).contains(v)), "{around:?}");
        assert!((area(&around) - 1.0).abs() < 1e-6, "{around:?}");
    }
}
