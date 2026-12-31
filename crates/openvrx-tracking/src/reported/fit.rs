//! Whether the velocity a driver reports fits what its poses do.
//!
//! The filter carries a device along by that velocity.  A driver whose
//! velocity is wrong, for instance along other axes, would push the device
//! away from where it is; without the velocity it is only a little late.

use glam::Vec3;

/// Time over which the way claimed is compared with the way gone, seconds.
const BLOCK: f32 = 0.1;
/// Blocks in a row that don't fit until the velocity isn't used any more, and
/// that fit until it is again.
const DISTRUST: u32 = 3;
const TRUST: u32 = 20;

/// Compares a velocity with the movement it belongs to.
#[derive(Debug, Clone)]
pub(super) struct Fit {
    /// Ways shorter than this say nothing.
    least: f32,
    claimed: Vec3,
    gone: Vec3,
    time: f32,
    bad: u32,
    good: u32,
    trusted: bool,
}

impl Fit {
    pub fn new(least: f32) -> Self {
        Self { least, claimed: Vec3::ZERO, gone: Vec3::ZERO, time: 0.0, bad: 0, good: 0, trusted: true }
    }

    pub fn trusted(&self) -> bool {
        self.trusted
    }

    /// The device moved by `gone` in `dt` seconds, and its velocities say
    /// `claimed`.  Returns `true` when that changed whether they are trusted.
    pub fn observe(&mut self, claimed: Vec3, gone: Vec3, dt: f32) -> bool {
        self.claimed += claimed;
        self.gone += gone;
        self.time += dt;
        if self.time < BLOCK {
            return false;
        }
        let longest = self.claimed.length().max(self.gone.length());
        let off = self.claimed.distance(self.gone);
        self.interrupt();
        if longest < self.least {
            return false;
        }
        if off > longest * 0.5 {
            (self.bad, self.good) = (self.bad + 1, 0);
        } else {
            (self.bad, self.good) = (0, self.good + 1);
        }
        let trusted = if self.trusted { self.bad < DISTRUST } else { self.good >= TRUST };
        std::mem::replace(&mut self.trusted, trusted) != trusted
    }

    /// The poses don't go on from the last ones.
    pub fn interrupt(&mut self) {
        (self.claimed, self.gone, self.time) = (Vec3::ZERO, Vec3::ZERO, 0.0);
    }
}
