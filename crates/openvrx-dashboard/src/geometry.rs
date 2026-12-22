//! Flat and curved panels in space, and where a ray meets them.
//!
//! A panel's own coordinates have their origin in its middle: x to the
//! right, y up, and z towards whoever looks at it.  A curved panel is part of
//! a cylinder whose axis is in front of it, so its left and right edges come
//! towards the viewer while its middle stays where the panel is placed.  That
//! is what `curvature` means in OpenVR: the part of a full turn the panel
//! covers, so the radius is `width / (2 pi curvature)`.

use std::f32::consts::TAU;

use glam::{Vec2, Vec3};
use openvrx_ipc::shared::Placement;

/// Panels that bend less than this are flat: the numbers would only get
/// worse.
const FLAT: f32 = 1e-4;

/// A ray.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Ray {
    /// Where it starts.
    pub origin: Vec3,
    /// Where it goes; its length is 1.
    pub direction: Vec3,
}

impl Ray {
    /// The ray of something that points along its negative z axis, as
    /// controllers do.
    pub fn along(pose: &Placement) -> Self {
        Self { origin: pose.translation(), direction: pose.rotation() * Vec3::NEG_Z }
    }

    /// The point `distance` metres along it.
    pub fn at(&self, distance: f32) -> Vec3 {
        self.origin + self.direction * distance
    }
}

/// Where a ray meets a panel.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Hit {
    /// Place on the panel: (0, 0) is its upper left corner, (1, 1) the lower
    /// right one.
    pub uv: Vec2,
    /// Metres from the start of the ray.
    pub distance: f32,
}

/// A panel in space.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Surface {
    /// Its middle, and how it is turned.
    pub placement: Placement,
    /// Width (along the curve) and height in metres.
    pub size: Vec2,
    /// 0 flat, 1 a closed cylinder.
    pub curvature: f32,
}

impl Surface {
    /// The radius of the cylinder; `None` for a flat panel.
    pub fn radius(&self) -> Option<f32> {
        (self.curvature > FLAT).then(|| self.size.x / (TAU * self.curvature))
    }

    /// The curvature that gives a panel `width` metres wide this radius.
    pub fn curvature_for(width: f32, radius: f32) -> f32 {
        (width / (TAU * radius)).clamp(0.0, 1.0)
    }

    /// A place on the panel in its own coordinates, and the direction the
    /// panel faces there.
    fn local(&self, uv: Vec2) -> (Vec3, Vec3) {
        let y = (0.5 - uv.y) * self.size.y;
        match self.radius() {
            None => (Vec3::new((uv.x - 0.5) * self.size.x, y, 0.0), Vec3::Z),
            Some(radius) => {
                let (sin, cos) = ((uv.x - 0.5) * TAU * self.curvature).sin_cos();
                (Vec3::new(radius * sin, y, radius * (1.0 - cos)), Vec3::new(-sin, 0.0, cos))
            }
        }
    }

    /// A place on the panel in space.
    pub fn point(&self, uv: Vec2) -> Vec3 {
        self.placement.translation() + self.placement.rotation() * self.local(uv).0
    }

    /// The pose of something small that lies on the panel at `uv`, facing
    /// the way the panel does there.
    pub fn pose_at(&self, uv: Vec2) -> Placement {
        let (point, normal) = self.local(uv);
        let turn = glam::Quat::from_rotation_y(normal.x.atan2(normal.z));
        self.placement.then(&Placement::new(point, turn))
    }

    /// A part of this panel as a panel of its own, `lift` metres in front of
    /// it.  `min` and `max` are its corners on this panel.
    pub fn part(&self, min: Vec2, max: Vec2, lift: f32) -> Surface {
        let pose = self.pose_at((min + max) * 0.5);
        let width = (max.x - min.x) * self.size.x;
        // The same axis, so the radius shrinks by as much as it is lifted.
        let (curvature, width) = match self.radius() {
            Some(radius) if radius > lift => {
                let width = width * (radius - lift) / radius;
                (Self::curvature_for(width, radius - lift), width)
            }
            _ => (0.0, width),
        };
        Surface {
            placement: pose.then(&Placement::new(Vec3::Z * lift, glam::Quat::IDENTITY)),
            size: Vec2::new(width, (max.y - min.y) * self.size.y),
            curvature,
        }
    }

    /// Where `ray` meets the front of the panel.
    pub fn hit(&self, ray: &Ray) -> Option<Hit> {
        self.meet(ray).filter(|hit| hit.uv.cmpge(Vec2::ZERO).all() && hit.uv.cmple(Vec2::ONE).all())
    }

    /// Where `ray` would meet the front of the panel if the panel went on
    /// beyond its edges, as it does for somebody who drags something.
    pub fn meet(&self, ray: &Ray) -> Option<Hit> {
        let inverse = self.placement.inverse();
        let turn = inverse.rotation();
        let origin = inverse.translation() + turn * ray.origin;
        let direction = turn * ray.direction;
        let (distance, across) = match self.radius() {
            None => {
                // Only from the front, where it can be read.
                if direction.z > -1e-6 {
                    return None;
                }
                let distance = -origin.z / direction.z;
                (distance, (origin.x + direction.x * distance) / self.size.x)
            }
            Some(radius) => self.meet_cylinder(origin, direction, radius)?,
        };
        let down = 0.5 - (origin.y + direction.y * distance) / self.size.y;
        let uv = Vec2::new(across + 0.5, down);
        (uv.is_finite() && distance > 0.0).then_some(Hit { uv, distance })
    }

