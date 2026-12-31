//! How [`TrackingConfig`] is read, also from files written before every
//! device could have filters of its own.
//!
//! Until then one switch, `driver_devices`, sent every device of a driver
//! through one set of filters, whose numbers were shared with OpenVRX's own
//! tracking.  They become the user's own numbers for all devices, and for the
//! headset too, which was filtered the same.  The old names are never written
//! again.

use serde::Deserialize;

use super::{FilterConfig, FilterKind, FilterNumbers, FilterSettings, PositionFilter, RawNumbers};
use crate::kalman::MotionModel;
use crate::pipeline::{SmoothingConfig, TrackingConfig};
use crate::prediction::PredictionConfig;
use crate::quality::OutlierGate;

/// [`TrackingConfig`] as a file has it.
#[derive(Deserialize)]
#[serde(default)]
pub(crate) struct Stored {
    motion_model: MotionModel,
    process_spectral_density: f32,
    measurement_variance: f32,
    smoothing: SmoothingConfig,
    prediction: PredictionConfig,
    gate: OutlierGate,
    history_capacity: usize,
    use_imu_fusion: bool,
    filters: Option<FilterConfig>,
    /// The old switch, and the extra prediction that went with it.
    driver_devices: bool,
    driver_lookahead_secs: f32,
}

impl Default for Stored {
    fn default() -> Self {
        let TrackingConfig { motion_model, process_spectral_density, measurement_variance, smoothing, prediction, gate, history_capacity, use_imu_fusion, .. } =
            TrackingConfig::default();
        Self {
            motion_model,
            process_spectral_density,
            measurement_variance,
            smoothing,
            prediction,
            gate,
            history_capacity,
            use_imu_fusion,
            filters: None,
            driver_devices: false,
            driver_lookahead_secs: 0.0,
        }
    }
}

impl Stored {
    /// The filters of a file that has only the old switch.
    fn old_filters(&self) -> FilterConfig {
        if !self.driver_devices {
            return FilterConfig::default();
        }
        let SmoothingConfig { enabled, min_cutoff, beta } = self.smoothing;
        let numbers = FilterNumbers {
            ignore_jumps: true,
            jump_metres: self.gate.max_position_delta,
            lookahead_ms: self.driver_lookahead_secs * 1000.0,
            by_hand: true,
            raw: RawNumbers {
                // Smoothing came after the Kalman filter; now one does it.
                position_filter: if enabled { PositionFilter::LowPass } else { PositionFilter::Kalman },
                position_cutoff: min_cutoff,
                position_speed: beta,
                // Without smoothing, rotation was left as it was.
                rotation_cutoff: if enabled { min_cutoff } else { 0.0 },
                rotation_speed: beta,
                process_noise: self.process_spectral_density,
                measurement_noise: self.measurement_variance,
                max_turn_degrees: self.gate.max_rotation_delta.to_degrees(),
                outlier_threshold: self.gate.max_mahalanobis,
            },
            ..FilterNumbers::nothing()
        };
        let settings = FilterSettings::custom(numbers);
        let mut filters = FilterConfig::all(settings);
        filters.set_kind(FilterKind::Headset, Some(settings));
        filters
    }
}

impl From<Stored> for TrackingConfig {
    fn from(stored: Stored) -> Self {
        let old = stored.old_filters();
        Self {
            filters: stored.filters.unwrap_or(old),
            motion_model: stored.motion_model,
            process_spectral_density: stored.process_spectral_density,
            measurement_variance: stored.measurement_variance,
            smoothing: stored.smoothing,
            prediction: stored.prediction,
            gate: stored.gate,
            history_capacity: stored.history_capacity,
            use_imu_fusion: stored.use_imu_fusion,
        }
    }
}
