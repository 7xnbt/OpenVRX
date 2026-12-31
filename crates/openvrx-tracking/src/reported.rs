//! Filtering for poses that arrive already fused: those of the headsets,
//! controllers and trackers of SteamVR drivers.
//!
//! A driver has done its own sensor fusion.  It reports where the device is,
//! for which moment, and how fast it moves and turns (from its gyroscope and
//! accelerometer).  SteamVR passes that on untouched, and so does OpenVRX
//! unless the user chooses a filter for the device ([`crate::filters`]).
//! Then every pose goes through its [`ReportedPoseFilter`], in this order:
//!
//! * **Lost tracking** is bridged: for a short time the device goes on as it
//!   was moving, slower and slower, and is then given up as the driver said.
//!   When it comes back in time, it glides to where it is.
//! * The **outlier gate** drops a pose the device can't have reached: it is
//!   compared with the last pose let through, carried forward to the new
//!   pose's moment by its own velocities.  When the dropped poses agree with
//!   each other for long enough they are taken after all: the device really
//!   is there (it was moved while it couldn't be seen, or the driver
//!   re-centred).
//! * **Smoothing**: a 1€ filter each for position and rotation.  Both are
//!   carried along by the velocities the driver measured, so they don't
//!   trail behind a move or a turn; only what is left of the difference is
//!   smoothed.  Only what hardly moves isn't carried, and is a little late.  A driver whose velocities don't fit its positions is found
//!   out ([`fit`]) and smoothed without them, as is one that reports none
//!   (exactly zero).  Those trail a little behind.  In place of the 1€
//!   filter a Kalman filter can smooth the positions, never both.
//! * **Tremor** is taken out ([`tremor`]), and a device at rest is **held
//!   still** ([`hold`]).
//! * What a change of the settings or the end of a loss would make jump
//!   fades out ([`seam`]).
//!
//! The pose keeps the driver's moment, its velocities and its tracking
//! result; only tremor and holding take something from the velocities, and
//! only from those of a device that hardly moves, so that it can be thrown as
//! always.  The runtime predicts every pose to the moment each application
//! asks for, as SteamVR does; the user can add to that
//! ([`FilterParams::lookahead_secs`]).

mod effect;
mod fit;
mod hold;
mod seam;
mod tremor;

use glam::Vec3;
use openvrx_core::device::{FilterEffect, TrackingQualityInfo};
use openvrx_core::pose::{Pose, TrackingResult};
use openvrx_core::time::Timestamp;

use self::effect::Effect;
use self::fit::Fit;
use self::hold::Hold;
use self::seam::{turn, Seam};
use self::tremor::Tremor;
use crate::one_euro::{alpha, OneEuroFilter, OneEuroQuatFilter};
use crate::pipeline::TrackingStats;
use crate::quality::{gate_observation, GateDecision, GateRejection, OutlierGate, TrackingQuality};

pub use self::hold::HoldSize;

/// Variance of a velocity a driver measured, (m/s)^2: how far it may be off
/// from what its positions do.  Drivers take velocity from their IMU fused
/// with what they see; 0.1 m/s covers the difference.
const VELOCITY_VARIANCE: f32 = 1e-2;
/// Variance of the velocity of a driver that reports none: anything up to
/// about 5 m/s, a fast swing of the arm.
const UNKNOWN_VELOCITY_VARIANCE: f32 = 25.0;
/// Dropped poses in a row, each agreeing with the one before, after which
/// the device is taken to be where its driver says.
const REACQUIRE: u32 = 3;
/// And after a jump it also has to be there for so long, in seconds: a
/// reflection can last for many poses.
const REACQUIRE_SECS: f64 = 0.1;
/// The smoothing reckons with millimetres, as it does with milliradians: its
/// speed coefficient has to count for the speeds of a hand.
const PER_METRE: f32 = 1000.0;
/// Slower than the first of these a device isn't carried along by its
/// velocities, from the second on fully, m/s and rad/s: adding up the noise of
/// a velocity would move a device that rests.
const CARRIED: (f32, f32) = (0.01, 0.04);
const CARRIED_TURN: (f32, f32) = (0.02, 0.08);
/// Cutoff for the speed that is compared with them, Hz, and how many times
/// faster than them a single velocity has to be to count at once.
const SPEED_CUTOFF: f32 = 3.0;
const AT_ONCE: f32 = 5.0;
/// How fast a device whose tracking is lost slows down, seconds.
const COAST: f32 = 0.08;
/// So much lower are the cutoffs while the driver says tracking is weak.
const WHEN_WEAK: f32 = 0.25;
/// How fast the extra prediction changes, seconds per second: all at once
/// would be a jump.
const LOOKAHEAD_CHANGE: f32 = 0.1;

