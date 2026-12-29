//! Which movements the pairs have seen.
//!
//! Turning about one axis only leaves the place of the mount along that axis
//! unknown, and a tilt of one room against the other hides in it.  So the head
//! has to turn, look up and down, and tilt.  This is what the user is told;
//! whether it was enough is for [`solve`](super::solve) to say.

use std::f64::consts::{PI, TAU};

use glam::{DQuat, EulerRot};

/// A movement of the head that a calibration needs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Movement {
    /// Turning left and right.
    Turn,
    /// Looking up and down.
    LookUpAndDown,
    /// Tilting towards the shoulders.
    Tilt,
}

impl Movement {
    /// All of them, in the order in which they are asked for.
    pub const ALL: [Self; 3] = [Self::Turn, Self::LookUpAndDown, Self::Tilt];

    /// How far the head has to go from one end to the other, in degrees.
    pub const fn needed_degrees(self) -> f64 {
        match self {
            Self::Turn => 50.0,
            Self::LookUpAndDown => 20.0,
            Self::Tilt => 10.0,
        }
    }
}

/// Looking this far up or down, turning and tilting can't be told apart.
const NEARLY_VERTICAL: f64 = 70.0 / 180.0 * PI;

/// How far the head has gone each way.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Coverage {
    /// The turn so far, counted on beyond a full circle.
    turned: Option<f64>,
    turn: Span,
    pitch: Span,
    tilt: Span,
}

/// The least and the most of an angle.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
struct Span(Option<(f64, f64)>);

impl Span {
    fn add(&mut self, angle: f64) {
        let (least, most) = self.0.unwrap_or((angle, angle));
        self.0 = Some((least.min(angle), most.max(angle)));
    }

    fn degrees(&self) -> f64 {
        self.0.map_or(0.0, |(least, most)| (most - least).to_degrees())
    }
}

impl Coverage {
    /// Take in which way the headset looks.
    pub fn add(&mut self, headset: DQuat) {
        let (yaw, pitch, roll) = headset.to_euler(EulerRot::YXZ);
        if !(yaw.is_finite() && pitch.is_finite() && roll.is_finite()) {
            return;
        }
        self.pitch.add(pitch);
        if pitch.abs() > NEARLY_VERTICAL {
            return;
        }
        let before = self.turned.unwrap_or(yaw);
        let turned = before + (yaw - before + PI).rem_euclid(TAU) - PI;
        self.turned = Some(turned);
        self.turn.add(turned);
        self.tilt.add(roll);
    }

    /// How far the head has gone from one end to the other, in degrees.
    pub fn degrees(&self, movement: Movement) -> f64 {
        match movement {
            Movement::Turn => self.turn,
            Movement::LookUpAndDown => self.pitch,
            Movement::Tilt => self.tilt,
        }
        .degrees()
    }

    /// How much of what is needed there is, from 0 to 1.
    pub fn share(&self) -> f64 {
        let done = |movement: Movement| (self.degrees(movement) / movement.needed_degrees()).min(1.0);
        Movement::ALL.into_iter().map(done).sum::<f64>() / Movement::ALL.len() as f64
    }

    /// The movements that haven't gone far enough yet.
    pub fn missing(&self) -> Vec<Movement> {
        Movement::ALL.into_iter().filter(|movement| self.degrees(*movement) < movement.needed_degrees()).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::super::testing::turned;
    use super::*;

    fn look(coverage: &mut Coverage, yaw: f64, pitch: f64, roll: f64) {
        coverage.add(turned(yaw, pitch, roll));
    }

    #[test]
    fn each_movement_counts_by_itself() {
        let mut coverage = Coverage::default();
        assert_eq!((coverage.missing(), coverage.share()), (Movement::ALL.to_vec(), 0.0));
        look(&mut coverage, 0.0, 0.0, 0.0);
        look(&mut coverage, 35.0, 0.0, 0.0);
        look(&mut coverage, -30.0, 0.0, 0.0);
        assert_eq!(coverage.missing(), [Movement::LookUpAndDown, Movement::Tilt]);
        look(&mut coverage, 0.0, 20.0, 0.0);
        look(&mut coverage, 0.0, -15.0, 0.0);
        assert_eq!(coverage.missing(), [Movement::Tilt]);
        look(&mut coverage, 0.0, 0.0, 12.0);
        look(&mut coverage, 0.0, 0.0, -10.0);
        assert!(coverage.missing().is_empty() && coverage.share() == 1.0);
    }

    #[test]
    fn looking_backwards_is_no_full_turn() {
        let mut coverage = Coverage::default();
        look(&mut coverage, 178.0, 0.0, 0.0);
        look(&mut coverage, -178.0, 0.0, 0.0);
        assert!((coverage.degrees(Movement::Turn) - 4.0).abs() < 1e-6, "{coverage:?}");
    }

    #[test]
    fn looking_straight_up_is_no_turn_and_no_tilt() {
        let mut coverage = Coverage::default();
        look(&mut coverage, 0.0, 0.0, 0.0);
        look(&mut coverage, 150.0, 88.0, 40.0);
        assert_eq!(coverage.missing(), [Movement::Turn, Movement::Tilt]);
    }
}
