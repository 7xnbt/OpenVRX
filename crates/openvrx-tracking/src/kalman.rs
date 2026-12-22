//! A small, dependency-free Kalman filter for pose tracking.
//!
//! The default state per axis is `[p, v]` (constant velocity).  The transition
//! and process-noise matrices are re-derived from `dt` on every predict step,
//! which is what makes the filter correct when measurements arrive late (a fast
//! controller at 500 Hz versus a starved inside-out camera).
//!
//! The covariance update uses the Joseph form so `P` stays symmetric positive
//! definite even under aggressive noise tuning.

/// A fixed size column vector.
///
/// (Named `Vec` for brevity inside this module; the std `Vec` is reachable
/// through the `StdVec` alias defined above.)
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Vec<const N: usize>(pub [f32; N]);

impl<const N: usize> Vec<N> {
    /// Zero vector.
    pub fn zero() -> Self {
        Self([0.0; N])
    }
    /// Element-wise sum of two vectors.
    pub fn add_vec(self, other: Vec<N>) -> Vec<N> {
        let mut out = self;
        for i in 0..N {
            out.0[i] += other.0[i];
        }
        out
    }
    /// Euclidean norm.
    pub fn norm(self) -> f32 {
        self.0.iter().map(|v| v * v).sum::<f32>().sqrt()
    }
    /// Read a channel.
    pub fn get(self, i: usize) -> f32 {
        self.0[i]
    }
}

/// A fixed size matrix stored row major.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Mat<const N: usize>(pub [[f32; N]; N]);

impl<const N: usize> Mat<N> {
    /// Zero matrix.
    pub fn zero() -> Self {
        Self([[0.0; N]; N])
    }
    /// Identity matrix.
    pub fn identity() -> Self {
        let mut m = Self::zero();
        for i in 0..N {
            m.0[i][i] = 1.0;
        }
        m
    }
    /// Uniform diagonal.
    pub fn diag(v: f32) -> Self {
        let mut m = Self::zero();
        for i in 0..N {
            m.0[i][i] = v;
        }
        m
    }
    /// Matrix multiply.
    pub fn mul(self, other: Mat<N>) -> Mat<N> {
        let mut out = Mat::zero();
        for i in 0..N {
            for j in 0..N {
                let mut acc = 0.0;
                for k in 0..N {
                    acc += self.0[i][k] * other.0[k][j];
                }
                out.0[i][j] = acc;
            }
        }
        out
    }
    /// Multiply by a column vector.
    pub fn mul_vec(self, v: Vec<N>) -> Vec<N> {
        let mut out = Vec::zero();
        for i in 0..N {
            let mut acc = 0.0;
            for j in 0..N {
                acc += self.0[i][j] * v.0[j];
            }
            out.0[i] = acc;
        }
        out
    }
    /// Transpose.
    pub fn transpose(self) -> Mat<N> {
        let mut out = Self::zero();
        for i in 0..N {
            for j in 0..N {
                out.0[i][j] = self.0[j][i];
            }
        }
        out
    }
    /// Add two matrices.
    pub fn add(self, other: Mat<N>) -> Mat<N> {
        let mut out = self;
        for i in 0..N {
            for j in 0..N {
                out.0[i][j] += other.0[i][j];
            }
        }
        out
    }
    /// Subtract two matrices.
    pub fn sub(self, other: Mat<N>) -> Mat<N> {
        let mut out = self;
        for i in 0..N {
            for j in 0..N {
                out.0[i][j] -= other.0[i][j];
            }
        }
        out
    }
    /// Uniform scale.
    pub fn scale(self, s: f32) -> Mat<N> {
        let mut out = self;
        for i in 0..N {
            for j in 0..N {
                out.0[i][j] *= s;
            }
        }
        out
    }
    /// Invert via Gauss-Jordan with partial pivoting.  Returns `None` when the
    /// matrix is numerically singular (a real possibility when a filter is
    /// starved of measurements and `P` becomes rank deficient).
    pub fn invert(self) -> Option<Mat<N>> {
        let mut a = self;
        let mut inv = Mat::identity();
        for col in 0..N {
            let mut pivot = col;
            let mut best = a.0[col][col].abs();
            for row in (col + 1)..N {
                if a.0[row][col].abs() > best {
                    best = a.0[row][col].abs();
                    pivot = row;
                }
            }
            if best < 1e-12 {
                return None;
            }
            if pivot != col {
                let tmp = a.0[col];
                a.0[col] = a.0[pivot];
                a.0[pivot] = tmp;
                let tmp = inv.0[col];
                inv.0[col] = inv.0[pivot];
                inv.0[pivot] = tmp;
            }
            let diag = a.0[col][col];
            for j in 0..N {
                a.0[col][j] /= diag;
                inv.0[col][j] /= diag;
            }
            for row in 0..N {
                if row == col {
                    continue;
                }
                let factor = a.0[row][col];
                if factor == 0.0 {
                    continue;
                }
                for j in 0..N {
                    a.0[row][j] -= factor * a.0[col][j];
                    inv.0[row][j] -= factor * inv.0[col][j];
                }
            }
        }
        Some(inv)
    }
}

