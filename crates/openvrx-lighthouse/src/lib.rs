//! Lighthouse tracking: base station metadata (OOTX), sweep geometry, the pose
//! solver, and the device provider the runtime runs.
//!
//! ## How tracking works here
//!
//! 1. A transport delivers timed sweep samples: *"device X's sensor 3 saw the
//!    yaw rotor of station 1 at rotor angle θ"*.
//! 2. [`LighthouseTracker`] queues one frame of samples, drops duplicates, and
//!    hands them to [`solve_pose`], a Levenberg-Marquardt solver that finds the
//!    device pose putting every sensor on its observed rotor plane.
//! 3. The solved observation goes through the shared [`TrackingPipeline`], which
//!    applies the outlier gate, Kalman filters, prediction and quality metrics
//!    before the pose is published to the registry.
//!
//! Steps 1 and 2 run at tracker rate (hundreds of Hz); step 3 is what the
//! compositor and the OpenVR/OpenXR layers read at frame rate.

pub mod ootx;
pub mod provider;
pub mod solver;
pub mod tracker;

pub use ootx::{
    decode_frame, encode_frame, ootx_crc16, HalfBit, OotxError, OotxPacket, OotxTiming,
    OOTX_PREAMBLE,
};
pub use provider::{LighthouseProvider, LighthouseProviderConfig, SweepSampleBatch, SweepSource};
pub use solver::{
    validate_observations, BaseStationState, Generation, PoseEstimate, Rotor, SensorLayout,
    SolveError, SolverConfig, SolverResult, SweepSample,
};
pub use tracker::LighthouseTracker;

/// Version of the lighthouse data structures used by saved calibration files.
pub const CALIBRATION_FORMAT_VERSION: u32 = 1;