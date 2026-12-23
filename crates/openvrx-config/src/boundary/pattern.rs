//! What the walls and the floor of the boundary look like at one point.
//!
//! The headset draws the boundary with `boundary.hlsl` of the compositor.
//! These are the same formulas for the processor, so that the settings pages
//! can show the real thing ([`super::view`]).  A test of the compositor draws
//! both and compares them: whoever changes one has to change the other.

use glam::{Vec2, Vec3};

use super::{BoundaryConfig, BoundaryStyle};

/// How much of a plain wall covers what is behind it.
const PLAIN: f32 = 0.30;
/// The same for the inside of a square.
const SQUARE: f32 = 0.45;
/// The space between two squares as a part of a cell at most.  The settings
/// stay below it; cells that were made to fit a short wall may not.
const WIDEST_GAP: f32 = 0.6;
/// The same of a line or a dot, so that something stays open beside it.
const WIDEST_LINE: f32 = 0.7;
/// How far the light of the line on the floor reaches into the room, metres.
pub const GLOW_WIDTH: f32 = 0.35;
/// How far the floor outside is filled, metres.
pub const OUTSIDE_WIDTH: f32 = 1.5;
/// How far around a hand that touches the wall the warning colour reaches,
/// metres.
pub const TOUCH_REACH: f32 = 0.6;

/// How far a point on a surface moves when the pixel that sees it is the
/// next one to the right, or the next one below.
#[derive(Debug, Clone, Copy)]
pub struct Pixel {
    /// To the right.
    pub right: Vec2,
    /// Down.
    pub down: Vec2,
}

impl Pixel {
    /// Size of the pixel in a direction, in units of the surface.
    pub fn along(&self, direction: Vec2) -> f32 {
        Vec2::new(direction.dot(self.right), direction.dot(self.down)).length().max(1e-5)
    }
}