/// Widen (or truncate) a `S`x`S` matrix into the `N`x`N` shape a concrete
/// filter needs, zero-filling the remainder.  The model matrices are authored
/// for fixed sizes (2 for velocity, 3 for acceleration) and instantiated for a
/// generic `N` here.
fn widen<const N: usize, const S: usize>(m: Mat<S>) -> Mat<N> {
    let mut out = Mat::<N>::zero();
    for i in 0..N.min(S) {
        for j in 0..N.min(S) {
            out.0[i][j] = m.0[i][j];
        }
    }
    out
}

/// State transition for the constant-velocity model (`[p, v]`) and timestep `dt`.
pub fn velocity_transition(dt: f32) -> Mat<2> {
    let dt = dt.max(0.0);
    Mat([[1.0, dt], [0.0, 1.0]])
}

/// Discretized process noise for continuous white acceleration of spectral
/// density `q`: the standard Brownian-motion discretization
/// `Q = q * [[dt^3/3, dt^2/2], [dt^2/2, dt]]`.
pub fn velocity_process_noise(q: f32, dt: f32) -> Mat<2> {
    let dt = dt.max(0.0);
    let dt2 = dt * dt;
    let dt3 = dt2 * dt;
    Mat([[q * dt3 / 3.0, q * dt2 / 2.0], [q * dt2 / 2.0, q * dt]])
}

/// State transition for the constant-acceleration model (`[p, v, a]`).
pub fn acceleration_transition(dt: f32) -> Mat<3> {
    let dt = dt.max(0.0);
    Mat([
        [1.0, dt, dt * dt / 2.0],
        [0.0, 1.0, dt],
        [0.0, 0.0, 1.0],
    ])
}

/// Discretized process noise for the constant-acceleration model.
pub fn acceleration_process_noise(q: f32, dt: f32) -> Mat<3> {
    let dt = dt.max(0.0);
    let (dt2, dt3, dt4, dt5) = (dt * dt, dt * dt * dt, dt.powi(4), dt.powi(5));
    Mat([
        [q * dt5 / 20.0, q * dt4 / 8.0, q * dt3 / 6.0],
        [q * dt4 / 8.0, q * dt3 / 3.0, q * dt2 / 2.0],
        [q * dt3 / 6.0, q * dt2 / 2.0, q * dt],
    ])
}

/// Which motion model the filter assumes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MotionModel {
    /// State `[p, v]`; robust default.
    ConstantVelocity,
    /// State `[p, v, a]`; better for fast hand motion, noisier velocity.
    ConstantAcceleration,
}

/// Kalman filter with `N` state channels and `N` measurement channels.
///
/// The measurement matrix `H` maps state -> measurement space; a plain
/// position axis uses `H = [[1, 0], [0, 0]]` (position measured, velocity
/// never "measured" directly).
#[derive(Debug, Clone)]
pub struct Kalman<const N: usize> {
    state: Vec<N>,
    covariance: Mat<N>,
    process_spectral_density: f32,
    measurement_noise: Mat<N>,
    h: Mat<N>,
    model: MotionModel,
    last_innovation: Vec<N>,
    last_mahalanobis: f32,
    updated: bool,
    /// Prediction steps performed since the last measurement (diagnostics).
    predictions_since_update: u32,
}

