//! The shape of an overlay: where a place on it is in the room, and where a
//! ray hits it.
//!
//! The compositor draws them in the same shape (`Shape::Panel` there): a
//! rectangle that is tilted around its horizontal middle first, and whose
//! left and right edge then come towards the viewer.  That makes it a part
//! of a cylinder, or of a cone if it is tilted.

use std::f64::consts::TAU;

use glam::{DVec2, DVec3, Quat, Vec3};
use openvrx_client::space::Space;
use openvrx_ipc::session::{OverlayAnchor, OverlayState};
use openvrx_ipc::shared::{Placement, DEVICE_CONNECTED};

use crate::program::Program;

/// An overlay in some coordinates.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Surface {
    /// Its middle.  The picture faces +z.
    pub placement: Placement,
    /// Width along the surface, and height.
    pub size: [f32; 2],
    /// One divided by the radius it is bent to, 0 for a flat one.
    pub bend: f32,
    /// How far it is tilted before that, in radians.
    pub tilt: f32,
}

/// A place on an overlay that a ray hits.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Hit {
    /// The place.
    pub point: Vec3,
    /// Where the picture faces there.
    pub normal: Vec3,
    /// 0 to 1 from the lower left corner.
    pub uv: [f32; 2],
    /// Distance from the beginning of the ray.
    pub distance: f32,
}

impl Surface {
    /// The overlay as the program sees it, at this moment.  `aspect` is its
    /// height relative to its width.  `None` when it is on a device that
    /// isn't there.
    pub fn of(program: &Program, state: &OverlayState, aspect: f32, space: Space) -> Option<Self> {
        let room = program.link().block().room.load();
        let (base, transform) = match state.anchor {
            OverlayAnchor::Room { transform, seated } => (if seated { room.seated } else { room.standing }, transform),
            OverlayAnchor::Device { index, transform } => {
                let pose = program.link().device_pose(index);
                (pose.has(DEVICE_CONNECTED).then(|| pose.predict(openvrx_core::time::shared_now_ns()))?, transform)
            }
        };
        let tracking = program.tracking();
        let real = base.then(&Placement::from_rows(&transform));
        // The compositor draws an overlay larger when its matrix says so.
        let length = |column: usize| Vec3::new(transform[0][column], transform[1][column], transform[2][column]).length();
        let width = state.width_m * tracking.scale();
        let surface = Self {
            placement: tracking.to_app(space, &real),
            size: [width * length(0), width * aspect * length(1)],
            bend: 0.0,
            tilt: state.pre_curve_pitch,
        }
        .bent(state.curvature);
        surface.is_usable().then_some(surface)
    }

    /// The same one, bent so far that it is this part of a cylinder.
    pub fn bent(mut self, curvature: f32) -> Self {
        self.bend = curvature.clamp(0.0, 1.0) * TAU as f32 / self.size[0];
        self
    }

    fn is_usable(&self) -> bool {
        self.placement.is_finite() && self.size.iter().all(|side| side.is_finite() && *side > 0.0) && self.bend.is_finite()
    }

    /// The place `uv`, 0 to 1 from the lower left corner, with +z where the
    /// picture faces there.
    pub fn at(&self, [u, v]: [f32; 2]) -> Placement {
        let (along, up) = ((u - 0.5) * self.size[0], (v - 0.5) * self.size[1]);
        let tilted = Vec3::new(0.0, up * self.tilt.cos(), up * self.tilt.sin());
        let angle = along * self.bend;
        let position = if self.bend > 0.0 {
            let radius = 1.0 / self.bend;
            let away = radius - tilted.z;
            Vec3::new(away * angle.sin(), tilted.y, radius - away * angle.cos())
        } else {
            Vec3::new(along, tilted.y, tilted.z)
        };
        let facing = Quat::from_rotation_y(-angle) * Quat::from_rotation_x(self.tilt);
        self.placement.then(&Placement::new(position, facing))
    }

    /// Where a ray hits the side with the picture.
    pub fn hit(&self, source: Vec3, direction: Vec3) -> Option<Hit> {
        let inside = self.placement.inverse();
        let from = inside.then(&Placement::new(source, Quat::IDENTITY)).translation().as_dvec3();
        let towards = (inside.rotation() * direction).as_dvec3().try_normalize()?;
        let (sin, cos) = f64::from(self.tilt).sin_cos();
        let [width, height] = self.size.map(f64::from);
        // Whether a distance is one at which the picture is seen: place
        // along the surface, place up, and where it faces.
        let seen = |distance: f64, along: f64, up: f64, normal: DVec3| {
            let hits = distance > 0.0 && along.abs() <= width / 2.0 && up.abs() <= height / 2.0 && normal.dot(towards) < 0.0;
            hits.then(|| {
                let point = (from + towards * distance).as_vec3();
                Hit {
                    point: self.placement.then(&Placement::new(point, Quat::IDENTITY)).translation(),
                    normal: self.placement.rotation() * normal.as_vec3(),
                    uv: [(along / width + 0.5) as f32, (up / height + 0.5) as f32],
                    distance: distance as f32,
                }
            })
        };
        if self.bend <= 0.0 {
            let normal = DVec3::new(0.0, -sin, cos);
            let distance = -from.dot(normal) / towards.dot(normal);
            let at = from + towards * distance;
            return distance.is_finite().then(|| seen(distance, at.x, at.y * cos + at.z * sin, normal)).flatten();
        }
        let radius = 1.0 / f64::from(self.bend);
        // A disc has no height of its own; nearly one is good enough.
        let cos = if cos.abs() < 1e-4 { 1e-4 } else { cos };
        let slope = sin / cos;
        // On a cone, the distance from the axis is `radius - y * slope`.
        let (o, d) = (DVec2::new(from.x, from.z - radius), DVec2::new(towards.x, towards.z));
        let (edge, change) = (radius - from.y * slope, -towards.y * slope);
        let a = d.length_squared() - change * change;
        let b = 2.0 * (o.dot(d) - edge * change);
        let c = o.length_squared() - edge * edge;
        for distance in roots(a, b, c) {
            let at = from + towards * distance;
            if edge + change * distance <= 0.0 {
                continue;
            }
            let angle = at.x.atan2(radius - at.z);
            let normal = DVec3::new(-angle.sin() * cos, -sin, angle.cos() * cos);
            if let Some(hit) = seen(distance, angle * radius, at.y / cos, normal) {
                return Some(hit);
            }
        }
        None
    }
}

