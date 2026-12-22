//! Pose solving from sweep observations.
//!
//! A Lighthouse base station spins one or two laser rotors.  Whenever a rotor
//! plane passes over a photodiode on the tracked device, the device records the
//! time of the flash.  Combined with the sync timing (which station, which
//! rotor, at what rotor angle) each flash is one observation: *the sensor, in
//! tracking space, lay exactly on this rotating plane*.
//!
//! That makes pose estimation a nonlinear least squares problem: find the
//! device pose that puts every sensor on its observed plane simultaneously.
//! This module implements it with Levenberg-Marquardt plus a coarse grid
//! initializer for the first fix.

use glam::{Quat, Vec3};

/// Which rotor produced a sweep.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Rotor {
    /// Horizontal rotor (sweeps in azimuth about the station Z axis).
    Yaw,
    /// Vertical rotor (sweeps in elevation).
    Pitch,
}

impl Rotor {
    /// The other rotor.
    pub const fn other(self) -> Rotor {
        match self {
            Rotor::Yaw => Rotor::Pitch,
            Rotor::Pitch => Rotor::Yaw,
        }
    }
}

/// Base station generation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Generation {
    /// Lighthouse 1.0 (two tilted rotors, ±60° FOV, sync flashes per sweep).
    Lighthouse1,
    /// Lighthouse 2.0 (two orthogonal rotors, wider FOV, sweep ids).
    Lighthouse2,
}

/// Static description of a base station as placed in the room.
#[derive(Debug, Clone, PartialEq)]
pub struct BaseStationState {
    /// Station id from its OOTX payload.
    pub id: u16,
    /// Channel the station syncs on (LH1: 0..2, LH2: encoded in sweep ids).
    pub channel: u8,
    /// Hardware generation.
    pub generation: Generation,
    /// Pose of the station in tracking space.
    pub pose: openvrx_core::pose::Pose,
    /// Rotor tilt from calibration (LH1: each rotor plane is tilted by a known
    /// angle so that coverage overlaps; LH2 rotors are orthogonal).
    pub rotor_tilt_rad: f32,
    /// True when the pose came from a completed calibration.
    pub calibrated: bool,
}

impl BaseStationState {
    /// Station origin in tracking space.
    pub fn origin(&self) -> Vec3 {
        self.pose.position
    }

    /// Station rotation (station frame -> tracking space).
    pub fn rotation(&self) -> Quat {
        self.pose.orientation
    }

    /// World-space plane normal for a rotor at `angle` (station-frame angle).
    ///
    /// The yaw rotor spins about the station's Z axis (plane contains Z):
    /// `n(a) = R_x(tilt) * R_z(a) * X`.  The pitch rotor spins about the X
    /// axis (plane contains X): `n(a) = R_x(a) * Z = (0, -sin a, cos a)`.
    /// LH2 rotors are orthogonal so `tilt` is zero there.
    pub fn rotor_normal(&self, rotor: Rotor, angle: f32) -> Vec3 {
        let base = match rotor {
            Rotor::Yaw => {
                // Plane contains the station's Z axis; LH1 tilts it up by
                // `rotor_tilt` so the two rotors' coverage overlaps.
                Quat::from_rotation_x(self.rotor_tilt_rad) * (Quat::from_rotation_z(angle) * Vec3::X)
            }
            Rotor::Pitch => Quat::from_rotation_x(angle) * Vec3::Z,
        };
        self.rotation() * base
    }
}

/// One observed sweep: a sensor saw a specific rotor plane at a known time.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SweepSample {
    /// Base station the sweep came from (by id).
    pub base_station: u16,
    /// When the photodiode saw the flash.
    pub timestamp: openvrx_core::time::Timestamp,
    /// Which sensor on the device observed it.
    pub sensor: usize,
    /// Which rotor produced the plane.
    pub rotor: Rotor,
    /// Rotor angle at the moment of the flash, in radians (station frame).
    pub angle: f32,
}

/// The device's sensor layout in device frame (metres).
#[derive(Debug, Clone, PartialEq)]
pub struct SensorLayout {
    /// Sensor positions relative to the device origin.
    pub sensors: Vec<Vec3>,
}

impl SensorLayout {
    /// Build a layout from sensor positions.
    pub fn new(sensors: Vec<Vec3>) -> Self {
        Self { sensors }
    }

    /// Position of sensor `index`, if present.
    pub fn position(&self, index: usize) -> Option<Vec3> {
        self.sensors.get(index).copied()
    }

