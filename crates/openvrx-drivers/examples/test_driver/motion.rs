//! Devices that move with a head that looks around.
//!
//! Two drivers that a test runs know nothing of each other, but have the same
//! clock.  So the head's movement is a function of the time, and what each
//! driver sees of it is `before * head * after`: `before` is the driver's own
//! space, `after` where the device sits on the head.

use std::time::{SystemTime, UNIX_EPOCH};

use glam::{DQuat, DVec3, EulerRot};

use crate::sdk::Pose;

/// A rotation followed by a shift.
type Place = (DQuat, DVec3);

/// How a device moves.
#[derive(Debug, Clone, Copy)]
pub enum Motion {
    /// `head`, with `before` and `after`.
    Head(Place, Place),
    /// It stays at a place.
    Still(Place),
    /// The driver doesn't see it.
    Lost,
    /// It is lost, but the driver repeats the pose from this moment.
    Stuck(Place, Place, f64),
}

impl Motion {
    /// `head` or `stuck` with two places, `still` with one, or `lost`.  A
    /// place is x, y, z and a rotation x, y, z, w.
    pub fn by_words(words: &str) -> Option<Self> {
        let (kind, rest) = words.split_once(' ').unwrap_or((words, ""));
        let numbers: Vec<f64> = rest.split_whitespace().map(str::parse).collect::<Result<_, _>>().ok()?;
        let place = |at: usize| {
            let n = numbers.get(at * 7..at * 7 + 7)?;
            Some((DQuat::from_xyzw(n[3], n[4], n[5], n[6]).normalize(), DVec3::new(n[0], n[1], n[2])))
        };
        Some(match kind {
            "head" => Self::Head(place(0)?, place(1)?),
            "stuck" => Self::Stuck(place(0)?, place(1)?, now()),
            "still" => Self::Still(place(0)?),
            "lost" => Self::Lost,
            _ => return None,
        })
    }

    /// The pose at this moment, with everything else as in `still`.
    pub fn pose(&self, still: Pose) -> Pose {
        match *self {
            Self::Still(place) => at(place, still),
            Self::Lost => Pose { result: 201, valid: false, ..still },
            Self::Stuck(before, after, when) => at(then(then(before, head(when)), after), still),
            Self::Head(before, after) => {
                const STEP: f64 = 0.001;
                let now = now();
                let [earlier, here, later] = [now - STEP, now, now + STEP].map(|time| then(then(before, head(time)), after));
                Pose {
                    velocity: ((later.1 - earlier.1) / (2.0 * STEP)).to_array(),
                    angular_velocity: ((later.0 * earlier.0.conjugate()).to_scaled_axis() / (2.0 * STEP)).to_array(),
                    ..at(here, still)
                }
            }
        }
    }
}

fn at((rotation, place): Place, still: Pose) -> Pose {
    Pose { position: place.to_array(), rotation: [rotation.w, rotation.x, rotation.y, rotation.z], ..still }
}

fn then(outer: Place, inner: Place) -> Place {
    (outer.0 * inner.0, outer.0 * inner.1 + outer.1)
}

/// Seconds, the same in every driver.
fn now() -> f64 {
    let time = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
    // Smaller numbers keep more places.
    (time.as_secs() % 86_400) as f64 + f64::from(time.subsec_nanos()) * 1e-9
}

fn head(time: f64) -> Place {
    let [yaw, pitch, roll] = [(50.0, 1.9), (25.0, 2.6), (14.0, 3.3)].map(|(most, speed): (f64, f64)| (most * (speed * time).sin()).to_radians());
    let place = DVec3::new(0.2 * (1.1 * time).sin(), 1.6 + 0.05 * (1.7 * time).sin(), 0.2 * (1.3 * time).cos());
    (DQuat::from_euler(EulerRot::YXZ, yaw, pitch, roll), place)
}
