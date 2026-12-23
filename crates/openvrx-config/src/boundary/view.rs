//! Pictures of the boundary for the settings pages, drawn by the processor
//! with the headset's own formulas ([`super::pattern`]).

use glam::{Quat, Vec2, Vec3};

use super::pattern::{self, Pixel, Visitor};
use super::{BoundaryConfig, BoundaryStyle};
use crate::headset::HexColor;

/// Rows that are worth a thread of their own.
const ROWS: usize = 24;

/// A small picture of a style in this colour, for a list of all of them.
/// The other settings are chosen so that it can be told from the others at
/// that size.
pub fn tile(style: BoundaryStyle, color: HexColor, size: [usize; 2]) -> Vec<[u8; 3]> {
    let config = BoundaryConfig {
        style,
        color,
        opacity: 1.0,
        height: 1.02,
        grid_size: 0.26,
        post_spacing: 0.3,
        line_width: 0.016,
        floor_line_width: 0.03,
        top_fade: 0.0,
        top_line: false,
        ..Default::default()
    };
    Scene::sample(size[0] as f32 / size[1].max(1) as f32).draw(&config, size)
}

/// Opacity that a part in the warning colour has at least.
pub const WARNED_OPACITY: f32 = 0.85;
/// How much the wall is filled where somebody touches it.
pub const TOUCHED_FILL: f32 = 0.35;

/// A room, and an eye that looks at its boundary.
#[derive(Debug, Clone)]
pub struct Scene {
    /// Where the eye is.
    pub eye: Vec3,
    /// How far it is turned to the left, in radians.
    pub yaw: f32,
    /// How far it looks up, in radians.
    pub pitch: f32,
    /// Edges of its view as tangents: left, right, up, down.
    pub view: [f32; 4],
    /// Height of the floor.
    pub floor: f32,
    /// Corners of the boundary, x and z.
    pub corners: Vec<Vec2>,
    /// Who makes it appear.
    pub visitors: Vec<Visitor>,
    /// How much of all of it has the warning colour, 0 to 1.
    pub warned: f32,
    /// What is behind it below the horizon and above it, in linear light.
    pub behind: [Vec3; 2],
}

/// Distance of a point from the edge of a polygon, negative outside, and
/// the nearest edge with how far along it that is.
fn nearest(corners: &[Vec2], p: Vec2) -> Option<(f32, usize, f32)> {
    let edge = |i: usize| (corners[i], corners[(i + 1) % corners.len()]);
    let (from, i, along) = (0..corners.len())
        .map(|i| {
            let (a, b) = edge(i);
            let length = a.distance(b).max(1e-6);
            let along = (p - a).dot(b - a) / length;
            (p.distance(a + (b - a) * (along / length).clamp(0.0, 1.0)), i, along)
        })
        .min_by(|a, b| a.0.total_cmp(&b.0))?;
    let crosses = |i: &usize| {
        let (a, b) = edge(*i);
        (a.y > p.y) != (b.y > p.y) && p.x < a.x + (p.y - a.y) / (b.y - a.y) * (b.x - a.x)
    };
    let inside = (0..corners.len()).filter(crosses).count() % 2 == 1;
    Some((if inside { from } else { -from }, i, along))
}

fn over(below: Vec3, color: Vec3, cover: f32) -> Vec3 {
    below + (color - below) * cover.clamp(0.0, 1.0)
}

impl Scene {
    /// The corner of a room seen from inside, with a hand at the wall ahead
    /// that touches it: everything the settings change.
    pub fn room(config: &BoundaryConfig, aspect: f32) -> Self {
        let corners = vec![Vec2::new(-3.6, -1.5), Vec2::new(0.35, -1.5), Vec2::new(0.35, 1.8), Vec2::new(-3.6, 1.8)];
        // Beside the wall, as close as a hand gets that is about to go
        // through it.
        let hand = Vec3::new(-0.6, 1.15, -1.5);
        let reach = config.reach;
        let visitor =
            Visitor { at: hand, strength: 1.0, reach, own: 0.0, heat: pattern::heat_at(0.0, config.warning_distance), heat_reach: pattern::TOUCH_REACH };
        let up = 0.86;
        Self {
            eye: Vec3::new(-0.75, 1.6, -0.15),
            yaw: -0.06,
            pitch: -0.35,
            view: [-up * aspect, up * aspect, up, -up],
            floor: 0.0,
            corners,
            visitors: vec![visitor],
            warned: 0.0,
            behind: [Vec3::splat(0.010), Vec3::splat(0.006)],
        }
    }