/// From 0 to 1 between two values, slowly at both ends.
pub fn smooth(from: f32, to: f32, value: f32) -> f32 {
    let t = ((value - from) / (to - from)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn mix(from: f32, to: f32, part: f32) -> f32 {
    from + (to - from) * part
}

fn part(value: f32) -> f32 {
    value - value.floor()
}

/// How much of a line covers a pixel `from` its middle.  A line thinner than
/// a pixel is drawn one pixel wide and as much weaker, so that it neither
/// breaks up nor flickers while the head moves.
pub fn covered(from: f32, width: f32, pixel: f32) -> f32 {
    let drawn = width.max(pixel);
    ((drawn * 0.5 - from) / pixel + 0.5).clamp(0.0, 1.0) * width / drawn
}

/// Where a pixel sees more than a cell of a pattern, only its average.
fn averaged(seen: f32, average: f32, pixel: f32) -> f32 {
    mix(seen, average.min(1.0), (pixel * 2.0 - 1.0).clamp(0.0, 1.0))
}

/// Lines at every whole number.
fn lines(p: f32, width: f32, pixel: f32) -> f32 {
    let width = width.min(WIDEST_LINE);
    averaged(covered((part(p + 0.5) - 0.5).abs(), width, pixel), width, pixel)
}

/// The middle of the nearest cell to a point, when the cells of every second
/// row lie between those of the row before; as seen from there.
fn staggered(p: Vec2, size: Vec2) -> Vec2 {
    let to = |shift: f32| {
        let q = p / size + Vec2::splat(shift);
        (q - q.floor() - 0.5) * size
    };
    let (even, odd) = (to(0.0), to(0.5));
    if even.length_squared() < odd.length_squared() {
        even
    } else {
        odd
    }
}

/// The edges of hexagons that are one wide.
fn hexagons(p: Vec2, width: f32, pixel: impl Fn(Vec2) -> f32) -> f32 {
    let width = width.min(WIDEST_LINE);
    let from = staggered(p, Vec2::new(1.0, 1.732_050_8));
    let q = from.abs();
    let slanted = q.x * 0.5 + q.y * 0.866_025_4;
    let side = if q.x > slanted { Vec2::X } else { Vec2::new(0.5f32.copysign(from.x), 0.866_025_4f32.copysign(from.y)) };
    let pixel = pixel(side);
    averaged(covered(0.5 - q.x.max(slanted), width, pixel), width * (2.0 - width), pixel)
}

/// Round dots, one per cell and one between every four.
fn dots(p: Vec2, width: f32, pixel: impl Fn(Vec2) -> f32) -> f32 {
    let width = width.min(WIDEST_LINE);
    let from = staggered(p, Vec2::ONE);
    let pixel = pixel(if from.length_squared() > 1e-8 { from.normalize() } else { Vec2::X });
    let drawn = width.max(pixel);
    let seen = ((drawn * 0.5 - from.length()) / pixel + 0.5).clamp(0.0, 1.0) * (width / drawn) * (width / drawn);
    averaged(seen, width * width * std::f32::consts::FRAC_PI_2, pixel)
}

/// Squares with round corners and gaps between them, whose width is a part of
/// a cell's width and height.  Like a thin line, a gap thinner than a pixel is
/// drawn one pixel wide and as much weaker.
fn squares(p: Vec2, gap: Vec2, pixel: impl Fn(Vec2) -> f32) -> f32 {
    const ROUND: f32 = 0.08;
    let gap = gap.min(Vec2::splat(WIDEST_GAP));
    let from = Vec2::new(part(p.x), part(p.y)) - 0.5;
    let q = from.abs() - (0.5 - gap * 0.5) + ROUND;
    let out = q.max(Vec2::ZERO);
    let distance = out.length() + q.x.max(q.y).min(0.0) - ROUND;
    let side = if out.x > 0.0 && out.y > 0.0 {
        out.normalize()
    } else if q.x > q.y {
        Vec2::X
    } else {
        Vec2::Y
    };
    let pixel = pixel(side * Vec2::new(1f32.copysign(from.x), 1f32.copysign(from.y)));
    let width = gap.dot(side * side);
    let drawn = width.max(pixel);
    let open = ((distance + (drawn - width) * 0.5) / pixel + 0.5).clamp(0.0, 1.0) * width / drawn;
    averaged(1.0 - open, (1.0 - gap.x) * (1.0 - gap.y), pixel)
}

/// How much of what is behind it a wall covers.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Cover {
    /// With the walls' colour.
    pub wall: f32,
    /// With the posts', over it.
    pub post: f32,
}

/// A wall at a point: `at` is how far along the wall and how high above the
/// floor it is, `length` that of the whole wall, all in metres.  `moved` is
/// how many cells the pattern has gone.
pub fn wall(config: &BoundaryConfig, at: Vec2, length: f32, pixel: &Pixel, moved: f32) -> Cover {
    let height = config.wall_height();
    let width = config.drawn_line_width();
    // Cells per metre, so that whole ones fit.
    let fit = |length: f32, cell: f32| (length / cell).round().max(1.0) / length;
    let across = fit(length, config.grid_size);
    let up = fit(height, config.grid_size);
    let level = pixel.along(Vec2::Y);
    // Cells that are as high as they are wide.
    let even = Vec2::new(at.x * across + moved, at.y * across);
    let in_cells = |direction: Vec2| pixel.along(direction * across);
    let row = |moved: f32| lines(at.y * up - moved, width * up, level * up);
    let mut post = 0.0;
    let pattern = match config.style {
        BoundaryStyle::Grid => lines(even.x, width * across, pixel.along(Vec2::X) * across).max(row(0.0)),
        BoundaryStyle::Posts => {
            let posts = fit(length, config.post_spacing);
            post = lines(at.x * posts + moved, width * 1.8 * posts, pixel.along(Vec2::X) * posts);
            0.0
        }
        BoundaryStyle::Floor => return Cover { wall: 0.0, post: 0.0 },
        BoundaryStyle::Squares => {
            let cells = Vec2::new(across, up);
            squares(Vec2::new(even.x, at.y * up), width * 5.0 * cells, |side| pixel.along(side * cells)) * SQUARE
        }
        BoundaryStyle::Wall => PLAIN,
        BoundaryStyle::Dots => dots(even, width * 3.0 * across, in_cells),
        BoundaryStyle::Hexagons => hexagons(even, width * across, in_cells),
        BoundaryStyle::Lines => row(moved),
        BoundaryStyle::Diagonal => lines(even.x + even.y, width * 2.0 * std::f32::consts::SQRT_2 * across, in_cells(Vec2::ONE)),
    };
    let fade = if config.top_fade > 0.0 { smooth(0.0, 1.0, (1.0 - at.y / height) / config.top_fade) } else { 1.0 };
    let edge = ((height - at.y) / level + 0.5).clamp(0.0, 1.0);
    let mut wall = mix(pattern, 1.0, config.fill) * fade;
    if config.top_line {
        let thick = width * 1.2;
        wall = wall.max(covered((height - thick * 0.5 - at.y).abs(), thick, level));
    }
    Cover { wall: wall * edge, post: post * fade * edge }
}

/// Somebody who makes the boundary appear.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Visitor {
    /// Where they are.
    pub at: Vec3,
    /// How strongly the edge shows at them, 0 to 1.
    pub strength: f32,
    /// How far along the edge that reaches, metres.
    pub reach: f32,
    /// How far they are from the edge themselves, metres: within this much
    /// of `reach` nothing fades.
    pub own: f32,
    /// How much of the warning colour the edge has at them, 0 to 1.
    pub heat: f32,
    /// How far around them that reaches, metres.
    pub heat_reach: f32,
}

