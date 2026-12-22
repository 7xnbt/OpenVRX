//! The 1€ ("one euro") adaptive low-pass filter.
//!
//! Casiez et al.'s filter is the standard tool for VR jitter reduction because
//! it adapts its cutoff to the measured speed of the signal: slow motion gets
//! smoothed hard (the hand is barely moving, most of the motion is noise) and
//! fast motion gets passed through (the wiggle is real intent, not noise).
//! Unlike a fixed low-pass it therefore does not smear fast swings, which is
//! what "floaty" tracking feels like.

use glam::{Quat, Vec3};

/// Per-channel 1€ filter.  Create one instance per independent channel group.
#[derive(Debug, Clone)]
pub struct OneEuroFilter {
    /// Nominal sample rate in Hz (used only when `dt` is unknown).
    freq: f32,
    /// Cutoff frequency at zero speed, Hz.  Lower = smoother.
    min_cutoff: f32,
    /// Speed coefficient; higher = less smoothing while moving.
    beta: f32,
    /// Cutoff for the derivative estimate, Hz.
    d_cutoff: f32,
    x_prev: Option<Vec3>,
    dx_prev: Vec3,
    t_prev: Option<f64>,
    /// Number of samples filtered (for diagnostics).
    samples: u64,
}

impl Default for OneEuroFilter {
    fn default() -> Self {
        Self::new(90.0, 1.0, 0.007, 1.0)
    }
}

impl OneEuroFilter {
    /// Build a filter.  Sensible defaults come from [`OneEuroFilter::default`].
    pub fn new(freq: f32, min_cutoff: f32, beta: f32, d_cutoff: f32) -> Self {
        Self {
            freq: freq.max(1.0),
            min_cutoff: min_cutoff.max(0.01),
            beta: beta.max(0.0),
            d_cutoff: d_cutoff.max(0.01),
            x_prev: None,
            dx_prev: Vec3::ZERO,
            t_prev: None,
            samples: 0,
        }
    }

    /// Tune the smoothing aggressiveness at runtime (UI slider).
    pub fn set_cutoff(&mut self, min_cutoff: f32, beta: f32) {
        self.min_cutoff = min_cutoff.max(0.01);
        self.beta = beta.max(0.0);
    }

    /// Current parameter set (for the UI to display).
    pub fn params(&self) -> (f32, f32, f32) {
        (self.min_cutoff, self.beta, self.d_cutoff)
    }

    /// Number of samples seen so far.
    pub fn samples(&self) -> u64 {
        self.samples
    }

    /// Carry the last output along by a move that is known, so that only what
    /// is left of it is smoothed.
    pub fn carry(&mut self, by: Vec3) {
        if let Some(last) = &mut self.x_prev {
            *last += by;
        }
    }

    /// Filter a sample, `t` in seconds since the filter was created.
    pub fn filter(&mut self, x: Vec3, t: f64) -> Vec3 {
        let dt = match self.t_prev {
            Some(prev) => ((t - prev) as f32).max(1.0 / (self.freq * 8.0)),
            None => 1.0 / self.freq,
        };
        self.t_prev = Some(t);
        let Some(prev) = self.x_prev else {
            self.x_prev = Some(x);
            self.dx_prev = Vec3::ZERO;
            self.samples += 1;
            return x;
        };
        // Derivative of the signal (per second), itself low-passed.
        let raw_dx = (x - prev) / dt;
        let dx_alpha = alpha(self.d_cutoff, dt);
        let dx = prev_lerp(self.dx_prev, raw_dx, dx_alpha);
        // Adaptive cutoff grows with speed.
        let speed = dx.length();
        let cutoff = self.min_cutoff + self.beta * speed;
        let a = alpha(cutoff, dt);
        let filtered = prev_lerp(prev, x, a);
        self.x_prev = Some(filtered);
        self.dx_prev = dx;
        self.samples += 1;
        filtered
    }

