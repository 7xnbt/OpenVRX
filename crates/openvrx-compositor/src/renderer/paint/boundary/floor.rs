//! The floor beside the edge of the play area, as triangles whose corners
//! know their distance from the edge.
//!
//! Between its corners a triangle can only have distances that change evenly,
//! and where two walls meet they don't.  There the cells are split until what
//! the triangles say is right to a millimetre: otherwise the floor outside
//! would be filled a little into the room.

use std::collections::HashMap;

use glam::Vec2;
use openvrx_config::boundary::pattern::{GLOW_WIDTH, OUTSIDE_WIDTH};

use super::{distance_to_edge, edges, Corner, SHORTEST};

/// Size of the cells in metres, and how many there are at most to a side.
const CELL: f32 = 0.1;
const MOST_CELLS: f32 = 96.0;
/// Size of the smallest cells at a corner, metres.
const FINEST: f32 = 0.002;
/// Most times a cell is split in halves.
const MOST_SPLITS: u32 = 10;
/// How wrong a distance may be right at the edge in metres, and how much more
/// for every metre away from it.
const WRONG: [f32; 2] = [0.0005, 0.1];
/// Walls that turn by less than this (as a sine) are taken for one.
const TURN: f32 = 0.02;

/// A point of the floor in steps of the finest cells.
type Step = [u32; 2];

/// A cell: its first corner, and how many steps it is wide and deep.
type Cell = (Step, u32);

/// The four corners of a cell, row by row.
fn corners_of((at, size): Cell) -> [Step; 4] {
    let [x, z] = at;
    [[x, z], [x + size, z], [x, z + size], [x + size, z + size]]
}

struct Floor<'a> {
    edge: &'a [[f32; 2]],
    /// Where two walls meet.
    turns: Vec<Vec2>,
    from: Vec2,
    /// Metres of a step.
    step: Vec2,
    /// Distances from the edge that are known already.
    known: HashMap<Step, f32>,
}

impl Floor<'_> {
    fn place(&self, [x, z]: Step) -> Vec2 {
        self.from + self.step * Vec2::new(x as f32, z as f32)
    }

    fn distance(&mut self, at: Step) -> f32 {
        let (edge, place) = (self.edge, self.place(at));
        // Without an edge there is no floor beside it.
        *self.known.entry(at).or_insert_with(|| distance_to_edge(edge, place.to_array()).unwrap_or(f32::MAX))
    }

    /// Whether two triangles are right about all of a cell.
    fn is_even(&mut self, cell: Cell, [a, b, c, d]: [f32; 4]) -> bool {
        let ([x, z], size) = cell;
        let (least, most) = (self.place([x, z]), self.place([x + size, z + size]));
        if self.turns.iter().any(|turn| turn.cmpge(least).all() && turn.cmple(most).all()) {
            return false;
        }
        let half = size / 2;
        // The middle of the cell is on the side that both triangles share.
        [([half, 0], a, b), ([0, half], a, c), ([half, half], b, c), ([size, half], b, d), ([half, size], c, d)].into_iter().all(
            |([right, down], one, other)| {
                let distance = self.distance([x + right, z + down]);
                (distance - (one + other) * 0.5).abs() <= WRONG[0] + WRONG[1] * distance.abs().min(one.abs()).min(other.abs())
            },
        )
    }

    /// Add a cell, or the smaller ones it needs.
    fn add(&mut self, cell: Cell, cells: &mut Vec<Cell>) {
        let distances = corners_of(cell).map(|at| self.distance(at));
        // Nothing is drawn deep in the room and far outside.
        if distances.iter().all(|d| *d >= GLOW_WIDTH) || distances.iter().all(|d| *d <= -OUTSIDE_WIDTH) {
            return;
        }
        if cell.1 < 2 || self.is_even(cell, distances) {
            cells.push(cell);
            return;
        }
        for quarter in corners_of((cell.0, cell.1 / 2)) {
            self.add((quarter, cell.1 / 2), cells);
        }
    }
}

/// Add the corners of the smaller cells beside a side, from its start and
/// without its end.
fn along_side(from: Step, to: Step, numbers: &HashMap<Step, u32>, outline: &mut Vec<u32>) {
    let middle = [(from[0] + to[0]) / 2, (from[1] + to[1]) / 2];
    if middle != from && middle != to && numbers.contains_key(&middle) {
        along_side(from, middle, numbers, outline);
        along_side(middle, to, numbers, outline);
    } else {
        outline.push(numbers[&from]);
    }
}

