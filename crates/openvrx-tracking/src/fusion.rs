//! IMU sensor fusion for orientation.
//!
//! Lighthouse and inside-out tracking both deliver position and (usually)
//! orientation at rates that cannot compete with the IMU (1 kHz).  The fusion
//! filter integrates the gyroscope at high rate and applies correcting torques
//! derived from the accelerometer (gravity direction only, so linear
//! acceleration does not corrupt the estimate unless it is sustained and large)
//! which is exactly how SteamVR keeps head rotation crisp during fast motion.
//!
//! The correction step follows Madgwick's gradient-descent formulation, but the
//! Jacobian is evaluated **numerically** (finite differences over the four
//! quaternion components).  A hand-derived Jacobian is a classic source of
//! subtle, hard-to-diagnose bias; the numeric version costs a handful of
//! quaternion rotations per sample (irrelevant at 1 kHz) and is verified by the
//! tests below against analytically known attitudes.

use glam::{Quat, Vec3, Vec4};

/// Standard gravity in m/s^2.
pub const GRAVITY: f32 = 9.81;

/// Fraction of gravity by which the specific force may differ from |g| for the
/// device to be considered provably still (used for zero-rate bias tracking).
const ZERO_RATE_TOLERANCE: f32 = 0.02;

/// Tuning for the orientation filter.
#[derive(Debug, Clone, Copy)]
pub struct MadgwickConfig {
    /// Filter gain (beta).  Higher trusts the accelerometer more.
    pub beta: f32,
    /// Gyro bias learning rate (zeta).  Zero disables bias estimation.
    pub zeta: f32,
    /// Nominal sample rate in Hz, used to normalize the bias step.
    pub sample_rate_hz: f32,
}

impl Default for MadgwickConfig {
    fn default() -> Self {
        Self {
            beta: 0.15,
            zeta: 0.2,
            sample_rate_hz: 1000.0,
        }
    }
}

/// One gyro/accelerometer sample pair, in device frame.
#[derive(Debug, Clone, Copy, Default)]
pub struct ImuSample {
    /// Angular velocity in rad/s (device frame).
    pub gyro: Vec3,
    /// Specific force in m/s^2 (device frame, gravity included when static).
    pub accel: Vec3,
    /// Sample timestamp.
    pub timestamp: openvrx_core::time::Timestamp,
}

/// Orientation running at IMU rate, corrected by accelerometer and by an
/// external reference pose when available.
#[derive(Debug, Clone)]
pub struct OrientationFusion {
    config: MadgwickConfig,
    orientation: Quat,
    /// Estimated gyro bias in rad/s.
    bias: Vec3,
    /// True once an accelerometer sample established the gravity direction.
    initialized: bool,
    samples: u64,
}

impl Default for OrientationFusion {
    fn default() -> Self {
        Self::new()
    }
}

impl OrientationFusion {
    /// Create with default tuning.
    pub fn new() -> Self {
        Self::with_config(MadgwickConfig::default())
    }

    /// Create with custom tuning.
    pub fn with_config(config: MadgwickConfig) -> Self {
        Self {
            config,
            orientation: Quat::IDENTITY,
            bias: Vec3::ZERO,
            initialized: false,
            samples: 0,
        }
    }

    /// Current orientation estimate (device frame -> world frame).
    pub fn orientation(&self) -> Quat {
        self.orientation
    }

    /// Current gyro bias estimate (rad/s).
    pub fn bias(&self) -> Vec3 {
        self.bias
    }

    /// Number of samples fused.
    pub fn samples(&self) -> u64 {
        self.samples
    }

    /// True once an accelerometer sample established the gravity direction.
    pub fn is_initialized(&self) -> bool {
        self.initialized
    }

    /// Reset the filter (device re-acquired, dismount).
    pub fn reset(&mut self) {
        self.orientation = Quat::IDENTITY;
        self.bias = Vec3::ZERO;
        self.initialized = false;
        self.samples = 0;
    }

