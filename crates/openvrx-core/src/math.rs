//! Small math helpers shared by the tracking, room-setup and compositor crates.
//!
//! The heavy lifting (vectors, quaternions, matrices) comes from `glam`; this
//! module adds the numerically careful blend functions that matter for latency
//! sensitive work: slerp for orientations, exponential smoothing with a
//! correct time constant, and utilities for projecting 3D points onto the 2D
//! chaperone polygon used for the play area.

use glam::{Quat, Vec2, Vec3};

/// Spherical linear interpolation between two unit quaternions.
#[inline]
pub fn slerp(a: Quat, b: Quat, t: f32) -> Quat {
    a.slerp(b, t.clamp(0.0, 1.0))
}

/// Frame-rate independent exponential smoothing.
///
/// `half_life` is the time in seconds for the smoothed value to close half of
/// the remaining distance to the target, which is far more intuitive to tune
/// than a raw `alpha` when frame pacing varies.
#[inline]
pub fn exponential_smoothing_alpha(half_life_secs: f32, dt_secs: f32) -> f32 {
    if half_life_secs <= 0.0 {
        return 1.0;
    }
    let dt = dt_secs.max(0.0);
    1.0 - 0.5f32.powf(dt / half_life_secs)
}

/// Exponential smoothing step.  When `half_life <= 0` the target wins outright.
#[inline]
pub fn smooth_towards(current: f32, target: f32, half_life_secs: f32, dt_secs: f32) -> f32 {
    let alpha = exponential_smoothing_alpha(half_life_secs, dt_secs);
    current + (target - current) * alpha
}

/// Exponential smoothing step for [`Vec3`].
#[inline]
pub fn smooth_towards_vec3(current: Vec3, target: Vec3, half_life_secs: f32, dt_secs: f32) -> Vec3 {
    let alpha = exponential_smoothing_alpha(half_life_secs, dt_secs);
    current.lerp(target, alpha)
}

/// Exponential smoothing step for [`Quat`] along the shortest arc.
#[inline]
pub fn smooth_towards_quat(current: Quat, target: Quat, half_life_secs: f32, dt_secs: f32) -> Quat {
    let mut a = current;
    if a.dot(target) < 0.0 {
        a = -a;
    }
    let alpha = exponential_smoothing_alpha(half_life_secs, dt_secs);
    slerp(a, target, alpha)
}

/// Clamp a value to `[min, max]`, tolerating reversed bounds.
#[inline]
pub fn clamp(v: f32, min: f32, max: f32) -> f32 {
    v.max(min).min(max)
}

/// Linear clamp of a vector component-wise.
#[inline]
pub fn clamp_vec3(v: Vec3, max_length: f32) -> Vec3 {
    if v.length_squared() > max_length * max_length && v.length_squared() > 0.0 {
        v.normalize() * max_length
    } else {
        v
    }
}

/// Unsigned distance from `point` to the segment `a..=b`.
pub fn point_segment_distance(point: Vec2, a: Vec2, b: Vec2) -> f32 {
    let ab = b - a;
    let len2 = ab.length_squared();
    if len2 <= f32::EPSILON {
        return (point - a).length();
    }
    let t = ((point - a).dot(ab) / len2).clamp(0.0, 1.0);
    (point - (a + ab * t)).length()
}

/// Even-odd containment test; used for the chaperone polygon (any simple polygon).
pub fn point_in_polygon_even_odd(point: Vec2, polygon: &[Vec2]) -> bool {
    let mut inside = false;
    let n = polygon.len();
    for i in 0..n {
        let a = polygon[i];
        let b = polygon[(i + 1) % n];
        if (a.y > point.y) != (b.y > point.y) {
            let x = a.x + (point.y - a.y) * (b.x - a.x) / (b.y - a.y);
            if point.x < x {
                inside = !inside;
            }
        }
    }
    inside
}

/// Signed distance from `point` to the boundary of polygon `polygon` (wound
/// either way).  Negative means inside, positive means outside.  Points exactly
/// on the boundary return 0.0 and count as inside for [`point_in_polygon`].
pub fn signed_distance_to_polygon(point: Vec2, polygon: &[Vec2]) -> f32 {
    if polygon.len() < 3 {
        return f32::INFINITY;
    }
    let inside = point_in_polygon_even_odd(point, polygon);
    let mut nearest = f32::INFINITY;
    for edge in polygon
        .windows(2)
        .chain(std::iter::once([polygon[polygon.len() - 1], polygon[0]].as_slice()))
    {
        nearest = nearest.min(point_segment_distance(point, edge[0], edge[1]));
    }
    if inside {
        -nearest
    } else {
        nearest
    }
}

/// True when `point` lies inside (or on) the polygon.
pub fn point_in_polygon(point: Vec2, polygon: &[Vec2]) -> bool {
    signed_distance_to_polygon(point, polygon) <= 0.0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn smoothing_converges_with_expected_half_life() {
        let dt = 1.0 / 60.0;
        let alpha = exponential_smoothing_alpha(0.25, dt);
        assert!((alpha - 0.0449).abs() < 0.001);
        let mut v = 0.0;
        for _ in 0..300 {
            v = smooth_towards(v, 1.0, 0.25, dt);
        }
        assert!((v - 1.0).abs() < 0.001);
    }

    #[test]
    fn zero_half_life_snaps_to_target() {
        assert_eq!(smooth_towards(0.0, 3.0, 0.0, 1.0 / 90.0), 3.0);
    }

    #[test]
    fn polygon_distance_and_containment() {
        let square = vec![
            Vec2::new(0.0, 0.0),
            Vec2::new(1.0, 0.0),
            Vec2::new(1.0, 1.0),
            Vec2::new(0.0, 1.0),
        ];
        assert!(point_in_polygon(Vec2::new(0.5, 0.5), &square));
        assert!(!point_in_polygon(Vec2::new(1.5, 0.5), &square));
        assert!((signed_distance_to_polygon(Vec2::new(1.25, 0.5), &square) - 0.25).abs() < 1e-5);
        assert!(point_in_polygon(Vec2::new(0.0, 0.0), &square));
        assert!((signed_distance_to_polygon(Vec2::new(0.0, 0.0), &square)).abs() < 1e-6);
    }

    #[test]
    fn clamp_vec3_shortens_only_magnitude_directions() {
        let v = Vec3::new(3.0, 4.0, 0.0);
        let c = clamp_vec3(v, 2.5);
        assert!((c.length() - 2.5).abs() < 1e-4);
        assert_eq!(clamp_vec3(Vec3::new(1.0, 0.0, 0.0), 2.5).length(), 1.0);
    }
}