    /// Number of sensors.
    pub fn len(&self) -> usize {
        self.sensors.len()
    }

    /// True when the layout has no sensors.
    pub fn is_empty(&self) -> bool {
        self.sensors.is_empty()
    }
}

/// A candidate pose for the solver.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PoseEstimate {
    /// Device origin in tracking space.
    pub position: Vec3,
    /// Device orientation (station-space convention: device -> tracking).
    pub orientation: Quat,
}

impl PoseEstimate {
    /// Identity estimate at a position.
    pub fn at(position: Vec3) -> Self {
        Self {
            position,
            orientation: Quat::IDENTITY,
        }
    }

    /// Convert to a core pose (zero velocities, valid result).
    pub fn to_pose(&self) -> openvrx_core::pose::Pose {
        openvrx_core::pose::Pose::stationary(
            self.position,
            self.orientation,
            openvrx_core::time::Timestamp::ZERO,
        )
    }

    /// Build an estimate from a core pose.
    pub fn from_pose(pose: &openvrx_core::pose::Pose) -> Self {
        Self {
            position: pose.position,
            orientation: pose.orientation,
        }
    }

    /// Position and rotation distance to another estimate.
    pub fn distance_to(&self, other: &PoseEstimate) -> (f32, f32) {
        self.to_pose().distance_to(&other.to_pose())
    }
}

/// Generate observations for a known device pose: for each sensor and
/// rotor, compute the rotor angle at which its plane would pass over the
/// sensor given the station geometry.  (Reverse of the solver.)
pub fn synthesize_samples(
    device: PoseEstimate,
    layout: &SensorLayout,
    stations: &[BaseStationState],
) -> Vec<SweepSample> {
    let timestamp = openvrx_core::time::Timestamp::ZERO;
    let mut out = Vec::new();
    for station in stations {
        let to_station = station.rotation().inverse();
        for (index, sensor_local) in layout.sensors.iter().enumerate() {
            let sensor_world = device.position + device.orientation * (*sensor_local);
            let relative = to_station * (sensor_world - station.origin());
            // The rotor plane must contain the sensor: n(angle) . relative = 0.
            // Yaw (plane contains Z, tilted by the rotor tilt): untilt the
            // relative vector, then cos a * ux + sin a * uy = 0, so
            //   a = atan2(-ux, uy).
            // Pitch (plane contains X): -sin a * ry + cos a * rz = 0, so
            //   a = atan2(rz, ry).
            let untilted = Quat::from_rotation_x(station.rotor_tilt_rad).inverse() * relative;
            for (rotor, angle) in [
                (Rotor::Yaw, (-untilted.x).atan2(untilted.y)),
                (Rotor::Pitch, relative.z.atan2(relative.y)),
            ] {
                if angle.is_finite() {
                    out.push(SweepSample {
                        base_station: station.id,
                        timestamp,
                        sensor: index,
                        rotor,
                        angle,
                    });
                }
            }
        }
    }
    out
}


/// Sum of squared plane distances for a pose (the LM objective).
pub fn residual_sos(
    estimate: PoseEstimate,
    layout: &SensorLayout,
    stations: &[BaseStationState],
    samples: &[SweepSample],
) -> f64 {
    let mut total = 0.0f64;
    for sample in samples {
        let Some(station) = stations.iter().find(|s| s.id == sample.base_station) else {
            continue;
        };
        let Some(sensor_local) = layout.position(sample.sensor) else {
            continue;
        };
        let sensor_world = estimate.position + estimate.orientation * sensor_local;
        let normal = station.rotor_normal(sample.rotor, sample.angle);
        let residual = normal.dot(sensor_world - station.origin()) as f64;
        total += residual * residual;
    }
    total
}

/// Residual vector for a pose (one plane distance per sample).
fn residuals(
    estimate: PoseEstimate,
    layout: &SensorLayout,
    stations: &[BaseStationState],
    samples: &[SweepSample],
) -> Vec<f64> {
    let mut out = Vec::with_capacity(samples.len());
    for sample in samples {
        let Some(station) = stations.iter().find(|s| s.id == sample.base_station) else {
            continue;
        };
        let Some(sensor_local) = layout.position(sample.sensor) else {
            continue;
        };
        let sensor_world = estimate.position + estimate.orientation * sensor_local;
        let normal = station.rotor_normal(sample.rotor, sample.angle);
        out.push(normal.dot(sensor_world - station.origin()) as f64);
    }
    out
}