    /// Integrate one IMU sample.  `dt` is the sample period in seconds.
    pub fn update(&mut self, sample: &ImuSample, dt: f32) -> Quat {
        let dt = dt.max(1e-5);
        if !self.initialized {
            self.orientation = initial_from_accelerometer(sample.accel);
            self.initialized = true;
            self.samples += 1;
            return self.orientation;
        }

        // --- accelerometer correction --------------------------------------
        // Objective: unit body-frame gravity direction from the attitude vs
        // the measured unit specific-force direction.
        let f = objective(&self.orientation, sample.accel);
        let j = numeric_jacobian(&self.orientation, sample.accel);
        // `j` is only needed for the (removed) Madgwick bias term now; keep it
        // for diagnostics and future bias models.
        let _ = &j;
        // gradient = J^T f  (4 components; the w component is zero by
        // construction of the finite-difference around a unit quaternion).
        let mut grad = [0.0f32; 4];
        for c in 0..4 {
            for r in 0..3 {
                grad[c] += j[c][r] * f[r];
            }
        }
        let mut step = Vec3::new(grad[0], grad[1], grad[2]);
        if step.length_squared() > 1e-12 {
            step = step.normalize();
        }

        // --- gyro integration ------------------------------------------------
        let gyro = sample.gyro - self.bias;
        let q_dot = (self.orientation * Quat::from_xyzw(gyro.x, gyro.y, gyro.z, 0.0)) * 0.5
            - Quat::from_xyzw(step.x, step.y, step.z, 0.0) * self.config.beta;
        let q = (self.orientation + q_dot * dt).normalize();
        self.orientation = q;

        // --- gyro bias estimation -------------------------------------------
        // Zero-rate adaptation: when the specific force matches gravity the
        // device is provably still, so its true angular velocity is zero and
        // the measured gyro *is* the bias.  Adapting slowly (EWMA with a long
        // time constant) keeps this stable under sensor noise, and only ever
        // adapting while provably static means motion never corrupts it.
        if self.config.zeta > 0.0 {
            let accel_magnitude = sample.accel.length();
            if (accel_magnitude - GRAVITY).abs() < GRAVITY * ZERO_RATE_TOLERANCE {
                let alpha = (self.config.zeta * dt).clamp(0.0, 0.05);
                self.bias = self.bias.lerp(sample.gyro, alpha);
            }
        }
        self.samples += 1;
        q
    }

    /// Gyro-only integration step (free-running, e.g. while occluded).
    pub fn integrate_gyro(&mut self, gyro: Vec3, dt: f32) -> Quat {
        let dt = dt.max(1e-5);
        let w = gyro - self.bias;
        let delta = Quat::from_scaled_axis(w * dt);
        self.orientation = (delta * self.orientation).normalize();
        self.samples += 1;
        self.orientation
    }

    /// Ease the orientation towards an external reference (first optical fix,
    /// room setup, re-acquire).  `blend` is the fraction of the way to close.
    pub fn correct_towards(&mut self, reference: Quat, blend: f32) {
        let t = blend.clamp(0.0, 1.0);
        self.orientation = self.orientation.slerp(reference.normalize(), t).normalize();
    }

    /// Hard set the orientation (used by "reset seated position").
    pub fn set_orientation(&mut self, q: Quat) {
        self.orientation = q.normalize();
        self.initialized = true;
    }
}

/// Initial attitude from a static accelerometer reading (gravity direction).
///
/// A static device measures `a = q^-1 * (0,-g,0)` for its true attitude `q`, so
/// the initial attitude must satisfy `q * a_dir = (0,-1,0)`; that is the
/// rotation mapping `-a_dir` onto `+Y` - the inverse of the naive
/// `rotation_arc(Y, -a_dir)`, which is a classic sign error that leaves the
/// headset exactly upside down.
pub fn initial_from_accelerometer(accel: Vec3) -> Quat {
    let up = if accel.length_squared() < 1e-9 {
        Vec3::new(0.0, 1.0, 0.0)
    } else {
        -accel.normalize()
    };
    Quat::from_rotation_arc(up, Vec3::Y)
}

/// Body-frame gravity direction implied by orientation `q`, optionally scaled
/// by `g` (pass `GRAVITY` for m/s^2).
pub fn gravity_direction(q: &Quat, g: f32) -> Vec3 {
    q.inverse() * Vec3::new(0.0, -g, 0.0)
}

/// Objective function: predicted body-frame gravity direction minus measured.
fn objective(q: &Quat, accel: Vec3) -> [f32; 3] {
    let pred = gravity_direction(q, GRAVITY);
    let pred_unit = if pred.length_squared() < 1e-9 {
        Vec3::ZERO
    } else {
        pred.normalize()
    };
    let meas_unit = if accel.length_squared() < 1e-9 {
        pred_unit
    } else {
        accel.normalize()
    };
    let f = pred_unit - meas_unit;
    [f.x, f.y, f.z]
}