impl<const N: usize> Kalman<N> {
    /// Build a filter for the given motion model.
    ///
    /// * `process_spectral_density` (`q`) — modelled acceleration noise
    ///   magnitude; higher tracks fast motion better, higher noise sensitivity.
    /// * `measurement_noise` — `R`, per-axis measurement variance.
    pub fn new(
        model: MotionModel,
        process_spectral_density: f32,
        h: Mat<N>,
        measurement_noise: Mat<N>,
    ) -> Self {
        Self {
            state: Vec::zero(),
            // A generous initial covariance makes the filter converge from any
            // first measurement instead of pretending it knows where it is.
            covariance: Mat::<N>::diag(1.0),
            process_spectral_density,
            measurement_noise,
            h,
            model,
            last_innovation: Vec::<N>::zero(),
            last_mahalanobis: 0.0,
            updated: false,
            predictions_since_update: 0,
        }
    }

    /// Current state estimate.
    pub fn state(&self) -> Vec<N> {
        self.state
    }

    /// Variance per state channel.
    pub fn variance(&self) -> [f32; N] {
        let mut out = [0.0; N];
        for i in 0..N {
            out[i] = self.covariance.0[i][i];
        }
        out
    }

    /// Last innovation vector (`z - H x`).
    pub fn last_innovation(&self) -> Vec<N> {
        self.last_innovation
    }

    /// Mahalanobis distance of the most recent update (outlier statistic).
    pub fn last_mahalanobis(&self) -> f32 {
        self.last_mahalanobis
    }

    /// True once a measurement has been incorporated.
    pub fn is_initialized(&self) -> bool {
        self.updated
    }

    /// Reset the filter (device re-acquired, tracking references moved).
    pub fn reset(&mut self) {
        self.state = Vec::zero();
        self.covariance = Mat::<N>::diag(1.0);
        self.updated = false;
        self.last_mahalanobis = 0.0;
        self.last_innovation = Vec::zero();
        self.predictions_since_update = 0;
    }

    /// Number of predictions since the last measurement.
    pub fn predictions_since_update(&self) -> u32 {
        self.predictions_since_update
    }

    /// The transition matrix for `dt` under the configured motion model.
    fn transition(&self, dt: f32) -> Mat<N> {
        match self.model {
            MotionModel::ConstantVelocity => widen::<N, 2>(velocity_transition(dt)),
            MotionModel::ConstantAcceleration => widen::<N, 3>(acceleration_transition(dt)),
        }
    }

    /// The process noise matrix for `dt` under the configured motion model.
    fn process_noise(&self, dt: f32) -> Mat<N> {
        match self.model {
            MotionModel::ConstantVelocity => {
                widen::<N, 2>(velocity_process_noise(self.process_spectral_density, dt))
            }
            MotionModel::ConstantAcceleration => {
                widen::<N, 3>(acceleration_process_noise(self.process_spectral_density, dt))
            }
        }
    }

    /// Predict the state forward by `dt` seconds and inflate the covariance by
    /// the number of missed updates (a starved camera and a 500 Hz tracker get
    /// the same code path, just different `dt`).
    pub fn predict(&mut self, dt: f32) {
        if !self.updated {
            return;
        }
        let dt = dt.max(0.0);
        let f = self.transition(dt);
        self.state = f.mul_vec(self.state);
        let cov = self.covariance;
        self.covariance = f.mul(cov).mul(f.transpose()).add(self.process_noise(dt));
        self.predictions_since_update += 1;
    }

