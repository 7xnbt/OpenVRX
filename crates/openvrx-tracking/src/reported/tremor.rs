//! "Reduce tremor": takes the shaking of a hand, 8 to 12 times a second, out
//! of slow movement.
//!
//! A filter that lets only that band through finds the shaking, which is then
//! taken away.  Such a filter also takes a little of every other movement,
//! which would be a delay; so no more than a tremor can be is ever taken, and
//! nothing at all once the device moves at the speed of a real gesture.

use glam::{Quat, Vec3};
use openvrx_core::pose::Pose;

use super::seam::turn;
use crate::one_euro::alpha;

/// Middle of the band, rad/s.
const MIDDLE: f32 = std::f32::consts::TAU * 9.8;
/// Its width, as a part of its middle.
const WIDTH: f32 = 1.0;
/// Cutoff of the movement that isn't shaking, Hz.
const MOVEMENT_CUTOFF: f32 = 2.0;
/// Cutoff of everything that isn't noise, Hz.
const NOISE_CUTOFF: f32 = 20.0;
/// The largest tremor, metres and radians.  What is much larger is something
/// else and is left alone.
const MOST: f32 = 0.003;
const MOST_TURN: f32 = 0.015;
/// From the first speed on less is taken, from the second nothing, m/s and
/// rad/s.
const SPEEDS: (f32, f32) = (0.05, 0.25);
const TURN_SPEEDS: (f32, f32) = (0.2, 1.0);
/// How long a movement still counts after it, seconds: one that turns around
/// is slow for a moment.
const REMEMBERED: f32 = 0.4;
/// After a longer gap than this it starts over, seconds.
const LONGEST_STEP: f32 = 0.1;

/// The band-pass filter for one kind of movement.
#[derive(Debug, Clone, Default)]
struct Band {
    /// The shaking, and how fast it changes.
    value: Vec3,
    rate: Vec3,
    /// The movement without shaking.
    movement: Vec3,
    /// The movement with it, but without noise.
    quick: Vec3,
    /// How fast that was lately.
    speed: f32,
}

impl Band {
    /// The device moved by `step` in `dt` seconds.  Returns how much of the
    /// shaking is to be taken away, from 0 to 1.
    fn next(&mut self, step: Vec3, dt: f32, most: f32, speeds: (f32, f32)) -> f32 {
        let velocity = step / dt;
        self.movement += (velocity - self.movement) * alpha(MOVEMENT_CUTOFF, dt);
        self.quick += (velocity - self.quick) * alpha(NOISE_CUTOFF, dt);
        // y'' + w y' + m² y = w v, solved exactly for an even velocity.
        let (middle, damping) = (MIDDLE, MIDDLE * WIDTH * 0.5);
        let settled = velocity * (2.0 * damping / (middle * middle));
        let ringing = (middle * middle - damping * damping).sqrt();
        let (sine, cosine) = (ringing * dt).sin_cos();
        let faded = (-damping * dt).exp();
        let off = self.value - settled;
        let swing = (self.rate + off * damping) / ringing;
        let next = (off * cosine + swing * sine) * faded;
        self.rate = -next * damping + (swing * cosine - off * sine) * (ringing * faded);
        self.value = settled + next;
        self.speed = self.movement.length().max(self.speed * (-dt / REMEMBERED).exp());
        let slow = 1.0 - ((self.speed - speeds.0) / (speeds.1 - speeds.0)).clamp(0.0, 1.0);
        // A hand that sets off is known at once: no tremor is that fast.
        let small = |size: f32| (2.0 - size).clamp(0.0, 1.0);
        slow * small(self.value.length() / most) * small(self.quick.length() / (MIDDLE * most))
    }
}

/// See the module.
#[derive(Debug, Clone, Default)]
pub(super) struct Tremor {
    last: Option<(Vec3, Quat)>,
    position: Band,
    rotation: Band,
}

impl Tremor {
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    pub fn apply(&mut self, pose: &mut Pose, dt: f32) {
        let here = (pose.position, pose.orientation);
        let Some(last) = self.last.replace(here) else { return };
        if dt > LONGEST_STEP {
            (self.position, self.rotation) = Default::default();
            return;
        }
        // Two poses for the same moment.
        let dt = dt.max(1e-4);
        // A hand on its way somewhere doesn't tremble in how it turns either.
        let moving = self.position.next(here.0 - last.0, dt, MOST, SPEEDS);
        let part = self.rotation.next(turn(last.1, here.1), dt, MOST_TURN, TURN_SPEEDS).min(moving);
        pose.position -= self.position.value * part;
        pose.orientation = (Quat::from_scaled_axis(self.rotation.value * -part) * pose.orientation).normalize();
        // Drivers without velocities say exactly zero, and still do.
        if pose.linear_velocity != Vec3::ZERO {
            pose.linear_velocity -= self.position.rate * part;
        }
        if pose.angular_velocity != Vec3::ZERO {
            pose.angular_velocity -= self.rotation.rate * part;
        }
    }
}