/// Where `a x^2 + b x + c` is 0, the smaller one first.
fn roots(a: f64, b: f64, c: f64) -> Vec<f64> {
    if a.abs() < 1e-12 {
        return if b.abs() < 1e-12 { Vec::new() } else { vec![-c / b] };
    }
    let inner = b * b - 4.0 * a * c;
    if inner < 0.0 {
        return Vec::new();
    }
    let half = -0.5 * (b + inner.sqrt().copysign(b));
    let mut roots = vec![half / a];
    if half != 0.0 {
        roots.push(c / half);
    }
    roots.sort_by(f64::total_cmp);
    roots
}

#[cfg(test)]
mod tests {
    use super::*;

    fn surface(curvature: f32, tilt: f32) -> Surface {
        let placement = Placement::new(Vec3::new(0.5, 1.5, -2.0), Quat::from_rotation_y(0.3));
        Surface { placement, size: [2.0, 1.0], bend: 0.0, tilt }.bent(curvature)
    }

    #[test]
    fn a_ray_at_a_flat_overlay() {
        let flat = Surface { placement: Placement::new(Vec3::new(0.5, 1.5, -2.0), Quat::IDENTITY), ..surface(0.0, 0.0) };
        let hit = flat.hit(Vec3::new(0.5, 1.5, 0.0), Vec3::NEG_Z * 3.0).unwrap();
        assert_eq!((hit.uv, hit.distance, hit.normal), ([0.5, 0.5], 2.0, Vec3::Z));
        assert_eq!(hit.point, Vec3::new(0.5, 1.5, -2.0));
        let hit = flat.hit(Vec3::new(1.0, 1.75, 0.0), Vec3::NEG_Z).unwrap();
        assert_eq!(hit.uv, [0.75, 0.75], "to the right and up");
        assert_eq!(flat.hit(Vec3::new(5.0, 1.5, 0.0), Vec3::NEG_Z), None, "beside it");
        assert_eq!(flat.hit(Vec3::new(0.5, 1.5, 0.0), Vec3::Z), None, "the other way");
        assert_eq!(flat.hit(Vec3::new(0.5, 1.5, -4.0), Vec3::Z), None, "from behind");
        assert_eq!(flat.hit(Vec3::new(0.5, 1.5, 0.0), Vec3::ZERO), None, "no direction at all");
        assert_eq!(flat.hit(Vec3::new(0.5, 1.5, 0.0), Vec3::X), None, "along it");
    }

    #[test]
    fn every_place_is_hit_where_it_is() {
        for (curvature, tilt) in [(0.0, 0.0), (0.0, 0.4), (0.1, 0.0), (0.25, 0.0), (0.25, 0.3), (0.25, -0.3), (0.5, 0.1)] {
            let surface = surface(curvature, tilt);
            for uv in [[0.5, 0.5], [0.01, 0.02], [0.99, 0.98], [0.2, 0.9], [0.8, 0.1]] {
                let place = surface.at(uv);
                let outwards = place.rotation() * Vec3::Z;
                let source = place.translation() + outwards * 0.05;
                let hit = surface.hit(source, -outwards).unwrap_or_else(|| panic!("{curvature} {tilt} {uv:?}"));
                assert!((hit.uv[0] - uv[0]).abs() < 1e-3 && (hit.uv[1] - uv[1]).abs() < 1e-3, "{curvature} {tilt} {uv:?}: {hit:?}");
                assert!(hit.normal.distance(outwards) < 1e-3, "{curvature} {tilt} {uv:?}: {hit:?} {outwards}");
                assert!((hit.distance - 0.05).abs() < 1e-3, "{hit:?}");
                assert!(hit.point.distance(place.translation()) < 1e-3);
            }
        }
    }

    #[test]
    fn the_edges_of_a_curved_overlay_come_towards_the_viewer() {
        let half = Surface { placement: Placement::default(), ..surface(0.5, 0.0) };
        // Half of a cylinder around a point before it: both edges are beside
        // that point.
        let radius = 2.0 / std::f32::consts::PI;
        let (left, right) = (half.at([0.0, 0.5]).translation(), half.at([1.0, 0.5]).translation());
        assert!(left.distance(Vec3::new(-radius, 0.0, radius)) < 1e-4, "{left}");
        assert!(right.distance(Vec3::new(radius, 0.0, radius)) < 1e-4, "{right}");
        // From the middle of the cylinder every way leads to it.
        let hit = half.hit(Vec3::new(0.0, 0.0, radius), Vec3::new(-1.0, 0.0, -1.0)).unwrap();
        assert!((hit.uv[0] - 0.25).abs() < 1e-4 && (hit.distance - radius).abs() < 1e-4, "{hit:?}");
    }
}