    /// A piece of a wall right ahead and a little of the floor, for a small picture of a style.
    pub fn sample(aspect: f32) -> Self {
        let up = 0.5;
        let (far, wide) = (-1.2, 12.0);
        Self {
            eye: Vec3::new(0.0, 0.36, 0.0),
            yaw: 0.0,
            pitch: 0.0,
            view: [-up * aspect, up * aspect, up, -up],
            floor: 0.0,
            corners: vec![Vec2::new(-wide, far), Vec2::new(wide, far), Vec2::new(wide, wide), Vec2::new(-wide, wide)],
            visitors: vec![Visitor { at: Vec3::new(0.0, 1.0, far), strength: 1.0, reach: 9.0, own: 0.0, heat: 0.0, heat_reach: 1.0 }],
            warned: 0.0,
            behind: [Vec3::ZERO; 2],
        }
    }

    /// Draw it: gamma-encoded red, green and blue, row by row.
    pub fn draw(&self, config: &BoundaryConfig, size: [usize; 2]) -> Vec<[u8; 3]> {
        let turned = Quat::from_rotation_y(self.yaw) * Quat::from_rotation_x(self.pitch);
        let ray = |x: f32, y: f32| {
            let [left, right, up, down] = self.view;
            turned * Vec3::new(left + (right - left) * x / size[0] as f32, up + (down - up) * y / size[1] as f32, -1.0)
        };
        let mut picture = vec![[0; 3]; size[0] * size[1]];
        if picture.is_empty() {
            return picture;
        }
        // A page draws it again for every step of a slider.
        let threads = std::thread::available_parallelism().map_or(1, usize::from).min(size[1] / ROWS).clamp(1, 8);
        let rows = size[1].div_ceil(threads);
        std::thread::scope(|scope| {
            for (part, pixels) in picture.chunks_mut(rows * size[0]).enumerate() {
                scope.spawn(move || {
                    for (i, pixel) in pixels.iter_mut().enumerate() {
                        let (x, y) = ((i % size[0]) as f32 + 0.5, (part * rows + i / size[0]) as f32 + 0.5);
                        *pixel = encoded(self.seen(config, [ray(x, y), ray(x + 1.0, y), ray(x, y + 1.0)]));
                    }
                });
            }
        });
        picture
    }

    /// What is seen along a ray, and how it moves with the pixel's
    /// neighbours.
    fn seen(&self, config: &BoundaryConfig, rays: [Vec3; 3]) -> Vec3 {
        let color = |c: HexColor| Vec3::from_array(c.linear());
        let warning = color(config.outside.color);
        let shown = |p: Vec2| pattern::strength(&self.visitors, config.softness, p);
        let mut light = self.behind[usize::from(rays[0].y >= 0.0)];

        let on_floor = rays.map(|ray| {
            let t = (self.floor - self.eye.y) / ray.y;
            (t > 0.0 && t.is_finite()).then(|| self.eye + ray * t).map(|p| Vec2::new(p.x, p.z))
        });
        let mut line = None;
        if let Some((p, (distance, edge, along))) = on_floor[0].and_then(|p| Some((p, nearest(&self.corners, p)?))) {
            let pixel = Pixel { right: on_floor[1].map_or(Vec2::ZERO, |q| q - p), down: on_floor[2].map_or(Vec2::ZERO, |q| q - p) };
            let (a, b) = (self.corners[edge], self.corners[(edge + 1) % self.corners.len()]);
            let ahead = (b - a).normalize_or_zero();
            let (size, close) = ([pixel.along(ahead), pixel.along(ahead.perp())], shown(p));
            let hot = pattern::heat(&self.visitors, |at| p.distance(Vec2::new(at.x, at.z))).max(self.warned);
            let tint = color(config.floor_line_color()).lerp(warning, hot);
            let opacity = config.floor_line_opacity() + (config.floor_line_opacity().max(WARNED_OPACITY) - config.floor_line_opacity()) * hot;
            let lit = if config.floor_outline { 1.0 } else { close };
            let [inside, outside] = pattern::floor(config, distance);
            let within = (distance / size[1] + 0.5).clamp(0.0, 1.0);
            light = over(light, tint, (inside * lit * within + outside * close * (1.0 - within)) * opacity);
            let cover = pattern::floor_line(config, along, distance, a.distance(b), size);
            line = Some((tint, cover * lit * opacity));
        }

        let walls = if config.style.has_walls() { self.corners.as_slice() } else { &[] };
        for (i, a) in walls.iter().enumerate() {
            let b = self.corners[(i + 1) % self.corners.len()];
            let length = a.distance(b);
            let ahead = (b - *a) / length;
            // How far along the wall and how high above the floor.
            let hit = |ray: Vec3| {
                let flat = Vec2::new(ray.x, ray.z);
                let t = (*a - Vec2::new(self.eye.x, self.eye.z)).perp_dot(ahead) / flat.perp_dot(ahead);
                (t > 0.0 && t.is_finite())
                    .then(|| self.eye + ray * t)
                    .map(|p| (p, Vec2::new((Vec2::new(p.x, p.z) - *a).dot(ahead), p.y - self.floor)))
            };
            let Some((p, at)) = hit(rays[0]).filter(|(_, at)| at.x >= 0.0 && at.x <= length && at.y >= 0.0) else { continue };
            let close = shown(Vec2::new(p.x, p.z));
            if close <= 0.0 {
                continue;
            }
            let next = |ray: Vec3| hit(ray).map_or(Vec2::ZERO, |(_, q)| q - at);
            let cover = pattern::wall(config, at, length, &Pixel { right: next(rays[1]), down: next(rays[2]) }, 0.0);
            let touched = pattern::heat(&self.visitors, |at| p.distance(at));
            let hot = touched.max(self.warned);
            let strong = |cover: f32| cover * (config.wall_opacity() + (config.wall_opacity().max(WARNED_OPACITY) - config.wall_opacity()) * hot);
            let edge = if at.y < config.wall_height() { 1.0 } else { 0.0 };
            let fill = touched * touched * TOUCHED_FILL * edge;
            let wall = strong(cover.wall);
            light = over(light, color(config.color).lerp(warning, hot), (wall + fill * (1.0 - wall)) * close);
            light = over(light, color(config.posts_color()).lerp(warning, hot), strong(cover.post) * close);
        }
        line.map_or(light, |(tint, cover)| over(light, tint, cover))
    }
}