/// A 1€ filter: its cutoff at rest in Hz, and how much that rises with speed,
/// per mm/s or mrad/s.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LowPass {
    pub cutoff: f32,
    pub speed: f32,
}

/// What a filter reckons with; made by [`crate::filters::FilterNumbers`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FilterParams {
    pub position: Option<LowPass>,
    pub rotation: Option<LowPass>,
    /// Smooth positions with the Kalman filter; then `position` is `None`.
    pub kalman: bool,
    pub process_noise: f32,
    pub measurement_noise: f32,
    pub gate: OutlierGate,
    pub hold: Option<HoldSize>,
    pub bridge_secs: f32,
    pub reduce_tremor: bool,
    pub steady_when_weak: bool,
    pub lookahead_secs: f32,
}

/// Filters the poses of one device of a driver.  See the module.
#[derive(Debug, Clone)]
pub struct ReportedPoseFilter {
    params: FilterParams,
    /// The user turned the filter off; it only fades out.
    leaving: bool,
    /// The settings changed since the last pose.
    changed: bool,
    /// The position estimate of the Kalman filter.  It runs always: the gate
    /// and the quality need it.
    position: Vec3,
    /// Its variance, the same on every axis (m^2).
    variance: f32,
    smoothing: OneEuroFilter,
    smoothing_q: OneEuroQuatFilter,
    tremor: Tremor,
    hold: Hold,
    seam: Seam,
    /// The driver's velocities without their noise.
    calm_velocity: Vec3,
    calm_spin: Vec3,
    /// The clock of the smoothing starts here.
    clock: Timestamp,
    /// The last pose let through, as the driver had it and as it was
    /// published, but without the extra prediction.
    last: Option<(Pose, Pose)>,
    /// While tracking is lost: the pose it went on from, and where it got to.
    bridge: Option<(Pose, Pose)>,
    /// The extra prediction, on its way to what the user set.
    lookahead: f32,
    /// The first pose ever let through, for the rate.
    first: Option<Timestamp>,
    /// Poses dropped in a row, since when, and the last of them.
    streak: (u32, Timestamp),
    held: Option<Pose>,
    /// The last pose the driver called valid, dropped or not.
    seen: Option<Pose>,
    /// Whether the driver's velocities are used.
    velocity_fits: Fit,
    spin_fits: Fit,
    quality: TrackingQuality,
    effect: Effect,
    bridged: u32,
    stats: TrackingStats,
}

impl ReportedPoseFilter {
    /// A filter with these settings.  The first pose it gets is let through
    /// as it is.
    pub fn new(params: FilterParams) -> Self {
        Self {
            params,
            leaving: false,
            changed: false,
            position: Vec3::ZERO,
            variance: 0.0,
            smoothing: OneEuroFilter::new(90.0, 1.0, 0.0, 1.0),
            smoothing_q: OneEuroQuatFilter::new(1.0, 0.0),
            tremor: Tremor::default(),
            hold: Hold::default(),
            seam: Seam::default(),
            calm_velocity: Vec3::ZERO,
            calm_spin: Vec3::ZERO,
            clock: Timestamp::ZERO,
            last: None,
            bridge: None,
            lookahead: 0.0,
            first: None,
            streak: (0, Timestamp::ZERO),
            held: None,
            seen: None,
            velocity_fits: Fit::new(0.03),
            spin_fits: Fit::new(0.1),
            quality: TrackingQuality::new(),
            effect: Effect::default(),
            bridged: 0,
            stats: TrackingStats::default(),
        }
    }

    /// The settings in use.
    pub fn params(&self) -> &FilterParams {
        &self.params
    }

    /// Use other settings from the next pose on.  What they change fades in,
    /// so that the device doesn't jump.
    pub fn set_params(&mut self, params: FilterParams) {
        if self.params == params && !self.leaving {
            return;
        }
        let old = std::mem::replace(&mut self.params, params);
        // What starts now starts from the next pose.
        if old.position.is_some() != params.position.is_some() || self.leaving {
            self.smoothing.reset();
        }
        if old.rotation.is_some() != params.rotation.is_some() || self.leaving {
            self.smoothing_q.reset();
        }
        if old.reduce_tremor != params.reduce_tremor || self.leaving {
            self.tremor.reset();
        }
        if old.hold.is_some() != params.hold.is_some() || self.leaving {
            self.hold.reset();
        }
        self.leaving = false;
        self.changed = true;
        self.effect.forget();
    }