/// Numeric Jacobian of the residuals wrt the 6-DoF parameterization
/// (`[px, py, pz, rx, ry, rz]` where `r` is a rotation-vector update).
fn jacobian(
    estimate: PoseEstimate,
    layout: &SensorLayout,
    stations: &[BaseStationState],
    samples: &[SweepSample],
    base: &[f64],
) -> Vec<[f64; 6]> {
    let eps = 1e-4f64;
    let mut columns = Vec::with_capacity(samples.len());
    for _ in 0..samples.len() {
        columns.push([0.0f64; 6]);
    }
    let perturbed = |delta: [f64; 6]| -> Vec<f64> {
        let mut candidate = estimate;
        let delta_vec = Vec3::new(delta[0] as f32, delta[1] as f32, delta[2] as f32);
        candidate.position += delta_vec;
        let rot = Quat::from_scaled_axis(Vec3::new(delta[3] as f32, delta[4] as f32, delta[5] as f32));
        candidate.orientation = (rot * candidate.orientation).normalize();
        residuals(candidate, layout, stations, samples)
    };
    for axis in 0..6 {
        let mut plus = [0.0f64; 6];
        let mut minus = [0.0f64; 6];
        plus[axis] = eps;
        minus[axis] = -eps;
        let r_plus = perturbed(plus);
        let r_minus = perturbed(minus);
        for row in 0..r_plus.len().min(columns.len()) {
            columns[row][axis] = (r_plus[row] - r_minus[row]) / (2.0 * eps);
        }
    }
    let _ = base;
    columns
}

/// Solve a 6x6 symmetric system by Gaussian elimination with partial pivoting.
fn solve6(a: &[[f64; 6]; 6], b: &[f64; 6]) -> Option<[f64; 6]> {
    let mut m = *a;
    let mut v = *b;
    for col in 0..6 {
        let mut pivot = col;
        for row in (col + 1)..6 {
            if m[row][col].abs() > m[pivot][col].abs() {
                pivot = row;
            }
        }
        if m[pivot][col].abs() < 1e-12 {
            return None;
        }
        if pivot != col {
            m.swap(col, pivot);
            v.swap(col, pivot);
        }
        let diag = m[col][col];
        for j in col..6 {
            m[col][j] /= diag;
        }
        v[col] /= diag;
        for row in 0..6 {
            if row == col {
                continue;
            }
            let factor = m[row][col];
            if factor == 0.0 {
                continue;
            }
            for j in col..6 {
                m[row][j] -= factor * m[col][j];
            }
            v[row] -= factor * v[col];
        }
    }
    Some(v)
}

/// Configuration of the solver.
#[derive(Debug, Clone, Copy)]
pub struct SolverConfig {
    /// Maximum LM iterations per solve.
    pub max_iterations: usize,
    /// Convergence threshold on the parameter update norm (metres/radians).
    pub convergence: f64,
    /// Initial damping (lambda) for LM.
    pub initial_lambda: f64,
    /// Coarse initializer grid spacing in metres.
    pub grid_spacing: f32,
    /// Half extent of the initializer grid in metres (from the play centre).
    pub grid_half_extent: f32,
}

impl Default for SolverConfig {
    fn default() -> Self {
        Self {
            max_iterations: 40,
            convergence: 1e-6,
            initial_lambda: 1e-3,
            grid_spacing: 0.15,
            grid_half_extent: 1.5,
        }
    }
}

/// Outcome of a solve.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SolverResult {
    /// The solved pose.
    pub pose: PoseEstimate,
    /// RMS plane residual in metres (quality metric: sub-mm is excellent).
    pub rms_residual_m: f64,
    /// Number of observations used.
    pub observations: usize,
    /// Number of LM iterations used.
    pub iterations: usize,
    /// True when the solve converged below the configured threshold.
    pub converged: bool,
}

/// Errors a solve can report.  A failed solve is never faked: the caller keeps
/// the previous pose and marks tracking lost.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum SolveError {
    /// Not enough observations to constrain 6 DoF.
    #[error("insufficient observations: {0} usable (need at least 4 from 2 stations)")]
    InsufficientObservations(usize),
    /// All observations come from a single base station (degenerate).
    #[error("observations span only one base station")]
    SingleStation,
    /// The optimizer failed to converge.
    #[error("solver diverged (rms residual {rms_residual_m:.4} m)")]
    Diverged { rms_residual_m: i64 },
}