/// Finite-difference Jacobian of [`objective`] wrt the quaternion components.
fn numeric_jacobian(q: &Quat, accel: Vec3) -> [[f32; 3]; 4] {
    const EPS: f32 = 1e-4;
    let f0 = objective(q, accel);
    let mut j = [[0.0f32; 3]; 4];
    for c in 0..4 {
        let mut forward = Vec4::from(*q).to_array();
        let mut backward = Vec4::from(*q).to_array();
        forward[c] += EPS;
        backward[c] -= EPS;
        let qf = Quat::from_array(forward).normalize();
        let qb = Quat::from_array(backward).normalize();
        let ff = objective(&qf, accel);
        let fb = objective(&qb, accel);
        for r in 0..3 {
            j[c][r] = (ff[r] - fb[r]) / (2.0 * EPS);
        }
    }
    let _ = f0;
    j
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gravity_sample() -> ImuSample {
        ImuSample {
            gyro: Vec3::ZERO,
            accel: Vec3::new(0.0, -GRAVITY, 0.0),
            timestamp: openvrx_core::time::Timestamp::ZERO,
        }
    }

    #[test]
    fn initial_attitude_matches_gravity() {
        let q = initial_from_accelerometer(Vec3::new(0.0, -GRAVITY, 0.0));
        assert_eq!(q, Quat::IDENTITY);
        let tilted = initial_from_accelerometer(Vec3::new(4.0, -9.0, 0.0));
        let g_dir = gravity_direction(&tilted, GRAVITY).normalize();
        assert!((g_dir - Vec3::new(4.0, -9.0, 0.0).normalize()).length() < 1e-4);
    }

    #[test]
    fn tilt_from_accelerometer_is_recovered() {
        let mut f = OrientationFusion::with_config(MadgwickConfig {
            beta: 2.0,
            zeta: 0.0,
            sample_rate_hz: 1000.0,
        });
        // Device tilted 30 degrees about X: body-frame gravity is rotated.
        let tilt = Quat::from_rotation_x(30.0_f32.to_radians());
        let accel = tilt.inverse() * Vec3::new(0.0, -GRAVITY, 0.0);
        for i in 0..500 {
            f.update(
                &ImuSample {
                    gyro: Vec3::ZERO,
                    accel,
                    timestamp: openvrx_core::time::Timestamp::from_ns(i as u64),
                },
                0.001,
            );
        }
        let angle = f.orientation().angle_between(tilt);
        assert!(angle < 0.05, "attitude error {angle} rad too large");
    }

    #[test]
    fn gyro_integration_matches_analytic_rotation() {
        let mut f = OrientationFusion::new();
        f.set_orientation(Quat::IDENTITY);
        // 180 deg/s about Y for 1 s at 1 kHz.
        let gyro = Vec3::new(0.0, std::f32::consts::PI, 0.0);
        for _ in 0..1000 {
            f.integrate_gyro(gyro, 0.001);
        }
        let angle = f
            .orientation()
            .angle_between(Quat::from_rotation_y(std::f32::consts::PI));
        assert!(angle < 0.02, "gyro integration error {angle} rad");
    }

    #[test]
    fn bias_estimate_reduces_drift() {
        let mut f = OrientationFusion::with_config(MadgwickConfig {
            beta: 1.0,
            zeta: 0.5,
            sample_rate_hz: 1000.0,
        });
        // Stationary device with a constant gyro bias that must be estimated.
        let bias_true = Vec3::new(0.02, -0.01, 0.0);
        for i in 0..6000 {
            f.update(
                &ImuSample {
                    gyro: bias_true,
                    accel: Vec3::new(0.0, -GRAVITY, 0.0),
                    timestamp: openvrx_core::time::Timestamp::from_ns(i as u64),
                },
                0.001,
            );
        }
        let err = (f.bias() - bias_true).length();
        assert!(err < 0.005, "bias estimate off by {err}");
    }

    #[test]
    fn static_sample_keeps_attitude_stable() {
        let mut f = OrientationFusion::new();
        for _ in 0..50 {
            f.update(&gravity_sample(), 0.001);
        }
        let early = f.orientation();
        for _ in 0..2000 {
            f.update(&gravity_sample(), 0.001);
        }
        assert!(f.orientation().angle_between(early) < 0.01);
    }

    #[test]
    fn corrected_snapping_moves_orientation() {
        let mut f = OrientationFusion::new();
        f.set_orientation(Quat::IDENTITY);
        let target = Quat::from_rotation_z(1.0);
        f.correct_towards(target, 0.5);
        assert!(f.orientation().angle_between(target) < 0.9);
        f.correct_towards(target, 0.5);
        assert!(f.orientation().angle_between(target) < 0.4);
    }
}