    /// Incorporate a measurement.  Returns the (non-negative) Mahalanobis
    /// distance of the residual; `f32::INFINITY` means the update was refused
    /// because the innovation covariance was singular.
    pub fn update(&mut self, z: Vec<N>) -> f32 {
        let predicted = self.h.mul_vec(self.state);
        let mut residual = Vec::<N>::zero();
        for i in 0..N {
            residual.0[i] = z.0[i] - predicted.0[i];
        }

        // S = H P H^T + R   (N x N)
        let mut s = Mat::<N>::zero();
        for i in 0..N {
            for j in 0..N {
                let mut acc = 0.0;
                for k in 0..N {
                    let mut row = 0.0;
                    for l in 0..N {
                        row += self.h.0[i][l] * self.covariance.0[l][k];
                    }
                    acc += row * self.h.0[j][k];
                }
                s.0[i][j] = acc;
            }
        }
        for i in 0..N {
            s.0[i][i] += self.measurement_noise.0[i][i];
        }
        let s_inv = match s.invert() {
            Some(m) => m,
            None => {
                // Refuse the measurement rather than poison the state: this is
                // a hard failure, never a silent fallback to a fake value.
                tracing::debug!("kalman update refused: innovation covariance is singular");
                return f32::INFINITY;
            }
        };

        // K = P H^T S^-1   (N x N)
        let mut k = Mat::<N>::zero();
        for i in 0..N {
            // P H^T row i is [sum_l P[i][l] H[j][l] for each j]
            let mut ph = [0.0f32; N];
            for j in 0..N {
                let mut acc = 0.0;
                for l in 0..N {
                    acc += self.covariance.0[i][l] * self.h.0[j][l];
                }
                ph[j] = acc;
            }
            for j in 0..N {
                let mut acc = 0.0;
                for l in 0..N {
                    acc += ph[l] * s_inv.0[l][j];
                }
                k.0[i][j] = acc;
            }
        }

        // d^2 = r^T S^-1 r
        let mut d2 = 0.0;
        for i in 0..N {
            for j in 0..N {
                d2 += residual.0[i] * s_inv.0[i][j] * residual.0[j];
            }
        }

        // Joseph update keeps P symmetric positive definite numerically.
        let a = {
            let mut a = Mat::<N>::identity();
            for i in 0..N {
                for j in 0..N {
                    let mut kh = 0.0;
                    for m in 0..N {
                        kh += k.0[i][m] * self.h.0[m][j];
                    }
                    a.0[i][j] -= kh;
                }
            }
            a
        };
        let p = self.covariance;
        let mut new_p = a.mul(p).mul(a.transpose());
        for i in 0..N {
            for j in 0..N {
                let mut acc = 0.0;
                for m in 0..N {
                    acc += k.0[i][m] * self.measurement_noise.0[m][m] * k.0[j][m];
                }
                new_p.0[i][j] += acc;
            }
        }
        // Symmetrize.
        for i in 0..N {
            for j in (i + 1)..N {
                let avg = (new_p.0[i][j] + new_p.0[j][i]) * 0.5;
                new_p.0[i][j] = avg;
                new_p.0[j][i] = avg;
            }
        }

        self.covariance = new_p;
        self.state = self.state.add_vec(k.mul_vec(residual));
        self.last_innovation = residual;
        self.last_mahalanobis = d2.max(0.0).sqrt();
        self.updated = true;
        self.predictions_since_update = 0;
        self.last_mahalanobis
    }
}

/// Convenience per-axis Kalman filter measuring `[p, v]` (identity `H`), the
/// shape used by 3-DoF-per-axis position filtering in [`crate::pipeline`].
pub type AxisKalman = Kalman<2>;

/// Build a per-axis `[p, v]` filter.
pub fn axis_filter(
    model: MotionModel,
    process_spectral_density: f32,
    measurement_variance: f32,
) -> Kalman<2> {
    // H = I means the measurement is [p, v]; in practice callers only read
    // position and supply velocity as a *prediction* input, so a measurement
    // velocity with very large R (never trusted) is the honest encoding.
    let h = Mat([[1.0, 0.0], [0.0, 0.0]]);
    let mut r = Mat::<2>::zero();
    r.0[0][0] = measurement_variance;
    r.0[1][1] = 1e12; // velocity is never "measured"
    Kalman::new(model, process_spectral_density, h, r)
}

/// Deterministic xorshift RNG so filter behaviour is reproducible in tests.
pub struct TestRng(u64);

impl TestRng {
    /// Next uniform f32 in [0, 1).
    pub fn next_f32(&mut self) -> f32 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        ((x >> 40) as f32) / ((1u64 << 24) as f32)
    }
}