    /// Current (post-filter) derivative estimate.
    pub fn derivative(&self) -> Vec3 {
        self.dx_prev
    }

    /// Reset the filter (device re-acquired, filters must not fight).
    pub fn reset(&mut self) {
        self.x_prev = None;
        self.dx_prev = Vec3::ZERO;
        self.t_prev = None;
        self.samples = 0;
    }
}

/// Alpha (blend factor) for a 1€ low-pass stage.
#[inline]
pub fn alpha(cutoff: f32, dt: f32) -> f32 {
    let tau = 1.0 / (2.0 * std::f32::consts::PI * cutoff.max(1e-4));
    let a = 1.0 / (1.0 + tau / dt.max(1e-6));
    a.clamp(0.0, 1.0)
}

fn prev_lerp(prev: Vec3, next: Vec3, a: f32) -> Vec3 {
    prev + (next - prev) * a
}

/// Cutoff for the estimate of how fast an orientation turns, Hz.
const RATE_CUTOFF: f32 = 1.0;
/// Shortest time between two orientations that is reckoned with, seconds.
const SHORTEST_STEP: f32 = 1e-4;
/// Longest time an orientation is carried forward by its angular velocity,
/// seconds.
const LONGEST_CARRY: f32 = 0.25;

/// Orientation counterpart of [`OneEuroFilter`].
///
/// The last output is first carried to the new moment by the angular
/// velocity the device measured, and then goes part of the way to the new
/// orientation.  So noise is smoothed without trailing behind a turn, and a
/// turn that stops isn't overshot.  Without a measured angular velocity
/// (exactly zero) it only goes towards the new orientation, and follows a
/// turn a little late.
///
/// The speed coefficient counts for milliradians per second: with radians, a
/// quick turn of the head would hardly raise the cutoff.
#[derive(Debug, Clone)]
pub struct OneEuroQuatFilter {
    /// Cutoff frequency at rest, Hz.  Lower = smoother.
    min_cutoff: f32,
    /// Speed coefficient; higher = less smoothing while turning.
    beta: f32,
    last: Option<Turning>,
}

/// What [`OneEuroQuatFilter`] keeps from one sample to the next.
#[derive(Debug, Clone, Copy)]
struct Turning {
    /// Seconds.
    t: f64,
    /// The orientation that came out, and the one that went in.
    out: Quat,
    measured: Quat,
    /// The angular velocity that came with it, rad/s.
    angular_velocity: Vec3,
    /// How fast the measured orientations turn, low-passed, rad/s.
    rate: Vec3,
}

impl Default for OneEuroQuatFilter {
    fn default() -> Self {
        Self::new(1.0, 0.007)
    }
}

impl OneEuroQuatFilter {
    /// Build a filter with this cutoff at rest (Hz) and speed coefficient.
    pub fn new(min_cutoff: f32, beta: f32) -> Self {
        Self { min_cutoff: min_cutoff.max(0.01), beta: beta.max(0.0), last: None }
    }

    /// Tune the smoothing aggressiveness at runtime (UI slider).
    pub fn set_cutoff(&mut self, min_cutoff: f32, beta: f32) {
        self.min_cutoff = min_cutoff.max(0.01);
        self.beta = beta.max(0.0);
    }

