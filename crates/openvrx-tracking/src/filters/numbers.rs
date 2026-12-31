//! The numbers of a tracking filter, in the words of a player, and the ones
//! behind them.

use std::ops::RangeInclusive;

use serde::{Deserialize, Serialize};

use crate::quality::OutlierGate;
use crate::reported::{FilterParams, HoldSize, LowPass};

/// What each number may be.
pub const HOLD_MM_RANGE: RangeInclusive<f32> = 0.2..=10.0;
pub const HOLD_DEGREES_RANGE: RangeInclusive<f32> = 0.05..=3.0;
pub const BRIDGE_MS_RANGE: RangeInclusive<f32> = 0.0..=500.0;
pub const JUMP_RANGE: RangeInclusive<f32> = 0.05..=5.0;
pub const LOOKAHEAD_MS_RANGE: RangeInclusive<f32> = 0.0..=40.0;
pub const CUTOFF_RANGE: RangeInclusive<f32> = 0.05..=20.0;
pub const SPEED_RANGE: RangeInclusive<f32> = 0.0..=0.2;
pub const TURN_RANGE: RangeInclusive<f32> = 5.0..=180.0;
pub const PROCESS_NOISE_RANGE: RangeInclusive<f32> = 1e-4..=10.0;
pub const MEASUREMENT_NOISE_RANGE: RangeInclusive<f32> = 1e-8..=1e-2;
pub const OUTLIER_RANGE: RangeInclusive<f32> = 1.0..=50.0;

/// Longest gap between two poses after which they are still compared, in
/// seconds.
const MAX_AGE: f32 = 0.25;

/// The filter that takes the jitter out of positions.  Only one runs at a
/// time: one after the other would delay twice.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PositionFilter {
    /// The 1€ filter, as for rotation.
    #[default]
    LowPass,
    Kalman,
}

/// Everything a filter does.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct FilterNumbers {
    /// How much position jitter is smoothed, from 0 for not at all to 1.
    pub position: f32,
    /// The same for rotation.
    pub rotation: f32,
    /// A device at rest doesn't move at all until it has gone farther than
    /// `hold_mm` or turned more than `hold_degrees`.
    pub hold_still: bool,
    pub hold_mm: f32,
    pub hold_degrees: f32,
    /// For so long a device goes on when its tracking is lost, in
    /// milliseconds; 0 for not at all.
    pub bridge_ms: f32,
    /// Leave out poses farther than `jump_metres` from where the device was
    /// heading.
    pub ignore_jumps: bool,
    pub jump_metres: f32,
    /// Take shaking between 8 and 12 Hz out of slow movement.
    pub reduce_tremor: bool,
    /// Smooth more while the driver says that tracking is weak.
    pub steady_when_weak: bool,
    /// Predict movement so much farther ahead than applications ask, in
    /// milliseconds.
    pub lookahead_ms: f32,
    /// Use `raw` in place of what follows from the strengths.
    pub by_hand: bool,
    pub raw: RawNumbers,
}

/// The numbers of the filters themselves, for those who know them.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct RawNumbers {
    pub position_filter: PositionFilter,
    /// Cutoff of the 1€ filter at rest, Hz, and how much it rises per mm/s.
    pub position_cutoff: f32,
    pub position_speed: f32,
    /// The same for rotation, per mrad/s.
    pub rotation_cutoff: f32,
    pub rotation_speed: f32,
    /// Acceleration noise of the Kalman filter, m²/s³.
    pub process_noise: f32,
    /// Variance of one measured position, m².
    pub measurement_noise: f32,
    /// Poses turned farther than this from where the device was turning are
    /// left out, in degrees.
    pub max_turn_degrees: f32,
    /// Poses more standard deviations away than this are left out.
    pub outlier_threshold: f32,
}

impl Default for RawNumbers {
    /// What strengths of a half give.
    fn default() -> Self {
        let LowPass { cutoff, speed } = low_pass(0.5);
        Self {
            position_filter: PositionFilter::LowPass,
            position_cutoff: cutoff,
            position_speed: speed,
            rotation_cutoff: cutoff,
            rotation_speed: speed,
            process_noise: 0.05,
            measurement_noise: 1e-6,
            max_turn_degrees: 57.0,
            outlier_threshold: 9.0,
        }
    }
}

impl Default for FilterNumbers {
    fn default() -> Self {
        Self::nothing()
    }
}

/// The 1€ filter for a strength above zero.
fn low_pass(strength: f32) -> LowPass {
    let strength = strength.clamp(0.0, 1.0);
    LowPass { cutoff: 8.0 * 0.05f32.powf(strength), speed: 0.03 * 0.3f32.powf(strength) }
}

impl FilterNumbers {
    /// A filter that does nothing, with good sizes for whatever is turned on.
    pub fn nothing() -> Self {
        Self {
            position: 0.0,
            rotation: 0.0,
            hold_still: false,
            hold_mm: 1.0,
            hold_degrees: 0.15,
            bridge_ms: 0.0,
            ignore_jumps: false,
            jump_metres: 0.5,
            reduce_tremor: false,
            steady_when_weak: false,
            lookahead_ms: 0.0,
            by_hand: false,
            raw: RawNumbers::default(),
        }
    }

