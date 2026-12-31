//! Measures what the filter does: every pose of the driver is compared with
//! the one that was published for it.
//!
//! Jitter can only be told from movement while the device is nearly still,
//! and a delay only while it moves, so each is measured when it can be and
//! kept until the next time.

use glam::{DVec3, Quat, Vec3};
use openvrx_core::device::{FilterEffect, JitterChange};
use openvrx_core::pose::Pose;
use openvrx_core::time::Timestamp;

use super::seam::turn;
use crate::one_euro::alpha;

/// Jitter is measured over this time, seconds, with so many poses at least.
const BLOCK: f64 = 0.3;
const LEAST_POSES: f64 = 10.0;
/// A device that moves more isn't still: m/s and metres RMS, rad/s and
/// radians RMS.
const STILL: (f64, f64) = (0.08, 0.01);
const STILL_TURN: (f64, f64) = (0.4, 0.05);
/// Speeds from which a delay can be measured, m/s and rad/s.
const MOVING: f32 = 0.3;
const TURNING: f32 = 1.0;
/// Time over which it is averaged, and time it takes at least, seconds.
const DELAY_AVERAGE: f32 = 0.5;
const DELAY_LEAST: f32 = 0.15;
/// Cutoff for the velocity where the driver reports none, Hz.
const VELOCITY_CUTOFF: f32 = 10.0;

/// A straight line through points in time, by least squares.
#[derive(Debug, Clone, Copy, Default)]
struct Line {
    n: f64,
    t: f64,
    tt: f64,
    x: DVec3,
    tx: DVec3,
    xx: f64,
}

impl Line {
    fn add(&mut self, t: f64, x: Vec3) {
        let x = x.as_dvec3();
        self.n += 1.0;
        self.t += t;
        self.tt += t * t;
        self.x += x;
        self.tx += x * t;
        self.xx += x.length_squared();
    }

    /// How steep it is, and how far the points are from it, RMS.
    fn fit(&self) -> (f64, f64) {
        let spread = self.tt - self.t * self.t / self.n;
        let together = self.tx - self.x * (self.t / self.n);
        let slope = together / spread.max(1e-12);
        let left = self.xx - self.x.length_squared() / self.n - together.dot(slope);
        (slope.length(), (left.max(0.0) / self.n).sqrt())
    }
}

/// The poses since a moment, as the driver had them and as they were
/// published.
#[derive(Debug, Clone, Copy)]
struct Block {
    since: Timestamp,
    origin: (Vec3, Quat),
    positions: [Line; 2],
    rotations: [Line; 2],
}

/// How far something trails behind a movement, as a time.
#[derive(Debug, Clone, Copy, Default)]
struct Delay {
    behind: f32,
    moved: f32,
    time: f32,
}

impl Delay {
    /// It is `off` away from where it should be, which moves at `velocity`.
    fn add(&mut self, off: Vec3, velocity: Vec3, dt: f32) {
        let kept = (-dt / DELAY_AVERAGE).exp();
        self.behind = self.behind * kept + off.dot(velocity) * dt;
        self.moved = self.moved * kept + velocity.length_squared() * dt;
        self.time += dt;
    }

    fn ms(&self) -> Option<f32> {
        (self.time >= DELAY_LEAST && self.moved > 0.0).then(|| self.behind / self.moved * 1000.0)
    }
}

/// See the module.
#[derive(Debug, Clone, Default)]
pub(super) struct Effect {
    block: Option<Block>,
    jitter: Option<JitterChange>,
    still: bool,
    position: Delay,
    rotation: Delay,
    /// The last pose of the driver, and the velocities found from its poses.
    last: Option<Pose>,
    velocity: Vec3,
    spin: Vec3,
}

impl Effect {
    /// `before` came from the driver and `after` is published for it.
    /// `settled` is false while a change of the settings still fades out,
    /// which is no delay.
    pub fn observe(&mut self, before: &Pose, after: &Pose, settled: bool) {
        self.jitter(before, after);
        let Some(last) = self.last.replace(*before) else { return };
        let dt = before.timestamp.diff_secs(last.timestamp) as f32;
        if !(1e-5..0.1).contains(&dt) {
            return;
        }
        let part = alpha(VELOCITY_CUTOFF, dt);
        self.velocity += ((before.position - last.position) / dt - self.velocity) * part;
        self.spin += (turn(last.orientation, before.orientation) / dt - self.spin) * part;
        if !settled {
            return;
        }
        let measured = |driver: Vec3, found: Vec3| if driver == Vec3::ZERO { found } else { driver };
        let velocity = measured(before.linear_velocity, self.velocity);
        if velocity.length() > MOVING {
            self.position.add(before.position - after.position, velocity, dt);
        }
        let spin = measured(before.angular_velocity, self.spin);
        if spin.length() > TURNING {
            self.rotation.add(turn(after.orientation, before.orientation), spin, dt);
        }
    }

    fn jitter(&mut self, before: &Pose, after: &Pose) {
        let block = self.block.get_or_insert_with(|| Block {
            since: before.timestamp,
            origin: (before.position, before.orientation),
            positions: Default::default(),
            rotations: Default::default(),
        });
        let t = before.timestamp.diff_secs(block.since);
        for (n, pose) in [before, after].into_iter().enumerate() {
            block.positions[n].add(t, pose.position - block.origin.0);
            block.rotations[n].add(t, turn(block.origin.1, pose.orientation));
        }
        if t < BLOCK {
            return;
        }
        let Some(block) = self.block.take().filter(|block| block.positions[0].n >= LEAST_POSES) else { return };
        let ([position, after], [rotation, rotation_after]) = (block.positions.map(|line| line.fit()), block.rotations.map(|line| line.fit()));
        let within = |(speed, off): (f64, f64), most: (f64, f64)| speed < most.0 && off < most.1;
        self.still = within(position, STILL) && within(rotation, STILL_TURN);
        if !self.still {
            return;
        }
        let new = JitterChange {
            position_before_mm: position.1 as f32 * 1000.0,
            position_after_mm: after.1 as f32 * 1000.0,
            rotation_before_deg: rotation.1.to_degrees() as f32,
            rotation_after_deg: rotation_after.1.to_degrees() as f32,
        };
        let mix = |old: f32, new: f32| old + (new - old) * 0.4;
        self.jitter = Some(self.jitter.map_or(new, |old| JitterChange {
            position_before_mm: mix(old.position_before_mm, new.position_before_mm),
            position_after_mm: mix(old.position_after_mm, new.position_after_mm),
            rotation_before_deg: mix(old.rotation_before_deg, new.rotation_before_deg),
            rotation_after_deg: mix(old.rotation_after_deg, new.rotation_after_deg),
        }));
    }

    /// The poses don't go on from the last ones.
    pub fn interrupt(&mut self) {
        (self.block, self.last, self.still) = (None, None, false);
        (self.velocity, self.spin) = (Vec3::ZERO, Vec3::ZERO);
    }

    /// The settings changed: what was measured was another filter.
    pub fn forget(&mut self) {
        *self = Self { last: self.last, velocity: self.velocity, spin: self.spin, ..Self::default() };
    }

    /// What was measured so far.
    pub fn info(&self) -> FilterEffect {
        FilterEffect {
            jitter: self.jitter,
            position_delay_ms: self.position.ms(),
            rotation_delay_ms: self.rotation.ms(),
            still: self.still,
            ..FilterEffect::default()
        }
    }
}
