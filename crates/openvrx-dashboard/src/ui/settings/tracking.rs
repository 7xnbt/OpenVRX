//! The tracker on the headset, and how the poses of the headset, the
//! controllers and the trackers are filtered, as on the app's Tracking page.
//! Shown only with the app's advanced settings on.

use egui::Ui;
use openvrx_tracking::TrackingConfig;

use super::{configure, group, metres, Span, Weight};
use crate::state::{Action, State};

/// A number set on a slider of its logarithm, for what spans many powers
/// of ten.
fn power_of_ten(value: f32) -> f32 {
    10f32.powf(value)
}

/// The same the other way round; nothing below the slider for zero.
fn exponent(value: f32) -> f32 {
    if value > 0.0 {
        value.log10()
    } else {
        f32::NEG_INFINITY
    }
}

pub(super) fn tracking(ui: &mut Ui, state: &State, act: &mut Vec<Action>) {
    super::headset_tracker::headset_tracker(ui, state, act);
    let tracking = &state.config.tracking;
    group(ui, "Filtering", |ui, rows| {
        let detail = "Off, your devices are used exactly as their drivers report them";
        switch!(ui, rows, state, act, "tracking-drivers", "Filter tracking", detail, tracking.driver_devices);
        if !tracking.driver_devices {
            return;
        }
        let detail = "Less jitter at rest, still quick in motion";
        switch!(ui, rows, state, act, "tracking-smoothing", "Smoothing", detail, tracking.smoothing.enabled);
        if tracking.smoothing.enabled {
            let cutoff = Span::new(0.05, 5.0, 0.05);
            let detail = "Lower is smoother at rest";
            number!(ui, rows, state, act, "tracking-cutoff", "Minimum cutoff", detail, tracking.smoothing.min_cutoff, cutoff, |v| format!("{v:.2} Hz"));
            let beta = Span::new(0.0, 0.2, 0.001);
            let detail = "Higher reacts faster to motion";
            number!(ui, rows, state, act, "tracking-beta", "Speed coefficient", detail, tracking.smoothing.beta, beta, |v| format!("{v:.3}"));
        }
        let ahead = tracking.driver_lookahead_secs * 1000.0;
        let detail = "Farther ahead than games ask for. More hides delay, but overshoots";
        if let Some(value) = rows.slider(ui, "tracking-prediction", "Extra prediction", detail, ahead, Span::new(0.0, 40.0, 0.5), &format!("{ahead:.1} ms")) {
            act.push(configure("tracking-prediction", value / 1000.0, |c, v| c.tracking.driver_lookahead_secs = v));
        }
    });
    if !tracking.driver_devices {
        return;
    }
    group(ui, "Advanced", |ui, rows| {
        let noise = tracking.process_spectral_density;
        let detail = "How much the filter expects motion to change";
        if let Some(value) = rows.slider(ui, "tracking-process", "Process noise", detail, exponent(noise), Span::new(-4.0, 1.0, 0.1), &format!("{noise:.1e}")) {
            act.push(configure("tracking-process", power_of_ten(value), |c, v| c.tracking.process_spectral_density = v));
        }
        let noise = tracking.measurement_variance;
        let detail = "Variance of one measured position, in m²";
        if let Some(value) = rows.slider(ui, "tracking-measurement", "Measurement noise", detail, exponent(noise), Span::new(-8.0, -2.0, 0.1), &format!("{noise:.1e}")) {
            act.push(configure("tracking-measurement", power_of_ten(value), |c, v| c.tracking.measurement_variance = v));
        }
        let detail = "Larger jumps are left out";
        let jump = Span::new(0.05, 10.0, 0.05);
        number!(ui, rows, state, act, "tracking-jump", "Largest jump", detail, tracking.gate.max_position_delta, jump, metres);
        let turn = tracking.gate.max_rotation_delta.to_degrees();
        let detail = "Larger turns between two samples are left out";
        if let Some(value) = rows.slider(ui, "tracking-turn", "Largest turn", detail, turn, Span::new(5.0, 180.0, 1.0), &format!("{turn:.0}°")) {
            act.push(configure("tracking-turn", value.to_radians(), |c, v| c.tracking.gate.max_rotation_delta = v));
        }
        let detail = "Samples farther from the estimate are left out";
        let gate = Span::new(1.0, 50.0, 0.5);
        number!(ui, rows, state, act, "tracking-outliers", "Outlier threshold", detail, tracking.gate.max_mahalanobis, gate, |v| format!("{v:.1}"));
        let changed = *tracking != TrackingConfig::default();
        if rows.button(ui, "tracking-reset", "Reset", "Back to the filters OpenVRX comes with", Weight::Plain, "Reset", changed) {
            act.push(configure("tracking-reset", (), |c, ()| c.tracking = TrackingConfig::default()));
        }
    });
}
