//! A made-up head, and two systems that watch it, for the tests of this module.

use glam::{DQuat, DVec3, EulerRot};
use openvrx_core::time::Timestamp;

use super::track::{latest, Track};
use super::{Observed, Pair, Rigid};

/// Turn, look up and tilt, in degrees.
pub fn turned(yaw: f64, pitch: f64, roll: f64) -> DQuat {
    DQuat::from_euler(EulerRot::YXZ, yaw.to_radians(), pitch.to_radians(), roll.to_radians())
}

/// Numbers that look random and are the same in every run (xorshift).
#[derive(Debug, Clone)]
pub struct Random(u64);

impl Random {
    pub fn new(seed: u64) -> Self {
        Self((seed + 1).wrapping_mul(0x9E37_79B9_7F4A_7C15))
    }

    /// Even between -1 and 1.
    pub fn even(&mut self) -> f64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 11) as f64 / (1u64 << 52) as f64 - 1.0
    }

    /// Around 0 with a deviation of 1, as noise is.
    pub fn normal(&mut self) -> f64 {
        // The sum of twelve even numbers has a deviation of 2.
        (0..12).map(|_| self.even()).sum::<f64>() / 2.0
    }

    pub fn even_vector(&mut self) -> DVec3 {
        DVec3::new(self.even(), self.even(), self.even())
    }

    pub fn normal_vector(&mut self) -> DVec3 {
        DVec3::new(self.normal(), self.normal(), self.normal())
    }
}

/// A head that looks around, seen by both systems.
#[derive(Debug, Clone)]
pub struct Watched {
    /// What takes the base stations' room to the headset's at the start.
    pub space: Rigid,
    pub mount: Rigid,
    /// How far it turns, looks up and tilts to each side, in degrees.
    pub swing: [f64; 3],
    /// How far the headset's room wanders about, in metres and degrees.
    pub wander: [f64; 2],
    /// How far the device moves by itself, as one in the hand does, in metres.
    pub loose: f64,
    /// How much later the device's poses say they are, in seconds.
    pub delay: f64,
    /// Noise of the lighthouse device, for each axis.
    pub noise_mm: f64,
    pub noise_degrees: f64,
    pub random: Random,
}

impl Watched {
    /// A tracker on the back of a headset, in a room that is turned by 137°
    /// and not quite level.
    pub fn new(seed: u64) -> Self {
        Self {
            space: Rigid::new(turned(137.0, 0.8, -1.1), DVec3::new(1.42, -0.31, -2.07)),
            mount: Rigid::new(turned(180.0, -20.0, 3.0), DVec3::new(0.01, 0.06, 0.12)),
            swing: [50.0, 25.0, 12.0],
            wander: [0.0, 0.0],
            loose: 0.0,
            delay: 0.0,
            noise_mm: 0.0,
            noise_degrees: 0.0,
            random: Random::new(seed),
        }
    }

    /// As real ones are: noise, a headset that drifts, clocks that differ.
    pub fn real(seed: u64) -> Self {
        Self { wander: [0.025, 0.8], delay: 0.022, noise_mm: 1.5, noise_degrees: 0.15, ..Self::new(seed) }
    }

    /// The headset where it really is, in its room as that was at the start.
    pub fn head(&self, t: f64) -> Rigid {
        let [yaw, pitch, roll] = self.swing;
        let rotation = turned(yaw * (0.9 * t).sin(), pitch * (1.3 * t + 0.4).sin(), roll * (0.7 * t + 1.0).sin());
        // It turns about the neck, on a body that moves too.
        let neck = DVec3::new(0.3 * (0.31 * t).sin(), 1.5 + 0.05 * (1.1 * t).sin(), 0.25 * (0.23 * t).cos());
        Rigid::new(rotation, neck + rotation * DVec3::new(0.0, 0.1, -0.12))
    }

    /// Where the headset's room has gone since the start.
    pub fn wandered(&self, t: f64) -> Rigid {
        let [metres, degrees] = self.wander;
        let way = DVec3::new((0.21 * t).sin(), 0.3 * (0.33 * t).sin(), (0.17 * t).cos() - 1.0) * metres;
        Rigid::new(turned(degrees * (0.19 * t).sin(), 0.0, 0.0), way)
    }

    /// What a device that isn't fixed does.
    fn by_itself(&self, t: f64) -> Rigid {
        let way = DVec3::new((1.7 * t).sin(), (2.3 * t + 1.0).sin(), (1.1 * t).cos()) * self.loose;
        let turn = 200.0 * self.loose;
        Rigid::new(turned(turn * (1.9 * t).sin(), turn * (1.4 * t + 2.0).sin(), turn * (2.6 * t).cos()), way)
    }

    /// What the two say about a moment.
    pub fn see(&mut self, t: f64) -> [Observed; 2] {
        let seen = |place: Rigid, t: f64| Observed { place, velocity: DVec3::ZERO, spin: DVec3::ZERO, at: Timestamp::from_ns((t * 1e9) as u64) };
        let mut device = self.space.inverse() * self.head(t) * self.by_itself(t) * self.mount.inverse();
        device.translation += self.random.normal_vector() * self.noise_mm / 1000.0;
        device.rotation *= DQuat::from_scaled_axis(self.random.normal_vector() * self.noise_degrees.to_radians());
        [seen(self.wandered(t) * self.head(t), t), seen(device, t + self.delay)]
    }

    /// The pairs from one moment to another, every `every` seconds.
    pub fn pairs(&mut self, from: f64, to: f64, every: f64) -> Vec<Pair> {
        let (mut headset, mut device) = (Track::default(), Track::default());
        let (mut pairs, mut next) = (Vec::new(), from);
        for step in 0..((to - from) / 0.005) as u64 {
            let t = from + step as f64 * 0.005;
            let [its, theirs] = self.see(t);
            if step % 2 == 0 {
                headset.see(&its);
            }
            device.see(&theirs);
            if t >= next {
                if let Some(pair) = latest(&headset, &device, 0.0) {
                    pairs.push(pair);
                    next = t + every;
                }
            }
        }
        pairs
    }
}