    /// The user turned the filter off.  What it did fades out during the next
    /// poses, until [`Self::is_done`].
    pub fn leave(&mut self) {
        if !self.leaving {
            self.leaving = true;
            self.changed = true;
        }
    }

    /// It was turned off, and poses would come out as they go in.
    pub fn is_done(&self) -> bool {
        self.leaving && (self.last.is_none() || !self.changed && !self.seam.fading() && self.lookahead == 0.0)
    }

    /// Whether [`Self::leave`] was called and nothing after it.
    pub fn is_leaving(&self) -> bool {
        self.leaving
    }

    /// Filter one pose a driver reported.  `now` is when it arrived.
    ///
    /// Returns the pose to publish, or `None` when the outlier gate dropped
    /// it: then the device stays where it was, as if the driver had been
    /// quiet for a moment.  A pose the driver itself doesn't call valid is
    /// bridged for the time the user chose, and else returned as it is.
    pub fn filter(&mut self, pose: Pose, now: Timestamp) -> Option<Pose> {
        if self.leaving {
            return Some(self.fade_out(pose));
        }
        if !pose.result.is_valid() {
            return Some(self.without_tracking(pose));
        }
        // It is back: its poses don't go on from those before.
        if let Some((_, reached)) = self.bridge.take() {
            return Some(self.start(pose, now, Some(reached)));
        }
        let Some((last, _)) = self.last else { return Some(self.start(pose, now, None)) };
        let dt = pose.timestamp.diff_secs(last.timestamp) as f32;
        // Away for longer than any pose stays useful: nothing to compare with.
        if !dt.is_finite() || dt > self.params.gate.max_age {
            return Some(self.start(pose, now, None));
        }
        let dt = dt.max(0.0);
        self.compare(&pose);

        // Carry the estimate to the new moment with the driver's velocity:
        // the mean of the last one and the new one is exact for an even
        // acceleration.
        let measured = has_velocity(&pose) && self.velocity_fits.trusted();
        let velocity = if measured { between(&last, &pose) } else { Vec3::ZERO };
        let predicted = self.position + velocity * dt;
        let velocity_variance = if measured { VELOCITY_VARIANCE } else { UNKNOWN_VELOCITY_VARIANCE };
        let process = self.params.process_noise * dt * dt * dt / 3.0 + velocity_variance * dt * dt;
        let predicted_variance = self.variance + process;
        let innovation_variance = (predicted_variance + self.params.measurement_noise).max(f32::MIN_POSITIVE);
        let innovation = pose.position - predicted;
        let mahalanobis = innovation.abs().max_element() / innovation_variance.sqrt();

        // A driver's pose arrives when it is sent: its age isn't checked.
        // A jump is looked for first: it is waited out longer.
        let expected = last.predict(dt);
        for away in [0.0, mahalanobis] {
            if let GateDecision::Reject { reason } = gate_observation(&self.params.gate, Some(&expected), &pose, away, pose.timestamp) {
                return self.reject(pose, reason, now);
            }
        }
        self.streak.0 = 0;
        self.held = None;

        let gain = predicted_variance / innovation_variance;
        self.position = predicted + innovation * gain;
        self.variance = (1.0 - gain) * predicted_variance;
        let out = self.publish(pose, velocity * dt, dt);
        self.quality.observe(&out, innovation.abs().max_element(), now, dt);
        self.quality.observe_rotation(expected.orientation.angle_between(pose.orientation), dt);
        Some(out)
    }

    /// See whether the driver's velocities fit what its poses do, also those
    /// that are dropped: they may be because of the velocities.
    fn compare(&mut self, pose: &Pose) {
        let last = self.seen.replace(*pose).unwrap_or(*pose);
        let dt = pose.timestamp.diff_secs(last.timestamp).max(0.0) as f32;
        if dt > self.params.gate.max_age {
            self.velocity_fits.interrupt();
            self.spin_fits.interrupt();
            return;
        }
        if has_velocity(pose) && self.velocity_fits.observe(between(&last, pose) * dt, pose.position - last.position, dt) {
            tracing::info!(trusted = self.velocity_fits.trusted(), "whether the velocity a driver reports fits its positions changed; the filter goes by that");
        }
        let spin = (last.angular_velocity + pose.angular_velocity) * 0.5;
        if pose.angular_velocity != Vec3::ZERO && self.spin_fits.observe(spin * dt, turn(last.orientation, pose.orientation), dt) {
            tracing::info!(trusted = self.spin_fits.trusted(), "whether the angular velocity a driver reports fits its rotation changed; the filter goes by that");
        }
    }

