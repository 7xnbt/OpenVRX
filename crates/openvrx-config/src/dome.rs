//! Surroundings that have a size.
//!
//! The picture around the user is one of all directions, and endlessly far
//! away: it turns with the head, but walking changes nothing about it.
//! Scaled, it is seen on a dome instead, a sphere around the place in the
//! middle of the play area from which it was taken.  The floor cuts off the
//! sphere's lower part, so the ground in the picture lies on the user's own
//! floor, and stays where it is when they walk.
//!
//! The headset draws that with `surroundings.hlsl` of the compositor, and the
//! app on the PC with the shaders of its 3D view.  [`Dome::direction`] is the
//! same for the processor, and tests of both compare what they draw with it:
//! whoever changes one has to change the others.

use std::ops::RangeInclusive;

use glam::Vec3;
use serde::{Deserialize, Serialize};

/// Allowed distance from the middle of the play area to the dome, metres.
pub const DOME_SIZE_RANGE: RangeInclusive<f32> = 3.0..=100.0;
/// Allowed height from which a picture was taken, metres.
pub const DOME_CAMERA_RANGE: RangeInclusive<f32> = 0.5..=3.0;
/// No eye is lower above the floor, also when the tracking is confused.
const LEAST_EYE_HEIGHT: f32 = 0.05;

/// Whether the picture around the user has a size, and which.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DomeConfig {
    /// It has one; off leaves it endlessly far away.
    pub enabled: bool,
    /// From the middle of the play area to the dome, in metres.
    pub size: f32,
    /// How high above its ground the picture was taken, in metres.
    pub camera_height: f32,
}

impl Default for DomeConfig {
    fn default() -> Self {
        // OpenVRX's own pictures are seen from this height.  In a much larger
        // dome the reflections on their water lie on the floor and lean over
        // when the user walks; in this one they stand.
        Self { enabled: false, size: 10.0, camera_height: 1.6 }
    }
}

impl DomeConfig {
    /// Check value ranges.
    pub fn validate(&self) -> Result<(), String> {
        for (name, value, range) in
            [("size of the surroundings", self.size, DOME_SIZE_RANGE), ("camera height of the surroundings", self.camera_height, DOME_CAMERA_RANGE)]
        {
            if !range.contains(&value) {
                return Err(format!("{name} {value} outside {range:?}"));
            }
        }
        Ok(())
    }

    /// The same with numbers that can be used.
    pub fn usable(self) -> Self {
        let within = |value: f32, range: RangeInclusive<f32>, stock: f32| {
            if value.is_finite() {
                value.clamp(*range.start(), *range.end())
            } else {
                stock
            }
        };
        let stock = Self::default();
        Self {
            enabled: self.enabled,
            size: within(self.size, DOME_SIZE_RANGE, stock.size),
            camera_height: within(self.camera_height, DOME_CAMERA_RANGE, stock.camera_height),
        }
    }

    /// The dome to draw the picture on, if it has a size.
    pub fn dome(self) -> Option<Dome> {
        let Self { enabled, size, camera_height } = self.usable();
        enabled.then_some(Dome { radius: size, camera_height })
    }

    /// Whether the user has changed one of the numbers.
    pub fn is_changed(&self) -> bool {
        *self != Self { enabled: self.enabled, ..Self::default() }
    }

    /// Take that back.  Whether the picture is scaled at all stays.
    pub fn reset(&mut self) {
        *self = Self { enabled: self.enabled, ..Self::default() };
    }
}

/// A sphere with the place the picture was taken from in its middle, that far
/// above the floor.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Dome {
    /// The sphere's radius in metres.
    pub radius: f32,
    /// Height of its middle above the floor, in metres.
    pub camera_height: f32,
}

