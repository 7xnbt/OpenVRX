//! Takes the jump out of a change: when tracking comes back, or the user
//! changes the settings, the filter answers something else from one pose to
//! the next.  The difference is added to what follows, less and less of it.

use glam::{Quat, Vec3};
use openvrx_core::pose::Pose;
use openvrx_core::time::Timestamp;

/// How long it takes until nothing of the difference is left, seconds.
pub(super) const FADE: f32 = 0.2;

#[derive(Debug, Clone, Copy)]
struct Offset {
    position: Vec3,
    /// Along the axis, radians.
    rotation: Vec3,
    since: Timestamp,
}

/// See the module.
#[derive(Debug, Clone, Default)]
pub(super) struct Seam(Option<Offset>);

impl Seam {
    /// `was` is where the device would be now had nothing changed, `is` what
    /// the filter says now.
    pub fn begin(&mut self, was: &Pose, is: &Pose) {
        self.0 = Some(Offset {
            position: was.position - is.position,
            rotation: turn(is.orientation, was.orientation),
            since: is.timestamp,
        });
    }

    /// Whether something of a difference is left.
    pub fn fading(&self) -> bool {
        self.0.is_some()
    }

    pub fn end(&mut self) {
        self.0 = None;
    }

    pub fn apply(&mut self, pose: &mut Pose) {
        let Some(offset) = self.0 else { return };
        let part = pose.timestamp.diff_secs(offset.since).max(0.0) as f32 / FADE;
        if part >= 1.0 {
            self.0 = None;
            return;
        }
        // Starts and ends softly.
        let left = 1.0 - part * part * (3.0 - 2.0 * part);
        pose.position += offset.position * left;
        pose.orientation = (Quat::from_scaled_axis(offset.rotation * left) * pose.orientation).normalize();
    }
}

/// The turn from one orientation to another, the short way round, along its
/// axis in radians.
pub(super) fn turn(from: Quat, to: Quat) -> Vec3 {
    let turn = to * from.inverse();
    let turn = if turn.w < 0.0 { -turn } else { turn };
    // For small angles; `to_scaled_axis` loses them in f32, where the cosine
    // of half the angle is 1.
    let sine = Vec3::new(turn.x, turn.y, turn.z);
    let length = sine.length();
    if length < 1e-3 {
        return sine * 2.0;
    }
    sine * (2.0 * length.atan2(turn.w) / length)
}