/// How strongly the edge shows at a point of the floor.  It fades over the
/// part of a visitor's reach that is beyond their own distance, so that the
/// point nearest to them is as strong as they make it.
pub fn strength(visitors: &[Visitor], softness: f32, p: Vec2) -> f32 {
    visitors.iter().fold(0.0, |most, visitor| {
        let inner = mix(visitor.reach, visitor.own, softness).min(visitor.reach - 0.02);
        let from = p.distance(Vec2::new(visitor.at.x, visitor.at.z));
        most.max(visitor.strength * (1.0 - smooth(inner, visitor.reach, from)))
    })
}

/// How much of the warning colour a point has, by its distance from every
/// visitor.
pub fn heat(visitors: &[Visitor], distance: impl Fn(Vec3) -> f32) -> f32 {
    visitors.iter().fold(0.0, |most, v| most.max(v.heat * (1.0 - smooth(0.0, v.heat_reach, distance(v.at)))))
}

/// How much of the warning colour the edge has at a visitor who is
/// `distance` metres from it; negative distances are outside.
pub fn heat_at(distance: f32, warning_distance: f32) -> f32 {
    if warning_distance > 0.0 {
        1.0 - smooth(warning_distance * 0.25, warning_distance, distance)
    } else {
        0.0
    }
}

/// The light of the line on the floor inside the room, and the filled floor
/// outside, at a distance from the edge that is negative outside.
pub fn floor(config: &BoundaryConfig, distance: f32) -> [f32; 2] {
    let inside = 1.0 - (distance / GLOW_WIDTH).clamp(0.0, 1.0);
    let outside = 1.0 - smooth(0.0, OUTSIDE_WIDTH, -distance);
    [config.floor_glow * 0.5 * inside * inside, config.outside_fill * outside]
}

/// How much of the line on the floor covers a point `along` it and `across`
/// from its middle, on an edge of this length.
pub fn floor_line(config: &BoundaryConfig, along: f32, across: f32, length: f32, pixel: [f32; 2]) -> f32 {
    use super::FloorLine;
    let width = config.floor_line_width;
    let solid = covered(across.abs(), width, pixel[1]);
    let period = match config.floor_line {
        FloorLine::Solid => return solid,
        FloorLine::Dashed => width * 6.0,
        FloorLine::Dotted => width * 2.5,
    };
    let fitted = length / (length / period).round().max(1.0);
    let from = (part(along / fitted) - 0.5).abs() * fitted;
    let cells = pixel[0] / fitted;
    if config.floor_line == FloorLine::Dashed {
        solid * averaged(covered(from, fitted * 4.0 / 6.0, pixel[0]), 4.0 / 6.0, cells)
    } else {
        let dot = covered(Vec2::new(from, across).length(), width, pixel[0].max(pixel[1]));
        mix(dot, solid * 0.31, (cells * 2.0 - 1.0).clamp(0.0, 1.0))
    }
}