    /// Filter an orientation sample, `t` in seconds.  `angular_velocity` is
    /// the measured one, in rad/s and in the same space as the orientation,
    /// as in [`openvrx_core::pose::Pose`]; zero when there is none.
    pub fn filter(&mut self, q: Quat, angular_velocity: Vec3, t: f64) -> Quat {
        let q = q.normalize();
        let angular_velocity = if angular_velocity.is_finite() { angular_velocity } else { Vec3::ZERO };
        let Some(last) = self.last else {
            self.last = Some(Turning { t, out: q, measured: q, angular_velocity, rate: Vec3::ZERO });
            return q;
        };
        let dt = ((t - last.t) as f32).max(0.0);
        let step = dt.max(SHORTEST_STEP);
        // The mean of the last velocity and the new one is exact for an even
        // acceleration.
        let velocity = match (last.angular_velocity != Vec3::ZERO, angular_velocity != Vec3::ZERO) {
            (true, true) => (last.angular_velocity + angular_velocity) * 0.5,
            _ => angular_velocity,
        };
        let carried = if dt <= LONGEST_CARRY { Quat::from_scaled_axis(velocity * dt) * last.out } else { last.out };
        // How far the measured orientation turned, the short way round.
        let turn = q * last.measured.inverse();
        let turn = if turn.w < 0.0 { -turn } else { turn };
        let rate = prev_lerp(last.rate, turn.to_scaled_axis() / step, alpha(RATE_CUTOFF, step));
        let speed = rate.length().max(velocity.length()) * 1000.0;
        // `slerp` takes the short way round as well.
        let out = carried.slerp(q, alpha(self.min_cutoff + self.beta * speed, step)).normalize();
        self.last = Some(Turning { t, out, measured: q, angular_velocity, rate });
        out
    }