    /// Start over at this pose, gliding there from where the device got
    /// `without` tracking, if it was bridged.
    fn start(&mut self, pose: Pose, now: Timestamp, without: Option<Pose>) -> Pose {
        self.position = pose.position;
        self.variance = self.params.measurement_noise;
        self.smoothing.reset();
        self.smoothing_q.reset();
        self.tremor.reset();
        self.hold.reset();
        self.effect.interrupt();
        self.clock = pose.timestamp;
        self.streak.0 = 0;
        self.held = None;
        self.first.get_or_insert(pose.timestamp);
        self.seam.end();
        self.changed = false;
        if let Some(reached) = without {
            self.seam.begin(&reached, &pose);
        }
        let out = self.publish(pose, Vec3::ZERO, 0.0);
        self.quality.observe(&out, 0.0, now, 1.0 / 90.0);
        out
    }

    /// The filtered pose.  `moved` is how far the driver says the device went
    /// since the last one, `dt` seconds ago.
    fn publish(&mut self, pose: Pose, moved: Vec3, dt: f32) -> Pose {
        let mut out = pose;
        let weak = self.params.steady_when_weak && pose.result == TrackingResult::Limited;
        let part = if weak { WHEN_WEAK } else { 1.0 };
        let t = pose.timestamp.diff_secs(self.clock);
        if let Some(LowPass { cutoff, speed }) = self.params.position {
            self.smoothing.set_cutoff(cutoff * part, speed * part);
            let carried = carried(&mut self.calm_velocity, pose.linear_velocity, dt, CARRIED);
            self.smoothing.carry(moved * (carried * PER_METRE));
            out.position = self.smoothing.filter(pose.position * PER_METRE, t) / PER_METRE;
        } else if self.params.kalman {
            out.position = self.position;
        }
        if let Some(LowPass { cutoff, speed }) = self.params.rotation {
            self.smoothing_q.set_cutoff(cutoff * part, speed * part);
            let carried = carried(&mut self.calm_spin, pose.angular_velocity, dt, CARRIED_TURN);
            let spin = if self.spin_fits.trusted() { pose.angular_velocity * carried } else { Vec3::ZERO };
            out.orientation = self.smoothing_q.filter(pose.orientation, spin, t);
        }
        if self.params.reduce_tremor {
            self.tremor.apply(&mut out, dt);
        }
        if let Some(size) = self.params.hold {
            self.hold.apply(&mut out, size, dt);
        }
        self.join(&mut out);
        self.effect.observe(&pose, &out, !self.seam.fading());
        self.stats.accepted += 1;
        self.stats.published += 1;
        self.stats.residual_m = (pose.position - out.position).length();
        self.last = Some((pose, out));
        self.ahead(out, self.params.lookahead_secs, dt)
    }

    /// Fade from what was published before a change of the settings to `out`.
    fn join(&mut self, out: &mut Pose) {
        if std::mem::take(&mut self.changed) {
            if let Some((_, last)) = &self.last {
                let was = last.predict(out.timestamp.diff_secs(last.timestamp).max(0.0) as f32);
                self.seam.begin(&was, out);
            }
        }
        self.seam.apply(out);
    }

    /// The pose moved on by the prediction the user added.  It keeps its
    /// moment, so that applications still predict it as far as they always
    /// do.
    fn ahead(&mut self, pose: Pose, wanted: f32, dt: f32) -> Pose {
        let step = LOOKAHEAD_CHANGE * dt;
        self.lookahead += (wanted - self.lookahead).clamp(-step, step);
        if self.lookahead <= 0.0 {
            return pose;
        }
        Pose { timestamp: pose.timestamp, ..pose.predict(self.lookahead) }
    }

    /// The poses after the filter was turned off.
    fn fade_out(&mut self, pose: Pose) -> Pose {
        let gone_on = self.last.map(|(last, _)| pose.timestamp.diff_secs(last.timestamp).max(0.0) as f32).filter(|dt| *dt <= self.params.gate.max_age);
        let Some(dt) = gone_on.filter(|_| pose.result.is_valid()) else {
            self.last = None;
            return pose;
        };
        let mut out = pose;
        self.join(&mut out);
        self.last = Some((pose, out));
        self.ahead(out, 0.0, dt)
    }