#[cfg(test)]
mod tests {
    use super::super::{BoundaryPreset, GRID_SIZE_RANGE, LINE_WIDTH_RANGE};
    use super::*;

    /// How much a wall of 4 m covers on average between two heights, in a picture whose
    /// pixels lie side by side on it.
    fn covers(config: &BoundaryConfig, heights: std::ops::Range<f32>, moved: f32) -> f32 {
        const STEPS: usize = 120;
        let pixel = Pixel { right: Vec2::new(4.0 / STEPS as f32, 0.0), down: Vec2::new(0.0, -(heights.end - heights.start) / STEPS as f32) };
        let seen = |i: usize| {
            let at = |i: usize| (i as f32 + 0.5) / STEPS as f32;
            let at = Vec2::new(at(i % STEPS) * 4.0, heights.start + at(i / STEPS) * (heights.end - heights.start));
            let cover = wall(config, at, 4.0, &pixel, moved);
            cover.wall.max(cover.post)
        };
        (0..STEPS * STEPS).map(seen).sum::<f32>() / (STEPS * STEPS) as f32
    }

    #[test]
    fn no_choice_of_sizes_makes_a_pattern_vanish() {
        for style in BoundaryStyle::ALL.into_iter().filter(|style| style.has_walls()) {
            // Posts have their own distance from each other.
            for grid_size in [*GRID_SIZE_RANGE.start(), 0.2, 0.34, 0.6, *GRID_SIZE_RANGE.end()] {
                for line_width in [*LINE_WIDTH_RANGE.start(), 0.01, 0.025, 0.05, *LINE_WIDTH_RANGE.end()] {
                    let config =
                        BoundaryConfig { style, grid_size, line_width, post_spacing: grid_size, fill: 0.0, top_fade: 0.0, top_line: false, ..Default::default() };
                    config.validate().unwrap();
                    let seen = covers(&config, 0.0..2.0, 0.0);
                    // Lines are as faint as they are thin; squares and dots
                    // of any size have to be seen.
                    let least = match style {
                        BoundaryStyle::Squares => 0.1,
                        BoundaryStyle::Wall => 0.29,
                        BoundaryStyle::Dots => (config.part_size() / grid_size).powi(2),
                        _ => config.part_size() / grid_size.max(1.0) * 0.8,
                    };
                    assert!(seen >= least, "{style:?}, cells of {grid_size}, lines of {line_width}: {seen}");
                    // The game has to be seen between them, also from where a
                    // pixel is larger than a cell.
                    let far = Pixel { right: Vec2::new(5.0, 0.0), down: Vec2::new(0.0, -5.0) };
                    let far = wall(&config, Vec2::new(1.1, 0.9), 4.0, &far, 0.0);
                    let most = seen.max(far.wall.max(far.post));
                    assert!(most <= 0.8, "{style:?}, cells of {grid_size}, lines of {line_width}: {most}, a solid wall");
                }
            }
        }
    }

    #[test]
    fn the_space_between_squares_is_as_wide_as_the_settings_say() {
        // Cells that aren't quite as high as they are wide.
        for (grid_size, height, size) in [(0.34, 2.0, 0.05), (0.34, 2.0, 0.17), (0.2, 1.3, 0.1), (2.0, 4.0, 0.3), (0.6, 2.0, 0.01)] {
            let mut config =
                BoundaryConfig { style: BoundaryStyle::Squares, grid_size, height, fill: 0.0, top_fade: 0.0, top_line: false, ..Default::default() };
            config.set_part_size(size);
            // Along a line across the middle of the squares, in steps of a
            // tenth of a millimetre.
            const STEP: f32 = 1e-4;
            let pixel = Pixel { right: Vec2::new(STEP, 0.0), down: Vec2::new(0.0, -STEP) };
            let gaps = |length: f32, at: &dyn Fn(f32) -> Vec2| {
                let cells = (length / grid_size).round();
                let cell = length / cells;
                let steps = (cell / STEP) as usize;
                let open = |i: usize| 1.0 - wall(&config, at(i as f32 * STEP), 4.0, &pixel, 0.0).wall / SQUARE;
                (0..steps).map(open).sum::<f32>() * STEP
            };
            let middle = |length: f32| length / (length / grid_size).round() * 0.5;
            let across = gaps(4.0, &|x| Vec2::new(x, middle(height)));
            let up = gaps(height, &|y| Vec2::new(middle(4.0), y));
            assert!((across - size).abs() < 1e-3 && (up - size).abs() < 1e-3, "{size}: {across} and {up}");
        }
    }