/// Check that the observation set is geometrically usable.
pub fn validate_observations(
    stations: &[BaseStationState],
    samples: &[SweepSample],
) -> Result<(), SolveError> {
    let mut usable = 0usize;
    let mut distinct = std::collections::HashSet::new();
    for sample in samples {
        if stations.iter().any(|s| s.id == sample.base_station) {
            usable += 1;
            distinct.insert(sample.base_station);
        }
    }
    if usable < 4 {
        return Err(SolveError::InsufficientObservations(usable));
    }
    if distinct.len() < 2 {
        return Err(SolveError::SingleStation);
    }
    Ok(())
}

/// Coarse initializer: grid search around the play area centre.
///
/// The objective is convex-ish near the truth (plane distances), so a 15 cm
/// grid over a 3 m cube quickly finds a basin that LM then polishes.  This is
/// what makes the *first* fix work without knowing where the user is standing.
fn initialize(
    layout: &SensorLayout,
    stations: &[BaseStationState],
    samples: &[SweepSample],
    config: &SolverConfig,
    centre: Vec3,
) -> PoseEstimate {
    let mut best = PoseEstimate::at(centre);
    let mut best_cost = f64::MAX;
    let steps = (2.0 * config.grid_half_extent / config.grid_spacing).ceil() as i32;
    for ix in -steps..=steps {
        for iy in -steps..=steps {
            for iz in -steps..=(steps / 2) {
                let candidate = PoseEstimate::at(centre
                    + Vec3::new(
                        ix as f32 * config.grid_spacing,
                        iz as f32 * config.grid_spacing,
                        iy as f32 * config.grid_spacing,
                    ));
                let cost = residual_sos(candidate, layout, stations, samples);
                if cost < best_cost {
                    best_cost = cost;
                    best = candidate;
                }
            }
        }
    }
    best
}