    /// Whether any of it changes a pose.
    pub fn does_something(&self) -> bool {
        let smooths = self.position > 0.0 || self.rotation > 0.0 || self.by_hand;
        smooths || self.hold_still || self.bridge_ms > 0.0 || self.ignore_jumps || self.reduce_tremor || self.lookahead_ms > 0.0
    }

    /// Start setting the raw numbers by hand, from what the strengths give.
    pub fn take_over_by_hand(&mut self) {
        let (position, rotation) = (low_pass(self.position), low_pass(self.rotation));
        (self.raw.position_cutoff, self.raw.position_speed) = (position.cutoff, position.speed);
        (self.raw.rotation_cutoff, self.raw.rotation_speed) = (rotation.cutoff, rotation.speed);
        self.by_hand = true;
    }

    /// This, but in nothing more than `limit`.
    pub(super) fn at_most(&self, limit: &Self) -> Self {
        // Numbers set by hand can't be compared with a strength.
        let strength = |own: f32, most: f32| if self.by_hand { most } else { own.min(most) };
        Self {
            position: strength(self.position, limit.position),
            rotation: strength(self.rotation, limit.rotation),
            ignore_jumps: self.ignore_jumps && limit.ignore_jumps,
            jump_metres: self.jump_metres.max(limit.jump_metres),
            bridge_ms: self.bridge_ms.min(limit.bridge_ms),
            ..Self::nothing()
        }
    }

    /// Explain what is wrong, if something is.
    pub(super) fn validate(&self) -> Result<(), String> {
        let raw = &self.raw;
        let within = |name: &str, value: f32, range: RangeInclusive<f32>| {
            if range.contains(&value) {
                Ok(())
            } else {
                Err(format!("{name} {value} outside {}..{}", range.start(), range.end()))
            }
        };
        within("position strength", self.position, 0.0..=1.0)?;
        within("rotation strength", self.rotation, 0.0..=1.0)?;
        within("hold still distance", self.hold_mm, 0.0..=100.0)?;
        within("hold still angle", self.hold_degrees, 0.0..=45.0)?;
        within("bridged time", self.bridge_ms, BRIDGE_MS_RANGE)?;
        within("largest jump", self.jump_metres, 0.01..=1000.0)?;
        within("extra prediction", self.lookahead_ms, 0.0..=100.0)?;
        within("position cutoff", raw.position_cutoff, 0.0..=1e6)?;
        within("position speed coefficient", raw.position_speed, 0.0..=1.0)?;
        within("rotation cutoff", raw.rotation_cutoff, 0.0..=1e6)?;
        within("rotation speed coefficient", raw.rotation_speed, 0.0..=1.0)?;
        within("process noise", raw.process_noise, 0.0..=1e6)?;
        within("measurement noise", raw.measurement_noise, 1e-9..=1e6)?;
        within("largest turn", raw.max_turn_degrees, 0.0..=360.0)?;
        within("outlier threshold", raw.outlier_threshold, 0.0..=1e6)
    }

    /// What the filter reckons with.
    pub fn params(&self) -> FilterParams {
        let raw = &self.raw;
        let of_strength = |strength: f32| (strength > 0.0).then(|| low_pass(strength));
        let kalman = self.by_hand && raw.position_filter == PositionFilter::Kalman;
        let (position, rotation) = if self.by_hand {
            let position = LowPass { cutoff: raw.position_cutoff, speed: raw.position_speed };
            ((!kalman).then_some(position), (raw.rotation_cutoff > 0.0).then_some(LowPass { cutoff: raw.rotation_cutoff, speed: raw.rotation_speed }))
        } else {
            (of_strength(self.position), of_strength(self.rotation))
        };
        let anything = 1e9;
        let turn = if self.by_hand { raw.max_turn_degrees } else { RawNumbers::default().max_turn_degrees };
        FilterParams {
            position,
            rotation,
            kalman,
            process_noise: if self.by_hand { raw.process_noise } else { RawNumbers::default().process_noise },
            measurement_noise: if self.by_hand { raw.measurement_noise } else { RawNumbers::default().measurement_noise },
            gate: OutlierGate {
                max_position_delta: if self.ignore_jumps { self.jump_metres } else { anything },
                max_rotation_delta: if self.ignore_jumps { turn.to_radians() } else { anything },
                // How far the noise of a driver goes nobody knows beforehand:
                // only for those who set it.
                max_mahalanobis: if self.ignore_jumps && self.by_hand { raw.outlier_threshold } else { anything },
                max_age: MAX_AGE,
            },
            hold: self.hold_still.then(|| HoldSize { metres: self.hold_mm / 1000.0, radians: self.hold_degrees.to_radians() }),
            bridge_secs: self.bridge_ms / 1000.0,
            reduce_tremor: self.reduce_tremor,
            steady_when_weak: self.steady_when_weak,
            lookahead_secs: self.lookahead_ms / 1000.0,
        }
    }
}