    #[test]
    fn walls_shorter_than_a_cell_stay_open_too() {
        // One cell has to fit, whose lines were chosen for larger ones.
        for style in BoundaryStyle::ALL.into_iter().filter(|style| style.has_pattern()) {
            let config = BoundaryConfig { style, line_width: 0.1, post_spacing: 0.34, fill: 0.0, top_fade: 0.0, top_line: false, ..Default::default() };
            let pixel = Pixel { right: Vec2::new(0.001, 0.0), down: Vec2::new(0.0, -0.001) };
            let covers = |i: usize| {
                let cover = wall(&config, Vec2::new((i % 80) as f32 * 0.001, (i / 80) as f32 * 0.005), 0.08, &pixel, 0.0);
                cover.wall.max(cover.post)
            };
            let least = (0..80 * 100).map(covers).fold(1.0, f32::min);
            assert!(least < 0.05, "{style:?}: {least}");
        }
    }

    #[test]
    fn lines_are_as_wide_as_the_settings_say() {
        // Tenths of a millimetre, so that nothing is averaged.
        const STEP: f32 = 1e-4;
        let pixel = Pixel { right: Vec2::new(STEP, 0.0), down: Vec2::new(0.0, -STEP) };
        for style in BoundaryStyle::ALL.into_iter().filter(|style| !matches!(style, BoundaryStyle::Floor | BoundaryStyle::Squares)) {
            for line_width in [0.004, 0.01, 0.03] {
                let config = BoundaryConfig {
                    style,
                    line_width,
                    grid_size: 0.4,
                    post_spacing: 0.4,
                    fill: 0.0,
                    top_fade: 0.0,
                    top_line: style == BoundaryStyle::Wall,
                    ..Default::default()
                };
                // From somewhere in a direction across exactly one line, or
                // through the middle of a dot; walls of 4 x 2 m with cells of
                // 0.4 m.
                let (from, ahead, length) = match style {
                    BoundaryStyle::Grid | BoundaryStyle::Posts => (Vec2::new(0.2, 0.2), Vec2::X, 0.4),
                    BoundaryStyle::Lines => (Vec2::new(0.2, 0.2), Vec2::Y, 0.4),
                    BoundaryStyle::Diagonal => (Vec2::new(0.1, 0.1), Vec2::ONE.normalize(), 0.4 * std::f32::consts::FRAC_1_SQRT_2),
                    BoundaryStyle::Hexagons => (Vec2::new(0.2, 0.4 * 0.866_025_4), Vec2::X, 0.4),
                    BoundaryStyle::Dots => (Vec2::new(0.0, 0.2), Vec2::X, 0.4),
                    _ => (Vec2::new(1.0, 1.8), Vec2::Y, 0.2),
                };
                // A plain wall is somewhat there everywhere.
                let ground = if style == BoundaryStyle::Wall { PLAIN } else { 0.0 };
                let seen = |i: usize| {
                    let cover = wall(&config, from + ahead * (i as f32 * STEP), 4.0, &pixel, 0.0);
                    (cover.wall.max(cover.post) - ground) / (1.0 - ground)
                };
                let width = (0..(length / STEP) as usize).map(seen).sum::<f32>() * STEP;
                let said = config.part_size();
                assert!((width - said).abs() < 3e-4, "{style:?}: {said} is drawn {width} wide");
            }
        }
    }