/// Light as the bytes of a picture.
fn encoded(light: Vec3) -> [u8; 3] {
    light.to_array().map(|c| {
        let c = c.clamp(0.0, 1.0);
        let c = if c <= 0.003_130_8 { c * 12.92 } else { 1.055 * c.powf(1.0 / 2.4) - 0.055 };
        (c * 255.0).round() as u8
    })
}

#[cfg(test)]
mod tests {
    use super::super::{BoundaryPreset, OutsideWarning};
    use super::*;

    const SIZE: [usize; 2] = [240, 120];

    fn room(config: &BoundaryConfig) -> Vec<[u8; 3]> {
        Scene::room(config, 2.0).draw(config, SIZE)
    }

    /// The part of the pixels that anybody can see is different.
    fn apart(a: &[[u8; 3]], b: &[[u8; 3]]) -> f32 {
        let differ = a.iter().zip(b).filter(|(a, b)| a.iter().zip(*b).any(|(a, b)| a.abs_diff(*b) > 12)).count();
        differ as f32 / a.len() as f32
    }

    #[test]
    fn every_style_and_every_look_is_another_picture() {
        let color = BoundaryConfig::default().color;
        let styles = BoundaryStyle::ALL.map(|style| (style.label(), tile(style, color, SIZE), room(&BoundaryConfig { style, ..Default::default() })));
        for (i, (name, small, large)) in styles.iter().enumerate() {
            for (other, small_too, large_too) in &styles[i + 1..] {
                assert!(apart(small, small_too) > 0.04, "{name} and {other} look alike in small");
                assert!(apart(large, large_too) > 0.02, "{name} and {other} look alike");
            }
        }
        let looks = BoundaryPreset::ALL.map(|preset| room(&preset.applied_to(&BoundaryConfig::default())));
        for (i, look) in looks.iter().enumerate() {
            assert!(looks[i + 1..].iter().all(|other| apart(look, other) > 0.04), "{}", BoundaryPreset::ALL[i].label());
        }
    }

    #[test]
    fn every_setting_of_the_look_changes_the_picture() {
        let stock = BoundaryConfig::default();
        let before = room(&stock);
        let outside = OutsideWarning { color: HexColor([0, 0, 255]), ..stock.outside.clone() };
        for (what, config) in [
            ("fill", BoundaryConfig { fill: 0.4, ..stock.clone() }),
            ("top fade", BoundaryConfig { top_fade: 0.5, ..stock.clone() }),
            ("top line", BoundaryConfig { top_line: false, ..stock.clone() }),
            ("softness", BoundaryConfig { softness: 0.0, ..stock.clone() }),
            ("glow", BoundaryConfig { floor_glow: 1.0, ..stock.clone() }),
            ("floor outside", BoundaryConfig { outside_fill: 1.0, ..stock.clone() }),
            ("warning distance", BoundaryConfig { warning_distance: 0.0, ..stock.clone() }),
            ("warning colour", BoundaryConfig { outside, ..stock.clone() }),
            ("height", BoundaryConfig { height: 1.0, ..stock.clone() }),
            ("line width", BoundaryConfig { line_width: 0.03, ..stock.clone() }),
            ("reach", BoundaryConfig { reach: 3.0, ..stock.clone() }),
        ] {
            assert!(room(&config).iter().zip(&before).any(|(a, b)| a.iter().zip(b).any(|(a, b)| a.abs_diff(*b) > 8)), "{what} does nothing");
        }
    }
}