    /// The distance at which a ray meets the inside of the cylinder, and how
    /// far that is from the middle of the panel, in widths.
    fn meet_cylinder(&self, origin: Vec3, direction: Vec3, radius: f32) -> Option<(f32, f32)> {
        // The axis goes through (0, radius) in the plane of x and z.
        let (o, d) = (Vec2::new(origin.x, origin.z - radius), Vec2::new(direction.x, direction.z));
        let a = d.length_squared();
        let b = o.dot(d);
        let root = (b * b - a * (o.length_squared() - radius * radius)).sqrt();
        // Not a number when the ray passes the cylinder by.
        if a < 1e-9 || !root.is_finite() {
            return None;
        }
        // The second intersection is the one seen from inside.  From outside
        // it is the far wall, seen through the open part of the cylinder.
        let distance = (root - b) / a;
        let point = o + d * distance;
        (distance > 0.0).then(|| (distance, point.x.atan2(-point.y) / (TAU * self.curvature)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use glam::Quat;

    fn surface(curvature: f32) -> Surface {
        let placement = Placement::new(Vec3::new(0.3, 1.4, -1.2), Quat::from_rotation_y(0.4) * Quat::from_rotation_x(-0.3));
        Surface { placement, size: Vec2::new(1.2, 0.7), curvature }
    }

    #[test]
    fn a_ray_hits_the_place_it_is_aimed_at() {
        for curvature in [0.0, 0.05, 0.17, 0.28] {
            let panel = surface(curvature);
            for origin in [Vec3::new(0.0, 1.0, -0.2), Vec3::new(-0.3, 1.7, 0.0), Vec3::new(0.2, 1.2, -0.4)] {
                for uv in [(0.5, 0.5), (0.02, 0.03), (0.98, 0.9), (0.3, 0.97)] {
                    let uv = Vec2::from(uv);
                    let target = panel.point(uv);
                    let ray = Ray { origin, direction: (target - origin).normalize() };
                    let hit = panel.hit(&ray).unwrap_or_else(|| panic!("curvature {curvature}, {uv} from {origin}"));
                    assert!(hit.uv.abs_diff_eq(uv, 1e-3), "{} instead of {uv} at {curvature}", hit.uv);
                    assert!(ray.at(hit.distance).abs_diff_eq(target, 1e-3));
                }
            }
        }
    }

    #[test]
    fn a_ray_past_the_panel_or_from_behind_hits_nothing() {
        for curvature in [0.0, 0.17] {
            let panel = surface(curvature);
            let front = panel.placement.rotation() * Vec3::Z;
            let middle = panel.placement.translation();
            let away = Ray { origin: middle + front, direction: front };
            assert_eq!(panel.hit(&away), None, "pointing away");
            let behind = Ray { origin: middle - front, direction: front };
            assert_eq!(panel.hit(&behind), None, "from behind at {curvature}");
            let over = middle + panel.placement.rotation() * Vec3::new(0.0, 0.36, 0.0);
            let past = Ray { origin: middle + front, direction: (over - middle - front).normalize() };
            assert_eq!(panel.hit(&past), None, "over its edge");
            let beyond = panel.meet(&past).expect("where it would be");
            assert!(beyond.uv.y < 0.0 && beyond.uv.y > -0.1, "{}", beyond.uv);
        }
    }

    #[test]
    fn the_edges_of_a_curved_panel_come_towards_the_viewer() {
        let panel = Surface { placement: Placement::default(), size: Vec2::new(1.0, 0.5), curvature: 0.2 };
        assert!(panel.point(Vec2::splat(0.5)).abs_diff_eq(Vec3::ZERO, 1e-6), "the middle stays");
        let (left, right) = (panel.point(Vec2::new(0.0, 0.5)), panel.point(Vec2::new(1.0, 0.5)));
        assert!(left.z > 0.1 && (left.z - right.z).abs() < 1e-6 && left.x < 0.0 && right.x > 0.0);
        // The panel keeps its width: the arc is as long as it is wide.
        let steps: Vec<Vec3> = (0..=1000).map(|i| panel.point(Vec2::new(i as f32 / 1000.0, 0.5))).collect();
        let length: f32 = steps.windows(2).map(|w| w[0].distance(w[1])).sum();
        assert!((length - 1.0).abs() < 1e-3, "{length}");
        // A closed cylinder meets itself.
        let closed = Surface { curvature: 1.0, ..panel };
        assert!(closed.point(Vec2::new(0.0, 0.5)).abs_diff_eq(closed.point(Vec2::new(1.0, 0.5)), 1e-5));
    }

    #[test]
    fn a_part_of_a_panel_lies_on_it() {
        for curvature in [0.0, 0.17] {
            let panel = surface(curvature);
            let (min, max) = (Vec2::new(0.1, 0.2), Vec2::new(0.6, 0.9));
            let part = panel.part(min, max, 0.0);
            for uv in [Vec2::ZERO, Vec2::ONE, Vec2::new(0.3, 0.8)] {
                let there = panel.point(min + (max - min) * uv);
                assert!(part.point(uv).abs_diff_eq(there, 1e-4), "{uv} at {curvature}");
            }
            let lifted = panel.part(min, max, 0.02);
            let pose = panel.pose_at(min);
            let above = pose.translation() + pose.rotation() * Vec3::Z * 0.02;
            assert!(lifted.point(Vec2::ZERO).abs_diff_eq(above, 1e-4), "lifted at {curvature}");
        }
    }
}
