//! Tracking, fusion and prediction.
//!
//! This crate turns raw observations (lighthouse sweeps, inside-out cameras,
//! IMU samples) into poses that *feel* like SteamVR.  The pipeline is:
//!
//! ```text
//! observation ──► outlier gate ──► Kalman fusion ──► jitter smoothing
//!      │                                                  │
//!      └── IMU fusion (orientation, bias) ────────────────┘
//!                                                         ▼
//!                                    prediction (time-aligned) ──► history ──► published pose
//! ```
//!
//! Two properties are treated as requirements, not options:
//!
//! * **latency** — the published pose is time aligned to *now*, predicted
//!   forward by the configured lookahead, never published after the fact, and
//! * **quality** — every stage reports residuals so that smoothing only kicks
//!   in when there is actually jitter to remove.  The defaults keep smoothing
//!   off unless configured, because over-smoothing is the most common way to
//!   ruin otherwise excellent tracking.

pub mod bench;
pub mod bridge;
pub mod filters;
pub mod fusion;
pub mod history;
pub mod kalman;
pub mod one_euro;
pub mod pipeline;
pub mod prediction;
pub mod quality;
pub mod reported;

pub use fusion::{ImuSample, MadgwickConfig, OrientationFusion};
pub use history::PoseHistory;
pub use kalman::Kalman;
pub use one_euro::OneEuroFilter;
pub use pipeline::{TrackingConfig, TrackingPipeline, TrackingStats};
pub use prediction::{PosePredictor, PredictionConfig};
pub use quality::{OutlierGate, TrackingQuality};
pub use reported::ReportedPoseFilter;