/// The floor along a closed edge, on both sides of it: points and triangles.
pub(super) fn floor(corners: &[[f32; 2]]) -> (Vec<Corner>, Vec<u32>) {
    let points = || corners.iter().map(|c| Vec2::from_array(*c)).filter(|c| c.is_finite());
    let (Some(least), Some(most)) = (points().reduce(Vec2::min), points().reduce(Vec2::max)) else { return Default::default() };
    let (from, size) = (least - OUTSIDE_WIDTH, most - least + 2.0 * OUTSIDE_WIDTH);
    let count = (size / CELL).ceil().clamp(Vec2::ONE, Vec2::splat(MOST_CELLS));
    let splits = ((size / count).max_element() / FINEST).log2().ceil().clamp(0.0, MOST_SPLITS as f32) as u32;
    let steps = 1 << splits;

    let walls: Vec<Vec2> = edges(corners).iter().filter(|(a, b)| a.distance(*b) >= SHORTEST).map(|(a, b)| (*b - *a).normalize_or_zero()).collect();
    let starts = edges(corners).into_iter().filter(|(a, b)| a.distance(*b) >= SHORTEST).map(|(a, _)| a);
    let turns = starts.enumerate().filter(|(i, _)| {
        let before = walls[(i + walls.len() - 1) % walls.len()];
        before.perp_dot(walls[*i]).abs() > TURN || before.dot(walls[*i]) < 0.0
    });
    let turns = turns.map(|(_, at)| at).collect();
    let mut floor = Floor { edge: corners, turns, from, step: size / count / steps as f32, known: HashMap::new() };

    let mut cells = Vec::new();
    for (z, x) in (0..count.y as u32).flat_map(|z| (0..count.x as u32).map(move |x| (z, x))) {
        floor.add(([x * steps, z * steps], steps), &mut cells);
    }

    let mut numbers = HashMap::new();
    let mut vertices = Vec::new();
    let mut vertex = |floor: &mut Floor<'_>, at: Step| {
        vertices.push(Corner { at: floor.place(at).to_array(), along: [floor.distance(at), 0.0], side: [0.0; 2] });
        vertices.len() as u32 - 1
    };
    for at in cells.iter().flat_map(|cell| corners_of(*cell)) {
        numbers.entry(at).or_insert_with(|| vertex(&mut floor, at));
    }
    let mut indices = Vec::new();
    for cell in cells {
        let [a, b, c, d] = corners_of(cell);
        // The corners of smaller cells next to it belong to its outline too,
        // or there would be cracks.
        let mut outline = Vec::with_capacity(4);
        for (from, to) in [(a, b), (b, d), (d, c), (c, a)] {
            along_side(from, to, &numbers, &mut outline);
        }
        if let [a, b, d, c] = outline[..] {
            indices.extend([a, b, c, c, b, d]);
        } else {
            let middle = vertex(&mut floor, [a[0] + cell.1 / 2, a[1] + cell.1 / 2]);
            for (i, from) in outline.iter().enumerate() {
                indices.extend([middle, *from, outline[(i + 1) % outline.len()]]);
            }
        }
    }
    (vertices, indices)
}

#[cfg(test)]
mod tests {
    use super::*;

    const ROOM: [[f32; 2]; 4] = [[-1.0, -2.0], [1.0, -2.0], [1.0, 2.0], [-1.0, 2.0]];

    fn rectangle(width: f32, depth: f32, turned: f32) -> Vec<[f32; 2]> {
        let corners = [[-0.5, -0.5], [0.5, -0.5], [0.5, 0.5], [-0.5, 0.5]];
        corners.map(|[x, z]| Vec2::from_angle(turned).rotate(Vec2::new(x * width, z * depth)).to_array()).to_vec()
    }

