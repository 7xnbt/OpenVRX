//! Per-device lighthouse tracking: frame assembly, pose solving and the
//! hand-off into the shared tracking pipeline.

use std::collections::BTreeMap;

use openvrx_tracking::pipeline::{TrackingConfig, TrackingPipeline};

use crate::solver::{PoseEstimate, SolveError, SolverConfig, SolverResult, SweepSample};

/// A tracked device's lighthouse state.
pub struct LighthouseTracker {
    /// Serial of the device this tracker drives.
    pub serial: String,
    /// Sensor layout in device frame.
    pub layout: crate::solver::SensorLayout,
    /// Known base stations by id.
    stations: BTreeMap<u16, crate::solver::BaseStationState>,
    /// Samples collected for the frame being assembled.
    pending: Vec<SweepSample>,
    /// Last successful estimate, used to seed the next solve.
    last_estimate: Option<PoseEstimate>,
    /// Tracking pipeline that publishes poses and tracks quality.
    pipeline: TrackingPipeline,
    /// Solver configuration.
    solver_config: SolverConfig,
    /// Statistics.
    frames_solved: u64,
    frames_failed: u64,
    last_residual_m: f64,
}

impl LighthouseTracker {
    /// Create a tracker for a device.
    pub fn new(serial: impl Into<String>, layout: crate::solver::SensorLayout) -> Self {
        Self::with_config(serial, layout, TrackingConfig::default(), SolverConfig::default())
    }

    /// Create a tracker with explicit tuning.
    pub fn with_config(
        serial: impl Into<String>,
        layout: crate::solver::SensorLayout,
        config: TrackingConfig,
        solver_config: SolverConfig,
    ) -> Self {
        Self {
            serial: serial.into(),
            layout,
            stations: BTreeMap::new(),
            pending: Vec::with_capacity(64),
            last_estimate: None,
            pipeline: TrackingPipeline::new(config),
            solver_config,
            frames_solved: 0,
            frames_failed: 0,
            last_residual_m: 0.0,
        }
    }

    /// Install or update a base station.
    pub fn set_base_station(&mut self, station: crate::solver::BaseStationState) {
        self.stations.insert(station.id, station);
    }

    /// Forget a base station (powered down, removed from the room).
    pub fn remove_base_station(&mut self, id: u16) {
        self.stations.remove(&id);
    }

    /// Base stations currently known.
    pub fn stations(&self) -> Vec<crate::solver::BaseStationState> {
        self.stations.values().cloned().collect()
    }

    /// Queue a sweep sample for the next frame.
    pub fn push_sample(&mut self, sample: SweepSample) {
        self.pending.push(sample);
    }

    /// Number of queued samples.
    pub fn pending(&self) -> usize {
        self.pending.len()
    }

    /// Access the tracking pipeline (quality, history, configuration).
    pub fn pipeline(&self) -> &TrackingPipeline {
        &self.pipeline
    }

    /// Mutable pipeline access (live tuning from the UI).
    pub fn pipeline_mut(&mut self) -> &mut TrackingPipeline {
        &mut self.pipeline
    }

    /// Discard the queued samples (called after a solve).
    pub fn clear_frame(&mut self) {
        self.pending.clear();
    }

    /// Solve the queued samples and feed the result into the pipeline.
    ///
    /// Returns the solve result (or the failure) and clears the queue either
    /// way: stale samples must never poison a later frame.
    pub fn solve_frame(&mut self) -> Result<SolverResult, SolveError> {
        // One observation per (station, rotor, sensor): duplicate sweeps inside
        // a frame would weight one physical measurement several times.
        let mut seen = std::collections::HashSet::new();
        let samples: Vec<SweepSample> = self
            .pending
            .iter()
            .copied()
            .filter(|s| seen.insert((s.base_station, s.rotor, s.sensor)))
            .collect();
        let stations = self.stations();
        let newest = samples
            .iter()
            .map(|s| s.timestamp)
            .max()
            .unwrap_or(openvrx_core::time::Timestamp::ZERO);
        match crate::solver::solve_pose(
            self.last_estimate,
            &self.layout,
            &stations,
            &samples,
            &self.solver_config,
        ) {
            Ok(result) => {
                self.last_estimate = Some(result.pose);
                self.frames_solved += 1;
                self.last_residual_m = result.rms_residual_m;
                // Publish the raw observation into the shared pipeline: it
                // applies the outlier gate, Kalman filters, prediction and
                // quality tracking, exactly like any other provider.
                let pose = openvrx_core::pose::Pose::stationary(
                    result.pose.position,
                    result.pose.orientation,
                    newest,
                )
                .with_result(openvrx_core::pose::TrackingResult::Valid);
                self.pipeline.push_observation(pose, newest);
                self.clear_frame();
                Ok(result)
            }
            Err(err) => {
                self.frames_failed += 1;
                self.clear_frame();
                tracing::trace!(
                    serial = self.serial,
                    error = %err,
                    "lighthouse frame rejected"
                );
                Err(err)
            }
        }
    }