/// Seed a reproducible RNG (crate internal helper for tests/benchmarks).
pub fn test_rng(seed: u64) -> TestRng {
    TestRng(seed | 1)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::vec::Vec as StdVec;

    #[test]
    fn matrix_inversion_round_trips() {
        let m = Mat([[4.0, 7.0], [2.0, 6.0]]);
        let inv = m.invert().unwrap();
        let identity = m.mul(inv);
        for i in 0..2 {
            for j in 0..2 {
                let expected = if i == j { 1.0 } else { 0.0 };
                assert!((identity.0[i][j] - expected).abs() < 1e-4);
            }
        }
    }

    #[test]
    fn singular_matrix_reports_none() {
        let m = Mat([[1.0, 1.0], [1.0, 1.0]]);
        assert!(m.invert().is_none());
    }

    #[test]
    fn velocity_model_matches_analytic_transition() {
        let f = velocity_transition(0.5);
        let x = Vec([3.0, -2.0]);
        let next = f.mul_vec(x);
        assert_eq!(next, Vec([2.0, -2.0]));
    }

    #[test]
    fn acceleration_model_matches_analytic_transition() {
        let f = acceleration_transition(2.0);
        let x = Vec([0.0, 1.0, 2.0]);
        let next = f.mul_vec(x);
        assert_eq!(next, Vec([6.0, 5.0, 2.0]));
    }

    #[test]
    fn filter_tracks_noisy_position_within_tolerance() {
        let mut filter = axis_filter(MotionModel::ConstantVelocity, 4.0, 1e-4);
        let mut rng = test_rng(42);
        let dt = 0.01;
        let mut errors = StdVec::new();
        for step in 0..300 {
            let t = step as f32 * dt;
            filter.predict(dt);
            // measurement noise: 0.1 mm stddev position, heavily noisy velocity
            let noise = (rng.next_f32() - 0.5) * 1e-4;
            filter.update(Vec([2.0 * t + noise, 0.0]));
            if step > 50 {
                errors.push((filter.state().get(0) - 2.0 * t).abs());
            }
        }
        let mean_error = errors.iter().sum::<f32>() / errors.len() as f32;
        assert!(mean_error < 1e-3, "mean positional error {mean_error}e too large");
    }

    #[test]
    fn velocity_estimate_converges_to_true_velocity() {
        let mut filter = axis_filter(MotionModel::ConstantVelocity, 4.0, 1e-4);
        let mut rng = test_rng(1234);
        let dt = 1.0 / 500.0;
        for step in 0..500 {
            let t = step as f32 * dt;
            filter.predict(dt);
            let noise = (rng.next_f32() - 0.5) * 1e-4;
            filter.update(Vec([3.0 * t + noise, 0.0]));
        }
        assert!((filter.state().get(1) - 3.0).abs() < 0.05);
    }

    #[test]
    fn innovation_covariance_detects_outliers() {
        let mut filter = axis_filter(MotionModel::ConstantVelocity, 4.0, 1e-4);
        for step in 0..20 {
            filter.predict(0.01);
            filter.update(Vec([step as f32 * 0.01, 0.0]));
        }
        filter.predict(0.01);
        let normal = filter.update(Vec([0.22, 0.0]));
        filter.predict(0.01);
        let outlier = filter.update(Vec([5.0, 0.0]));
        assert!(normal < outlier);
        assert!(outlier > 10.0, "gross outlier should stand out, got {outlier}");
    }

    #[test]
    fn covariances_stay_symmetric_positive() {
        let mut filter = axis_filter(MotionModel::ConstantVelocity, 1e3, 1e-2);
        let mut rng = test_rng(7);
        for _ in 0..500 {
            filter.predict(0.008);
            let noise = (rng.next_f32() - 0.5) * 0.002;
            filter.update(Vec([noise, 0.0]));
        }
        let p = filter.covariance;
        for i in 0..2 {
            assert!(p.0[i][i] > 0.0, "diagonal must stay positive");
            for j in 0..2 {
                assert!((p.0[i][j] - p.0[j][i]).abs() < 1e-6, "covariance must stay symmetric");
            }
        }
    }

    #[test]
    fn starved_filter_reports_predictions_without_update() {
        let mut filter = axis_filter(MotionModel::ConstantVelocity, 4.0, 1e-4);
        filter.update(Vec([0.0, 0.0]));
        for _ in 0..7 {
            filter.predict(0.01);
        }
        assert_eq!(filter.predictions_since_update(), 7);
        filter.update(Vec([0.0, 0.0]));
        assert_eq!(filter.predictions_since_update(), 0);
    }
}