    /// Reset the filter.
    pub fn reset(&mut self) {
        self.last = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn passes_constant_signal_unchanged() {
        let mut f = OneEuroFilter::new(90.0, 1.0, 0.0, 1.0);
        let t = (0..200).map(|i| i as f64 / 90.0);
        let mut out = Vec3::ZERO;
        let _ = &mut out;
        for (i, time) in t.enumerate() {
            out = f.filter(Vec3::new(1.0, 2.0, -3.0), time);
            if i > 50 {
                assert!((out - Vec3::new(1.0, 2.0, -3.0)).length() < 1e-6);
            }
        }
    }

    #[test]
    fn attenuates_high_frequency_noise_more_than_signal() {
        let mut f = OneEuroFilter::new(200.0, 2.0, 0.0, 1.0);
        let mut rng = crate::kalman::test_rng(99);
        // Slow ramp plus fast noise: filtering should reduce noise amplitude
        // substantially while keeping (nearly) the ramp slope.
        let mut last = Vec3::ZERO;
        let mut noise_amplitude: f32 = 0.0;
        for i in 0..600 {
            let t = i as f64 / 200.0;
            let signal = Vec3::splat(i as f32 * 0.001);
            let noise = Vec3::new(
                (rng.next_f32() - 0.5) * 0.2,
                (rng.next_f32() - 0.5) * 0.2,
                0.0,
            );
            let out = f.filter(signal + noise, t);
            if i > 400 {
                // distance from the pure ramp = residual noise
                noise_amplitude = noise_amplitude.max((out - signal).length());
            }
            last = out;
        }
        assert!(noise_amplitude < 0.1, "residual noise {noise_amplitude} too high");
        // The filter must still follow the ramp within a small lag.
        let expected = Vec3::splat(599.0 * 0.001);
        assert!((last - expected).length() < 0.05, "ramp lag too large: {last:?}");
    }

    #[test]
    fn quaternion_filter_tracks_fast_rotation() {
        let mut f = OneEuroQuatFilter::default();
        let mut current = Quat::IDENTITY;
        // 90 deg/s rotation about Z sampled at 90Hz for 1s.
        for i in 0..90 {
            let t = i as f64 / 90.0;
            current *= Quat::from_rotation_z(90.0_f32.to_radians() / 90.0);
            let out = f.filter(current, Vec3::ZERO, t);
            if i > 40 {
                let angle = (out.inverse() * current).to_axis_angle().1;
                assert!(angle < 0.05, "orientation lag too large: {angle}");
            }
        }
    }

    /// A head that turns by 90 degrees in 0.3 s and stops: the angle and the
    /// angular velocity at `t`.
    fn turn(t: f32) -> (f32, f32) {
        let (end, pi) = (std::f32::consts::FRAC_PI_2, std::f32::consts::PI);
        let phase = (t / 0.3).clamp(0.0, 1.0) * pi;
        (end * 0.5 * (1.0 - phase.cos()), end * 0.5 * pi / 0.3 * phase.sin())
    }

    #[test]
    fn a_turn_that_stops_is_not_overshot_and_does_not_swing_back() {
        let end = turn(1.0).0;
        let tolerance = 0.1f32.to_radians();
        for rate in [90, 250, 500, 1000] {
            for measured in [true, false] {
                let mut f = OneEuroQuatFilter::default();
                let mut furthest = f32::MIN;
                for i in 0..rate * 2 {
                    let t = i as f32 / rate as f32;
                    let (angle, speed) = turn(t);
                    let velocity = if measured { Vec3::Y * speed } else { Vec3::ZERO };
                    let out = f.filter(Quat::from_rotation_y(angle), velocity, i as f64 / rate as f64);
                    let out = out.to_scaled_axis().y;
                    let what = format!("{rate} Hz, velocity measured: {measured}, {t} s: {} degrees", out.to_degrees());
                    assert!(out < end + tolerance, "past the end at {what}");
                    assert!(out > furthest - tolerance, "back again at {what}");
                    assert!(!measured || (out - angle).abs() < 0.3f32.to_radians(), "behind at {what}");
                    furthest = furthest.max(out);
                }
                assert!((furthest - end).abs() < tolerance, "it stopped at {} degrees", furthest.to_degrees());
            }
        }
    }

    #[test]
    fn a_wrong_angular_velocity_cannot_pull_far() {
        // It says 2 rad/s, but the device doesn't turn.
        let mut f = OneEuroQuatFilter::default();
        for i in 0..2000 {
            let out = f.filter(Quat::IDENTITY, Vec3::Y * 2.0, i as f64 / 1000.0);
            assert!(out.angle_between(Quat::IDENTITY) < 1.5f32.to_radians(), "{out:?}");
        }
    }

    #[test]
    fn jitter_of_an_orientation_at_rest_is_reduced() {
        let mut f = OneEuroQuatFilter::default();
        let mut rng = crate::kalman::test_rng(17);
        let (mut raw, mut filtered) = (0.0f32, 0.0f32);
        for i in 0..2000 {
            let noise = (rng.next_f32() - 0.5) * 2e-3;
            let out = f.filter(Quat::from_rotation_y(noise), Vec3::Y * 1e-6, i as f64 / 1000.0);
            if i > 500 {
                raw += noise * noise;
                filtered += out.to_scaled_axis().length_squared();
            }
        }
        assert!(filtered < raw * 0.05, "jitter only went from {raw} to {filtered}");
    }

    #[test]
    fn the_cutoff_and_the_speed_coefficient_count_for_orientations() {
        // How far behind a turn it is that has no measured velocity.
        let behind = |f: &mut OneEuroQuatFilter| {
            f.reset();
            let turned = |i: i32| Quat::from_rotation_y(i as f32 * 1e-3);
            (0..500).map(|i| f.filter(turned(i), Vec3::ZERO, i as f64 / 1000.0)).last().unwrap().angle_between(turned(499))
        };
        let mut f = OneEuroQuatFilter::new(1.0, 0.0);
        let usual = behind(&mut f);
        f.set_cutoff(4.0, 0.0);
        assert!(behind(&mut f) < usual * 0.5, "a higher cutoff follows closer");
        f.set_cutoff(1.0, 0.02);
        assert!(behind(&mut f) < usual * 0.5, "a higher speed coefficient follows closer");
    }

    #[test]
    fn alpha_matches_analytic_formula() {
        // dt = 1/(2*pi*fc) => alpha = 0.5
        let dt = 1.0 / (2.0 * std::f32::consts::PI * 5.0);
        assert!((alpha(5.0, dt) - 0.5).abs() < 1e-6);
    }
}