    /// Publish the current best pose at `now` (the runtime calls this at frame
    /// rate).  `None` means there is no honest estimate for this frame.
    pub fn tick(&mut self, now: openvrx_core::time::Timestamp) -> Option<openvrx_core::pose::Pose> {
        self.pipeline.tick(now)
    }

    /// Frames solved since start.
    pub fn frames_solved(&self) -> u64 {
        self.frames_solved
    }

    /// Frames that failed since start.
    pub fn frames_failed(&self) -> u64 {
        self.frames_failed
    }

    /// RMS residual of the last successful solve (metres).
    pub fn last_residual_m(&self) -> f64 {
        self.last_residual_m
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::solver::Generation;

    fn station(id: u16, position: Vec3, yaw: f32, tilt: f32) -> crate::solver::BaseStationState {
        crate::solver::BaseStationState {
            id,
            channel: 0,
            generation: Generation::Lighthouse2,
            pose: openvrx_core::pose::Pose::stationary(
                position,
                glam::Quat::from_rotation_y(yaw),
                openvrx_core::time::Timestamp::ZERO,
            ),
            rotor_tilt_rad: tilt,
            calibrated: true,
        }
    }

    fn tracker() -> LighthouseTracker {
        let layout = crate::solver::SensorLayout::new(vec![
            Vec3::new(-0.03, -0.03, 0.0),
            Vec3::new(0.03, -0.03, 0.0),
            Vec3::new(0.03, 0.03, 0.0),
            Vec3::new(-0.03, 0.03, 0.0),
        ]);
        let mut tracker = LighthouseTracker::new("TEST-0001", layout);
        tracker.set_base_station(station(1, Vec3::new(2.0, 2.5, 0.0), -0.4, 0.2));
        tracker.set_base_station(station(2, Vec3::new(-2.0, 2.5, 1.0), std::f32::consts::PI + 0.4, -0.2));
        tracker
    }

    use glam::Vec3;

    #[test]
    fn tracker_publishes_solved_poses_through_the_pipeline() {
        let mut tracker = tracker();
        // The tracker starts with no estimate; frames are queued and solved.
        assert_eq!(tracker.pending(), 0);
        let stations = tracker.stations();
        assert_eq!(stations.len(), 2);
        let truth = PoseEstimate {
            position: Vec3::new(0.1, 1.2, 0.0),
            orientation: glam::Quat::IDENTITY,
        };
        let samples = crate::solver::synthesize_samples(truth, &tracker.layout, &stations);
        for sample in samples {
            tracker.push_sample(sample);
        }
        assert!(tracker.pending() > 0);
        let result = tracker.solve_frame().expect("solve");
        assert!(result.rms_residual_m < 1e-5);
        assert_eq!(tracker.frames_solved(), 1);
        assert_eq!(tracker.pending(), 0, "queue must be cleared after a solve");
        let pose = tracker
            .tick(openvrx_core::time::Timestamp::from_ns(1_000_000))
            .expect("published pose");
        assert_eq!(pose.result, openvrx_core::pose::TrackingResult::Valid);
        assert!((pose.position - truth.position).length() < 0.01);
    }

    #[test]
    fn empty_frames_fail_without_poisoning_state() {
        let mut tracker = tracker();
        let err = tracker.solve_frame().unwrap_err();
        assert!(matches!(err, SolveError::InsufficientObservations(0)));
        assert_eq!(tracker.frames_failed(), 1);
        assert!(tracker.last_estimate_public().is_none());
    }

    impl LighthouseTracker {
        /// Expose the seeded estimate for tests.
        pub fn last_estimate_public(&self) -> Option<PoseEstimate> {
            self.last_estimate
        }
    }
}