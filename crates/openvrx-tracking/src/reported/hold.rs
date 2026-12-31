//! "Hold still": a device at rest doesn't move at all.
//!
//! The device is on a short string: what is published stays where it is until
//! the device is farther away than the string is long, and is then drawn
//! along.  The string is only there at rest.  As soon as the device moves on
//! it gets shorter until it is gone, so that nothing jumps and nothing trails
//! behind.

use glam::{Quat, Vec3};
use openvrx_core::pose::Pose;

use super::seam::turn;

/// How long a device has to stay within its sizes to be at rest, seconds.
const REST: f32 = 0.35;
/// How long the string takes to grow, and to go.
const GROW: f32 = 0.15;
const GO: f32 = 0.08;
/// A device that is faster than this isn't at rest, m/s and rad/s.
const FAST: f32 = 0.2;
const FAST_TURN: f32 = 1.0;

/// How far a device at rest may go without being moved.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HoldSize {
    pub metres: f32,
    pub radians: f32,
}

/// See the module.
#[derive(Debug, Clone, Default)]
pub(super) struct Hold {
    /// What was published last.
    anchor: Option<(Vec3, Quat)>,
    /// Where the device was when it last moved on.
    rest: (Vec3, Quat),
    /// How long it has been there.
    quiet: f32,
    /// Length of the string, from 0 to 1.
    length: f32,
}

impl Hold {
    /// The device is held.
    pub fn holding(&self) -> bool {
        self.length > 0.5
    }

    pub fn reset(&mut self) {
        *self = Self::default();
    }

    pub fn apply(&mut self, pose: &mut Pose, size: HoldSize, dt: f32) {
        let here = (pose.position, pose.orientation);
        let Some(anchor) = self.anchor else {
            (self.anchor, self.rest) = (Some(here), here);
            return;
        };
        let size = HoldSize { metres: size.metres.max(1e-6), radians: size.radians.max(1e-6) };
        let left = here.0.distance(self.rest.0) > size.metres || turn(self.rest.1, here.1).length() > size.radians;
        let (speed, spin) = (pose.linear_velocity.length() / FAST, pose.angular_velocity.length() / FAST_TURN);
        if left || speed > 1.0 || spin > 1.0 {
            (self.rest, self.quiet) = (here, 0.0);
        } else {
            self.quiet += dt;
        }
        let grows = self.quiet >= REST;
        self.length = (self.length + if grows { dt / GROW } else { -dt / GO }).clamp(0.0, 1.0);
        if self.length == 0.0 {
            self.anchor = Some(here);
            return;
        }
        let pulled = |off: Vec3, most: f32| {
            let far = off.length();
            if far > most {
                off * ((far - most) / far)
            } else {
                Vec3::ZERO
            }
        };
        let position = anchor.0 + pulled(here.0 - anchor.0, size.metres * self.length);
        let orientation = Quat::from_scaled_axis(pulled(turn(anchor.1, here.1), size.radians * self.length)) * anchor.1;
        // Applications predict with the velocity, which would shake a held
        // device with what is left of it.  One that is thrown has all of it.
        let kept = (1.0 - self.length).max(((speed.max(spin) - 1.0) * 2.0).clamp(0.0, 1.0));
        pose.linear_velocity *= kept;
        pose.angular_velocity *= kept;
        (pose.position, pose.orientation) = (position, orientation.normalize());
        self.anchor = Some((pose.position, pose.orientation));
    }
}