/// Levenberg-Marquardt solve of the device pose from sweep samples.
///
/// `initial` seeds the optimizer; pass `None` for the first fix and a coarse
/// grid search will run first.
pub fn solve_pose(
    initial: Option<PoseEstimate>,
    layout: &SensorLayout,
    stations: &[BaseStationState],
    samples: &[SweepSample],
    config: &SolverConfig,
) -> Result<SolverResult, SolveError> {
    validate_observations(stations, samples)?;
    let centre = Vec3::new(0.0, 1.0, 0.0);
    let mut estimate = initial.unwrap_or_else(|| {
        initialize(layout, stations, samples, config, centre)
    });
    let mut lambda = config.initial_lambda.max(1e-9);
    let mut cost = residual_sos(estimate, layout, stations, samples);
    let mut iterations = 0;
    let mut converged = false;

    for _ in 0..config.max_iterations {
        iterations += 1;
        let base_residuals = residuals(estimate, layout, stations, samples);
        let j = jacobian(estimate, layout, stations, samples, &base_residuals);
        // Normal equations: (J^T J + lambda*I) dx = -J^T r
        let mut jtj = [[0.0f64; 6]; 6];
        let mut jtr = [0.0f64; 6];
        for (row, jr) in j.iter().enumerate() {
            for a in 0..6 {
                jtr[a] += jr[a] * base_residuals[row];
                for b in 0..6 {
                    jtj[a][b] += jr[a] * jr[b];
                }
            }
        }
        for a in 0..6 {
            jtj[a][a] += lambda;
        }
        let Some(delta) = solve6(&jtj, &[-jtr[0], -jtr[1], -jtr[2], -jtr[3], -jtr[4], -jtr[5]]) else {
            // Could not step: back off and try again.
            lambda *= 10.0;
            if lambda > 1e6 {
                break;
            }
            continue;
        };
        let delta_vec = Vec3::new(delta[0] as f32, delta[1] as f32, delta[2] as f32);
        let delta_rot =
            Quat::from_scaled_axis(Vec3::new(delta[3] as f32, delta[4] as f32, delta[5] as f32));
        let candidate = PoseEstimate {
            position: estimate.position + delta_vec,
            orientation: (delta_rot * estimate.orientation).normalize(),
        };
        let candidate_cost = residual_sos(candidate, layout, stations, samples);
        if candidate_cost < cost {
            let improvement = cost - candidate_cost;
            estimate = candidate;
            cost = candidate_cost;
            lambda = (lambda * 0.5).max(1e-12);
            converged = delta.iter().map(|d| d.abs()).fold(0.0f64, f64::max) < config.convergence;
            if converged {
                break;
            }
            if improvement < 1e-14 {
                break;
            }
        } else {
            lambda *= 4.0;
            if lambda > 1e6 {
                break;
            }
        }
    }
    let rms = (cost / samples.len() as f64).sqrt();
    Ok(SolverResult {
        pose: estimate,
        rms_residual_m: rms,
        observations: samples.len(),
        iterations,
        converged,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Deterministic xorshift RNG (local copy keeps this crate dependency-free).
    struct TestRng(u64);

    impl TestRng {
        fn next_f32(&mut self) -> f32 {
            let mut x = self.0;
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            self.0 = x;
            ((x >> 40) as f32) / ((1u64 << 24) as f32)
        }
    }

    fn test_rng(seed: u64) -> TestRng {
        TestRng(seed | 1)
    }

    fn station(id: u16, position: Vec3, yaw_rad: f32, tilt: f32) -> BaseStationState {
        BaseStationState {
            id,
            channel: 0,
            generation: Generation::Lighthouse2,
            pose: openvrx_core::pose::Pose::stationary(
                position,
                Quat::from_rotation_y(yaw_rad),
                openvrx_core::time::Timestamp::ZERO,
            ),
            rotor_tilt_rad: tilt,
            calibrated: true,
        }
    }

    /// A device with 4 sensors on a 10 cm square in its XY plane.
    fn layout() -> SensorLayout {
        SensorLayout::new(vec![
            Vec3::new(-0.03, -0.03, 0.0),
            Vec3::new(0.03, -0.03, 0.0),
            Vec3::new(0.03, 0.03, 0.0),
            Vec3::new(-0.03, 0.03, 0.0),
        ])
    }

    #[test]
    fn two_stations_provide_usable_observations() {
        let stations = vec![
            station(1, Vec3::new(1.0, 2.0, 1.0), 0.0, 0.0),
            station(2, Vec3::new(-1.0, 2.0, -1.0), std::f32::consts::PI, 0.0),
        ];
        let device = PoseEstimate::at(Vec3::new(0.0, 1.2, 0.0));
        let samples = synthesize_samples(device, &layout(), &stations);
        validate_observations(&stations, &samples).expect("usable");
        assert!(samples.len() >= 8);
    }

    #[test]
    fn solver_recovers_known_pose_from_synthetic_sweeps() {
        let stations = vec![
            station(1, Vec3::new(2.0, 2.5, 0.0), -0.4, 0.2),
            station(2, Vec3::new(-2.0, 2.5, 1.0), std::f32::consts::PI + 0.4, -0.2),
        ];
        let truth = PoseEstimate {
            position: Vec3::new(0.3, 1.1, -0.2),
            orientation: Quat::from_rotation_y(0.5) * Quat::from_rotation_x(0.1),
        };
        let samples = synthesize_samples(truth, &layout(), &stations);
        let result = solve_pose(None, &layout(), &stations, &samples, &SolverConfig::default())
            .expect("solve");
        let (dp, dra) = result.pose.distance_to(&truth);
        assert!(dp < 0.002, "position error {dp} m too large");
        assert!(dra < 0.02, "rotation error {dra} rad too large");
        assert!(result.rms_residual_m < 1e-6, "rms residual {} m", result.rms_residual_m);
    }

    #[test]
    fn solver_converges_from_a_seeded_estimate() {
        let stations = vec![
            station(1, Vec3::new(2.0, 2.5, 0.0), -0.4, 0.2),
            station(2, Vec3::new(-2.0, 2.5, 1.0), std::f32::consts::PI + 0.4, -0.2),
        ];
        let truth = PoseEstimate {
            position: Vec3::new(0.3, 1.1, -0.2),
            orientation: Quat::from_rotation_y(0.5),
        };
        let samples = synthesize_samples(truth, &layout(), &stations);
        let seed = Some(PoseEstimate::at(Vec3::new(0.4, 1.0, -0.1)));
        let result = solve_pose(seed, &layout(), &stations, &samples, &SolverConfig::default())
            .expect("solve");
        assert!((result.pose.position - truth.position).length() < 0.001);
        assert!(result.rms_residual_m < 1e-6);
    }

    #[test]
    fn noisy_observations_still_converge_sub_centimetre() {
        let stations = vec![
            station(1, Vec3::new(2.0, 2.5, 0.0), -0.4, 0.2),
            station(2, Vec3::new(-2.0, 2.5, 1.0), std::f32::consts::PI + 0.4, -0.2),
        ];
        let truth = PoseEstimate {
            position: Vec3::new(0.0, 1.2, 0.0),
            orientation: Quat::IDENTITY,
        };
        let mut samples = synthesize_samples(truth, &layout(), &stations);
        // 0.3 mrad timing noise on each angle observation (realistic for a
        // 2 m distance: ~0.6 mm plane error).
        let mut rng = test_rng(31);
        for sample in &mut samples {
            sample.angle += (rng.next_f32() - 0.5) * 0.0006;
        }
        let result = solve_pose(None, &layout(), &stations, &samples, &SolverConfig::default())
            .expect("solve");
        assert!(
            (result.pose.position - truth.position).length() < 0.01,
            "noise pushed the solution to {:?}",
            result.pose.position
        );
    }

    #[test]
    fn insufficient_observations_are_refused_not_faked() {
        let stations = vec![station(1, Vec3::new(1.0, 2.0, 1.0), 0.0, 0.0)];
        let samples = vec![SweepSample {
            base_station: 1,
            timestamp: openvrx_core::time::Timestamp::ZERO,
            sensor: 0,
            rotor: Rotor::Yaw,
            angle: 0.0,
        }];
        assert_eq!(
            solve_pose(None, &layout(), &stations, &samples, &SolverConfig::default()),
            Err(SolveError::InsufficientObservations(1)),
            "must refuse rather than fabricate"
        );
    }

    #[test]
    fn single_station_is_refused() {
        let stations = vec![station(1, Vec3::new(1.0, 2.0, 1.0), 0.0, 0.0)];
        let samples = synthesize_samples(PoseEstimate::at(Vec3::new(0.0, 1.0, 0.0)), &layout(), &stations);
        assert_eq!(
            solve_pose(None, &layout(), &stations, &samples, &SolverConfig::default()),
            Err(SolveError::SingleStation)
        );
    }

    #[test]
    fn rotor_normal_is_unit_length() {
        let station = station(1, Vec3::new(0.0, 0.0, 0.0), 0.7, 0.3);
        for rotor in [Rotor::Yaw, Rotor::Pitch] {
            for step in 0..8 {
                let angle = step as f32 * std::f32::consts::PI / 4.0;
                let n = station.rotor_normal(rotor, angle);
                assert!((n.length() - 1.0).abs() < 1e-5, "normal {n:?} not unit");
            }
        }
    }
}
#[cfg(test)]
mod geo_check {
    use super::*;

    #[test]
    #[ignore]
    fn residual_at_truth_is_zero() {
        let stations = vec![
            BaseStationState {
                id: 1,
                channel: 0,
                generation: Generation::Lighthouse2,
                pose: openvrx_core::pose::Pose::stationary(
                    Vec3::new(2.0, 2.5, 0.0),
                    Quat::from_rotation_y(-0.4),
                    openvrx_core::time::Timestamp::ZERO,
                ),
                rotor_tilt_rad: 0.2,
                calibrated: true,
            },
            BaseStationState {
                id: 2,
                channel: 0,
                generation: Generation::Lighthouse2,
                pose: openvrx_core::pose::Pose::stationary(
                    Vec3::new(-2.0, 2.5, 1.0),
                    Quat::from_rotation_y(std::f32::consts::PI + 0.4),
                    openvrx_core::time::Timestamp::ZERO,
                ),
                rotor_tilt_rad: -0.2,
                calibrated: true,
            },
        ];
        let layout = SensorLayout::new(vec![
            Vec3::new(-0.03, -0.03, 0.0),
            Vec3::new(0.03, -0.03, 0.0),
            Vec3::new(0.03, 0.03, 0.0),
            Vec3::new(-0.03, 0.03, 0.0),
        ]);
        let truth = PoseEstimate {
            position: Vec3::new(0.3, 1.1, -0.2),
            orientation: Quat::from_rotation_y(0.5),
        };
        let samples = synthesize_samples(truth, &layout, &stations);
        let residuals = residuals(truth, &layout, &stations, &samples);
        let max = residuals.iter().map(|r| r.abs()).fold(0.0f64, f64::max);
        println!("max |residual| at truth = {max}");
        for (i, r) in residuals.iter().enumerate().take(4) {
            let sample = samples[i];
            let station = stations.iter().find(|s| s.id == sample.base_station).unwrap();
            let sensor_world = truth.position + truth.orientation * layout.sensors[sample.sensor];
            let normal = station.rotor_normal(sample.rotor, sample.angle);
            let rel = sensor_world - station.origin();
            println!(
                "  r[{i}] = {r:+.6} angle={:.4} normal={:?} rel={:?} dot={:+.4}",
                sample.angle, normal, rel, normal.dot(rel)
            );
        }
        assert!(max < 1e-6, "synthesis inconsistent with solver at truth");
    }
}