    /// What the triangles say about the distance of points near `around`,
    /// which is the exact one everywhere in a perfect mesh: how far from the
    /// edge a point on the wrong side of it is at most.
    fn worst_side((points, indices): &(Vec<Corner>, Vec<u32>), edge: &[[f32; 2]], around: Vec2) -> f32 {
        const REACH: f32 = 0.2;
        let mut worst = 0.0f32;
        let mut covered = 0;
        for triangle in indices.chunks(3) {
            let [a, b, c] = [0, 1, 2].map(|i| points[triangle[i] as usize]);
            let at = [a, b, c].map(|corner| Vec2::from_array(corner.at));
            let (low, high) = (at[0].min(at[1]).min(at[2]), at[0].max(at[1]).max(at[2]));
            if low.cmpgt(around + REACH).any() || high.cmplt(around - REACH).any() {
                continue;
            }
            let area = (at[1] - at[0]).perp_dot(at[2] - at[0]);
            // The points of a raster of 2 mm that are in the triangle.
            let first = ((low - around) / 0.002 - 0.5).ceil().max(Vec2::splat(-100.0));
            let last = ((high - around) / 0.002 - 0.5).floor().min(Vec2::splat(99.0));
            for z in first.y as i32..=last.y as i32 {
                for x in first.x as i32..=last.x as i32 {
                    let p = around + (Vec2::new(x as f32, z as f32) + 0.5) * 0.002;
                    let v = (p - at[0]).perp_dot(at[2] - at[0]) / area;
                    let w = (at[1] - at[0]).perp_dot(p - at[0]) / area;
                    if v < 0.0 || w < 0.0 || v + w > 1.0 {
                        continue;
                    }
                    covered += 1;
                    let said = a.along[0] * (1.0 - v - w) + b.along[0] * v + c.along[0] * w;
                    let real = distance_to_edge(edge, p.to_array()).unwrap();
                    if said * real < 0.0 {
                        worst = worst.max(real.abs());
                    }
                }
            }
        }
        assert!(covered > 38_000, "all of the floor near {around} is there: {covered}");
        worst
    }

    #[test]
    fn the_floor_knows_how_far_the_edge_is() {
        let (points, indices) = floor(&ROOM);
        assert!(!indices.is_empty() && indices.len() % 3 == 0);
        for corner in &points {
            assert_eq!(Some(corner.along[0]), distance_to_edge(&ROOM, corner.at));
        }
        // The middle of the room is left out.
        let drawn = |p: Vec2| indices.iter().any(|i| Vec2::from_array(points[*i as usize].at).distance(p) < 0.12);
        assert!(!drawn(Vec2::ZERO) && drawn(Vec2::new(0.9, 0.0)) && drawn(Vec2::new(1.5, 0.0)));
        // A hall doesn't need many more points than a room.
        let hall = [[0.0, 0.0], [60.0, 0.0], [60.0, 60.0], [0.0, 60.0]];
        assert!(floor(&hall).0.len() <= 97 * 97 + 4 * 500, "{}", floor(&hall).0.len());
        assert!(floor(&[]).1.is_empty() && floor(&[[f32::NAN; 2]]).1.is_empty());
    }

    #[test]
    fn nothing_inside_counts_as_outside_at_a_corner() {
        let l_shape = vec![[0.0, 0.0], [2.13, 0.0], [2.13, 1.07], [1.04, 1.07], [1.04, 2.21], [0.0, 2.21]];
        for room in [rectangle(2.5, 3.25, 0.0), rectangle(2.05, 2.05, 0.0), rectangle(4.0, 4.0, 0.0), rectangle(3.33, 2.71, 0.4), l_shape] {
            let mesh = floor(&room);
            for corner in &room {
                let worst = worst_side(&mesh, &room, Vec2::from_array(*corner));
                assert!(worst < 0.0011, "{room:?} at {corner:?}: {} mm", worst * 1000.0);
            }
        }
    }

    #[test]
    fn large_and_small_cells_meet_without_a_crack() {
        let (points, indices) = floor(&rectangle(2.5, 3.25, 0.0));
        let place = |i: u32| Vec2::from_array(points[i as usize].at);
        let mut sides: HashMap<(u32, u32), u32> = HashMap::new();
        for triangle in indices.chunks(3) {
            for (a, b) in [(0, 1), (1, 2), (2, 0)] {
                let (a, b) = (triangle[a], triangle[b]);
                *sides.entry((a.min(b), a.max(b))).or_default() += 1;
            }
        }
        assert!(sides.values().all(|count| *count <= 2), "nothing is covered twice");
        // A side that only one triangle has is the end of the floor; no
        // other point may lie on it.
        for ((a, b), _) in sides.iter().filter(|(_, count)| **count == 1) {
            let (a, b) = (place(*a), place(*b));
            let on_it = |p: Vec2| p.distance(a) + p.distance(b) < a.distance(b) + 1e-6 && p.distance(a) > 5e-4 && p.distance(b) > 5e-4;
            assert!(!points.iter().any(|corner| on_it(Vec2::from_array(corner.at))), "{a} to {b}");
        }
    }

    #[test]
    fn a_hand_drawn_edge_needs_no_huge_floor() {
        // Many short walls that curve, 6 m across.
        let round: Vec<[f32; 2]> = (0..240).map(|i| (Vec2::from_angle(i as f32 * 1.5f32.to_radians()) * 3.0).to_array()).collect();
        let (points, _) = floor(&round);
        assert!(points.len() < 20_000, "{}", points.len());
    }
}