impl Dome {
    /// Where in the picture an eye sees what is in front of it: the direction
    /// from the place the picture was taken.  `eye` is in the room's space,
    /// with the floor at y = 0 and the middle of the play area as its origin;
    /// `look` is a direction of length 1.
    ///
    /// Who looks down sees the floor, as far as the dome reaches, and
    /// everywhere else the far side of the dome.  From outside that is seen
    /// through the near one, and beside the dome the picture is endlessly far
    /// away.
    pub fn direction(&self, eye: Vec3, look: Vec3) -> Vec3 {
        let height = eye.y.max(LEAST_EYE_HEIGHT);
        let from = Vec3::new(eye.x, height - self.camera_height, eye.z);
        let along = from.dot(look);
        let inside = along * along - from.length_squared() + self.radius * self.radius;
        let half = inside.max(0.0).sqrt();
        let (near, far) = (-along - half, -along + half);
        if inside < 0.0 || far < 0.0 {
            return look;
        }
        let floor = height / (-look.y).max(1e-6);
        let on_floor = look.y < 0.0 && (near..=far).contains(&floor);
        (from + look * if on_floor { floor } else { far }).normalize()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{EnvironmentConfig, RuntimeConfig};

    const DOME: Dome = Dome { radius: 5.0, camera_height: 1.6 };
    /// Where the picture was taken.
    const CAMERA: Vec3 = Vec3::new(0.0, 1.6, 0.0);

    /// How a point of the room is seen from an eye.
    fn seen(eye: Vec3, point: Vec3) -> Vec3 {
        DOME.direction(eye, (point - eye).normalize())
    }

    #[track_caller]
    fn is(found: Vec3, expected: Vec3) {
        assert!((found - expected).length() < 1e-4, "found {found}, expected {expected}");
        assert!((found.length() - 1.0).abs() < 1e-5, "{found} isn't a direction");
    }

    #[test]
    fn from_where_the_picture_was_taken_nothing_changes() {
        for yaw in 0..24 {
            for pitch in -12..=12 {
                let (yaw, pitch) = (yaw as f32 * 0.2618, pitch as f32 * 0.1309);
                let look = Vec3::new(pitch.cos() * yaw.sin(), pitch.sin(), -pitch.cos() * yaw.cos());
                for radius in [3.0, 20.0, 100.0] {
                    is(Dome { radius, ..DOME }.direction(CAMERA, look), look);
                }
            }
        }
    }

    #[test]
    fn the_ground_of_the_picture_lies_on_the_floor() {
        // At the user's feet, wherever they stand: the floor is seen as the
        // camera saw it there.
        for (x, z) in [(0.0, 0.0), (1.0, -0.5), (-2.5, 2.0)] {
            is(DOME.direction(Vec3::new(x, 1.7, z), Vec3::NEG_Y), Vec3::new(x, -1.6, z).normalize());
        }
        // A point of the floor is the same part of the picture from all eyes.
        for point in [Vec3::new(0.8, 0.0, -1.2), Vec3::new(-3.0, 0.0, 3.0), Vec3::new(4.0, 0.0, 0.0)] {
            for eye in [CAMERA, Vec3::new(1.0, 1.7, 0.4), Vec3::new(-1.5, 0.3, -2.0), Vec3::new(0.0, 2.4, 3.0)] {
                is(seen(eye, point), (point - CAMERA).normalize());
            }
        }
    }

    #[test]
    fn a_point_of_the_dome_stays_where_it_is() {
        for direction in [Vec3::NEG_Z, Vec3::new(1.0, 1.0, 0.2), Vec3::Y, Vec3::new(-1.0, 0.1, 2.0), Vec3::new(0.5, -0.1, -1.0)] {
            let direction = direction.normalize();
            for eye in [CAMERA, Vec3::new(1.0, 1.7, 0.4), Vec3::new(-1.5, 0.3, -2.0)] {
                is(seen(eye, CAMERA + direction * DOME.radius), direction);
            }
        }
        // It has depth: to somebody who stepped a metre to the right, what is
        // straight ahead of the camera is to the left.
        let ahead = DOME.direction(Vec3::new(1.0, 1.6, 0.0), Vec3::NEG_Z);
        is(ahead, Vec3::new(1.0, 0.0, -24f32.sqrt()) / 5.0);
    }

    #[test]
    fn the_floor_and_the_dome_meet_without_a_step() {
        let rim = (DOME.radius * DOME.radius - 1.6 * 1.6).sqrt();
        for eye in [CAMERA, Vec3::new(1.0, 1.7, 0.4), Vec3::new(-1.5, 0.3, -2.0)] {
            for (x, z) in [(rim, 0.0), (0.0, -rim), (-rim * 0.6, rim * 0.8)] {
                let point = Vec3::new(x, 0.0, z);
                is(seen(eye, point), (point - CAMERA) / DOME.radius);
                let (below, above) = (seen(eye, point * 0.9999), seen(eye, point + Vec3::Y * 0.0005));
                assert!((below - above).length() < 1e-3, "from {eye}: {below} on the floor, {above} on the dome");
            }
        }
    }

    #[test]
    fn from_outside_the_far_side_is_seen_and_beside_the_dome_nothing_changes() {
        let outside = Vec3::new(9.0, 1.6, 0.0);
        is(DOME.direction(outside, Vec3::NEG_X), Vec3::NEG_X);
        // Down through the near side, onto the floor in the dome.
        is(seen(outside, Vec3::new(2.0, 0.0, 1.0)), Vec3::new(2.0, -1.6, 1.0).normalize());
        // Over it, past it, and away from it.
        for look in [Vec3::new(-0.5, 0.8, 0.0), Vec3::new(-0.2, 0.0, 1.0), Vec3::X, Vec3::new(1.0, -0.2, 0.0)] {
            let look = look.normalize();
            is(DOME.direction(outside, look), look);
        }
    }

    #[test]
    fn whoever_is_below_the_floor_is_just_above_it() {
        for look in [Vec3::NEG_Y, Vec3::NEG_Z, Vec3::new(0.3, -0.2, 0.5).normalize()] {
            let at = |height: f32| DOME.direction(Vec3::new(0.5, height, 0.5), look);
            is(at(-7.0), at(LEAST_EYE_HEIGHT));
            assert!(at(0.0).is_finite());
        }
    }

    #[test]
    fn the_larger_it_is_the_less_a_step_changes() {
        let look = Vec3::new(0.2, 0.3, -1.0).normalize();
        let turned = |radius: f32| Dome { radius, ..DOME }.direction(Vec3::new(1.0, 1.6, 0.0), look).angle_between(look);
        assert!(turned(3.0) > turned(10.0) && turned(10.0) > turned(100.0) && turned(100.0) > 0.005, "{} {}", turned(3.0), turned(100.0));
    }

    #[test]
    fn files_from_before_leave_the_picture_endlessly_far_away() {
        // A whole file as the version before wrote it.
        let mut old: toml::Table = toml::from_str(&toml::to_string_pretty(&RuntimeConfig::default()).unwrap()).unwrap();
        let environment = old.get_mut("environment").and_then(toml::Value::as_table_mut).expect("its table");
        assert!(environment.remove("dome").is_some(), "it is written");
        let config = crate::parse(&toml::to_string_pretty(&old).unwrap()).unwrap();
        assert_eq!(config, RuntimeConfig::default());
        assert_eq!((config.environment.dome, config.environment.dome.dome()), (DomeConfig::default(), None));
        // Only the switch, written by hand.
        let some: EnvironmentConfig = toml::from_str("[dome]\nenabled = true\n").unwrap();
        assert_eq!(some.dome, DomeConfig { enabled: true, ..DomeConfig::default() });
    }

    #[test]
    fn the_size_survives_the_file() {
        let mut config = RuntimeConfig::default();
        config.environment.dome = DomeConfig { enabled: true, size: 12.5, camera_height: 1.2 };
        config.validate().unwrap();
        let again = crate::parse(&toml::to_string_pretty(&config).unwrap()).unwrap();
        assert_eq!(again, config);
        assert_eq!(again.environment.dome.dome(), Some(Dome { radius: 12.5, camera_height: 1.2 }));
    }

    #[test]
    fn impossible_sizes_are_refused_and_harmless() {
        let stock = DomeConfig { enabled: true, ..DomeConfig::default() };
        assert!(stock.validate().is_ok() && DomeConfig::default().validate().is_ok());
        for (size, camera_height) in [(0.0, 1.6), (1000.0, 1.6), (f32::NAN, 1.6), (20.0, -1.0), (20.0, f32::INFINITY)] {
            let mut config = RuntimeConfig::default();
            config.environment.dome = DomeConfig { size, camera_height, ..stock };
            assert!(config.validate().is_err(), "{size} {camera_height}");
            let usable = config.environment.dome.usable();
            assert!(usable.enabled && usable.validate().is_ok(), "{usable:?}");
        }
        assert_eq!(DomeConfig { size: f32::NAN, camera_height: 9.0, ..stock }.dome(), Some(Dome { radius: stock.size, camera_height: 3.0 }));
    }

    #[test]
    fn the_numbers_are_reset_without_the_switch() {
        let mut dome = DomeConfig { enabled: true, size: 8.0, camera_height: 1.2 };
        assert!(dome.is_changed());
        dome.reset();
        assert_eq!(dome, DomeConfig { enabled: true, ..DomeConfig::default() });
        assert!(!dome.is_changed() && !DomeConfig::default().is_changed());
    }
}