    #[test]
    fn thin_gaps_are_as_dark_as_they_are_wide() {
        let config = BoundaryConfig { style: BoundaryStyle::Squares, line_width: 0.002, fill: 0.0, top_fade: 0.0, top_line: false, ..Default::default() };
        // Pixels of 2 cm over gaps of 1 cm, wherever the pixels begin.
        let pixel = Pixel { right: Vec2::new(0.02, 0.0), down: Vec2::new(0.0, -0.02) };
        let seen: Vec<f32> = (0..8)
            .map(|shift| (0..190).map(|i| wall(&config, Vec2::new(i as f32 * 0.02 + shift as f32 * 0.0025, 0.5), 4.0, &pixel, 0.0).wall).sum::<f32>() / 190.0)
            .collect();
        let expected = SQUARE * (1.0 - 0.01 / 0.34);
        assert!(seen.iter().all(|seen| (seen - expected).abs() < expected * 0.02), "{expected}: {seen:?}");
    }

    #[test]
    fn every_look_is_clearly_there_in_front_of_the_eyes() {
        for preset in BoundaryPreset::ALL {
            let config = preset.applied_to(&BoundaryConfig::default());
            assert!(config.top_fade <= 0.25, "{}", preset.label());
            // Around 1.7 m, compared to walls that don't fade.
            let up = covers(&config, 1.6..1.8, 0.0);
            let below = covers(&BoundaryConfig { top_fade: 0.0, ..config.clone() }, 1.6..1.8, 0.0);
            assert!(up >= below * 0.75, "{}: {up} of {below}", preset.label());
            let pixel = Pixel { right: Vec2::new(0.002, 0.0), down: Vec2::new(0.0, -0.002) };
            // Every pattern has a line or a dot within a hand's width of it.
            let near = (0..40).flat_map(|z| (0..400).map(move |x| Vec2::new(x as f32 * 0.01, 1.6 + z as f32 * 0.005)));
            let strongest = near.map(|at| wall(&config, at, 4.0, &pixel, 0.0).wall).fold(0.0, f32::max);
            assert!(strongest * config.wall_opacity() > 0.35, "{}: {strongest}", preset.label());
        }
    }

    #[test]
    fn the_nearest_point_of_the_edge_has_the_full_strength() {
        for softness in [0.0, 0.4, 0.65, 0.8, 1.0] {
            for reach in [0.3, 1.3, 10.0] {
                for own in [0.0, 0.3, 0.7, 2.0, 2.9] {
                    let visitor = Visitor { at: Vec3::ZERO, strength: 1.0, reach: reach + own, own, heat: 0.0, heat_reach: 1.0 };
                    let at = |from: f32| strength(&[visitor], softness, Vec2::new(from, 0.0));
                    assert!(at(own) > 0.999, "{softness} {reach} {own}: {}", at(own));
                    assert_eq!(at(own + reach + 0.01), 0.0);
                }
            }
        }
        // It still is what makes the ends soft.
        let visitor = Visitor { at: Vec3::ZERO, strength: 1.0, reach: 2.0, own: 1.0, heat: 0.0, heat_reach: 1.0 };
        let middle = |softness: f32| strength(&[visitor], softness, Vec2::new(1.5, 0.0));
        assert!(middle(0.0) == 1.0 && (middle(1.0) - 0.5).abs() < 1e-3);
    }

    #[test]
    fn patterns_move_the_way_the_settings_say() {
        let pixel = Pixel { right: Vec2::new(0.002, 0.0), down: Vec2::new(0.0, -0.002) };
        for style in BoundaryStyle::ALL.into_iter().filter(|style| style.has_pattern()) {
            let config = BoundaryConfig { style, fill: 0.0, top_fade: 0.0, top_line: false, line_width: 0.03, ..Default::default() };
            let seen = |at: Vec2, moved: f32| {
                let cover = wall(&config, at, 4.0, &pixel, moved);
                cover.wall.max(cover.post)
            };
            // How far a quarter of a cell is on this wall.
            let cell = if style == BoundaryStyle::Posts { 4.0 / 8.0 } else { 4.0 / 12.0 };
            let step = if style.moves_up() { Vec2::new(0.0, 2.0 / 6.0 * 0.25) } else { Vec2::new(cell * -0.25, 0.0) };
            let points = || (0..400).map(|i| Vec2::new(1.0 + (i % 20) as f32 * 0.037, 0.5 + (i / 20) as f32 * 0.041));
            let off = points().map(|at| (seen(at + step, 0.25) - seen(at, 0.0)).abs()).fold(0.0, f32::max);
            assert!(off < 0.05, "{style:?}: {off}");
        }
    }
}