    /// A pose the driver doesn't call valid.
    fn without_tracking(&mut self, pose: Pose) -> Pose {
        self.effect.interrupt();
        let Some((last, out)) = self.last.filter(|_| self.params.bridge_secs > 0.0) else { return pose };
        let age = pose.timestamp.diff_secs(last.timestamp).max(0.0) as f32;
        if age > self.params.bridge_secs {
            // Applications see that it is lost, and where it comes back
            // nothing has to be hidden.
            (self.last, self.bridge) = (None, None);
            return pose;
        }
        if self.bridge.is_none() {
            self.bridged += 1;
        }
        let from = self.bridge.map_or(out, |(from, _)| from);
        let slower = (-age / COAST).exp();
        let mut reached = from.predict(COAST * (1.0 - slower));
        reached.timestamp = pose.timestamp;
        reached.linear_velocity *= slower;
        reached.angular_velocity *= slower;
        reached.result = TrackingResult::Limited;
        reached.confidence = 1.0 - age / self.params.bridge_secs;
        self.bridge = Some((from, reached));
        self.ahead(reached, self.params.lookahead_secs, 0.0)
    }

    /// The gate dropped a pose.
    fn reject(&mut self, pose: Pose, reason: GateRejection, now: Timestamp) -> Option<Pose> {
        self.stats.rejected += 1;
        self.quality.observe_rejected(&pose);
        // The dropped poses agree with each other: none is a jump from the one
        // before.
        let agrees = self.held.is_some_and(|held| {
            let dt = pose.timestamp.diff_secs(held.timestamp).max(0.0) as f32;
            gate_observation(&self.params.gate, Some(&held.predict(dt)), &pose, 0.0, pose.timestamp) == GateDecision::Accept
        });
        self.streak = if agrees { (self.streak.0 + 1, self.streak.1) } else { (1, pose.timestamp) };
        self.held = Some(pose);
        let there = pose.timestamp.diff_secs(self.streak.1);
        if self.streak.0 >= REACQUIRE && (reason == GateRejection::Statistical || there >= REACQUIRE_SECS) {
            tracing::debug!(%reason, "the device is where its driver says after all; its filter starts over there");
            return Some(self.start(pose, now, None));
        }
        tracing::trace!(%reason, streak = self.streak.0, "a pose of a driver was dropped");
        None
    }

    /// Whether the driver's velocity is used to predict; see the module.
    pub fn velocity_trusted(&self) -> bool {
        self.velocity_fits.trusted()
    }

    /// Counts of what happened.
    pub fn stats(&self) -> TrackingStats {
        self.stats.clone()
    }

    /// Poses let through per second, since the first.
    pub fn rate(&self) -> f32 {
        match (self.first, self.last) {
            (Some(first), Some((last, _))) => {
                let span = last.timestamp.diff_secs(first) as f32;
                if span > 1e-3 {
                    self.stats.accepted as f32 / span
                } else {
                    0.0
                }
            }
            _ => 0.0,
        }
    }

    /// What the filter does to the device.
    pub fn effect(&self) -> FilterEffect {
        FilterEffect {
            ahead_ms: self.lookahead * 1000.0,
            holding: self.params.hold.is_some() && self.hold.holding(),
            bridging: self.bridge.is_some(),
            bridged: self.bridged,
            jumps: u32::try_from(self.stats.rejected).unwrap_or(u32::MAX),
            ..self.effect.info()
        }
    }

    /// The quality, as the runtime shows it for every device.
    pub fn quality_info(&self) -> TrackingQualityInfo {
        let snapshot = self.quality.snapshot();
        TrackingQualityInfo {
            position_jitter_mm: snapshot.position_jitter_mm,
            angular_jitter_mrad: snapshot.angular_jitter_mrad,
            latency_ms: snapshot.latency_ms,
            rejection_rate: snapshot.rejection_rate,
            residual_mm: snapshot.residual_m * 1000.0,
            observation_rate_hz: self.rate(),
            confidence: snapshot.confidence,
            filter: Some(self.effect()),
        }
    }
}

/// How much a device is carried along by a velocity, from 0 to 1.  `calm` is
/// that velocity without its noise.
fn carried(calm: &mut Vec3, velocity: Vec3, dt: f32, (from, to): (f32, f32)) -> f32 {
    *calm += (velocity - *calm) * alpha(SPEED_CUTOFF, dt);
    let part = |speed: f32| ((speed - from) / (to - from)).clamp(0.0, 1.0);
    part(calm.length()).max(part(velocity.length() / AT_ONCE))
}

/// The driver's velocity from one pose to the next.
fn between(last: &Pose, pose: &Pose) -> Vec3 {
    if has_velocity(last) {
        (last.linear_velocity + pose.linear_velocity) * 0.5
    } else {
        pose.linear_velocity
    }
}

/// Whether a driver measured the velocity.  Drivers that don't leave it at
/// exactly zero; a measured one never is, not even at rest.
fn has_velocity(pose: &Pose) -> bool {
    pose.linear_velocity != Vec3::ZERO
}

#[cfg(test)]
mod preset_tests;
#[cfg(test)]
mod tests;
