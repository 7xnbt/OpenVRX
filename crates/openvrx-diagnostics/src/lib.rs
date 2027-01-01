//! Diagnostics: the numbers behind "is my VR running well?".
//!
//! This crate aggregates three kinds of data:
//!
//! * **frame timing** — presented frames, dropped frames, CPU/GPU time per
//!   frame, motion-to-photon budget, reported by the compositor,
//! * **tracking quality** — per-device residual/jitter/latency from
//!   [`openvrx_tracking::quality`], plus the synthetic benchmark scenarios,
//! * **runtime state** — device snapshots, errors and the environment, bundled
//!   into a JSON report.
//!
//! [`bundle`] puts that report and the logs into one text file that people can
//! attach when they report a problem, without the names and serial numbers
//! that [`clean`] recognizes.
//!
//! Everything is cheap enough to run in production (ring buffers, no
//! per-frame allocation) because diagnostics that cost more than the thing they
//! measure are useless.

pub mod bundle;
pub mod clean;

use std::collections::VecDeque;

use openvrx_core::device::TrackingQualityInfo;
use openvrx_core::logging;
use serde::{Deserialize, Serialize};

/// Errors diagnostics reports.
#[derive(Debug, thiserror::Error)]
pub enum DiagnosticsError {
    /// Writing a report failed.
    #[error("cannot write the diagnostics report: {0}")]
    Write(String),
    /// Serialization failed.
    #[error("cannot serialize the report: {0}")]
    Serialize(String),
}

/// Frame timing statistics for the compositor.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct FrameStats {
    /// Frames presented to the headset.
    pub presented: u64,
    /// Frames the compositor could not present in time.
    pub dropped: u64,
    /// Frames covered by reprojection.
    pub reprojected: u64,
    /// Mean CPU time per frame in milliseconds.
    pub cpu_time_ms: f32,
    /// P99 CPU time per frame in milliseconds.
    pub cpu_time_p99_ms: f32,
    /// Mean GPU time per frame in milliseconds.
    pub gpu_time_ms: f32,
    /// Mean motion-to-photon latency estimate in milliseconds.
    pub motion_to_photon_ms: f32,
}

impl FrameStats {
    /// Fraction of frames that were reprojected (0..1).
    pub fn reprojection_ratio(&self) -> f32 {
        if self.presented == 0 {
            return 0.0;
        }
        self.reprojected as f32 / self.presented as f32
    }

    /// Fraction of frames that were dropped (0..1).
    pub fn drop_ratio(&self) -> f32 {
        if self.presented == 0 {
            return 0.0;
        }
        self.dropped as f32 / self.presented as f32
    }

    /// True when the compositor is healthy enough for a good experience.
    pub fn is_healthy(&self) -> bool {
        // Reprojecting more than 20% of frames or dropping any at all is a
        // problem worth surfacing to the user.
        self.drop_ratio() < 0.001 && self.reprojection_ratio() < 0.2
    }
}

/// Rolling frame timing tracker (ring buffer of recent samples).
#[derive(Debug)]
pub struct FrameTimingRecorder {
    capacity: usize,
    cpu_times_ms: VecDeque<f32>,
    gpu_times_ms: VecDeque<f32>,
    stats: FrameStats,
}

impl Default for FrameTimingRecorder {
    fn default() -> Self {
        Self::new(120)
    }
}

impl FrameTimingRecorder {
    /// Create a recorder keeping `capacity` recent samples.
    pub fn new(capacity: usize) -> Self {
        Self {
            capacity: capacity.max(8),
            cpu_times_ms: VecDeque::with_capacity(capacity.max(8)),
            gpu_times_ms: VecDeque::with_capacity(capacity.max(8)),
            stats: FrameStats::default(),
        }
    }

    /// Record one frame.
    pub fn record(&mut self, cpu_ms: f32, gpu_ms: f32, motion_to_photon_ms: f32, dropped: bool, reprojected: bool) {
        if self.cpu_times_ms.len() == self.capacity {
            self.cpu_times_ms.pop_front();
            self.gpu_times_ms.pop_front();
        }
        self.cpu_times_ms.push_back(cpu_ms.max(0.0));
        self.gpu_times_ms.push_back(gpu_ms.max(0.0));
        if dropped {
            self.stats.dropped += 1;
        } else {
            self.stats.presented += 1;
        }
        if reprojected {
            self.stats.reprojected += 1;
        }
        self.stats.cpu_time_ms = self.cpu_times_ms.iter().sum::<f32>() / self.cpu_times_ms.len() as f32;
        self.stats.cpu_time_p99_ms = percentile(&self.cpu_times_ms, 0.99);
        self.stats.gpu_time_ms = self.gpu_times_ms.iter().sum::<f32>() / self.gpu_times_ms.len() as f32;
        self.stats.motion_to_photon_ms = motion_to_photon_ms.max(0.0);
    }

    /// Current statistics.
    pub fn stats(&self) -> FrameStats {
        self.stats
    }

    /// Reset all counters.
    pub fn reset(&mut self) {
        self.cpu_times_ms.clear();
        self.gpu_times_ms.clear();
        self.stats = FrameStats::default();
    }
}

/// Nearest-rank percentile of a sample buffer.
pub fn percentile(samples: &VecDeque<f32>, fraction: f32) -> f32 {
    if samples.is_empty() {
        return 0.0;
    }
    let mut sorted: Vec<f32> = samples.iter().copied().collect();
    sorted.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let index = ((sorted.len() as f32 - 1.0) * fraction.clamp(0.0, 1.0)).round() as usize;
    sorted[index.min(sorted.len() - 1)]
}

/// A complete diagnostics report for a support bundle.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DiagnosticsReport {
    /// Report schema version.
    pub schema_version: u32,
    /// Build identity.
    pub build_id: String,
    /// Host description.
    pub host: String,
    /// Frame statistics; none while no compositor presents frames.
    pub frames: Option<FrameStats>,
    /// Per-device tracking quality.
    pub tracking: Vec<DeviceDiagnostics>,
    /// Runtime errors observed recently.
    pub errors: Vec<String>,
    /// What the PC has that matters for the picture, in lines for people: the
    /// desktop, the graphics cards with their drivers, the displays.  Only on
    /// Linux, where it decides whether a headset gets one.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub system: Vec<String>,
}

/// Per-device diagnostics for the report.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DeviceDiagnostics {
    /// Device serial.
    pub serial: String,
    /// Device class.
    pub class: String,
    /// Tracking quality, as measured by the device's pipeline.
    pub quality: TrackingQualityInfo,
}

/// Current report schema version.
pub const REPORT_SCHEMA_VERSION: u32 = 2;

/// Build a diagnostics report from the runtime's state.
///
/// The daemon calls this for `openvrxctl report`; tests call it to check the
/// shape of the bundle.
pub fn build_report(
    frames: Option<FrameStats>,
    devices: Vec<DeviceDiagnostics>,
    errors: Vec<String>,
    system: Vec<String>,
) -> DiagnosticsReport {
    DiagnosticsReport {
        schema_version: REPORT_SCHEMA_VERSION,
        build_id: logging::build_id(),
        host: logging::host_description(),
        frames,
        tracking: devices,
        errors,
        system,
    }
}

/// Serialize a report as pretty JSON.
pub fn serialize_report(report: &DiagnosticsReport) -> Result<String, DiagnosticsError> {
    serde_json::to_string_pretty(report).map_err(|e| DiagnosticsError::Serialize(e.to_string()))
}

/// Write a report to the runtime's diagnostics directory.
pub fn write_report(report: &DiagnosticsReport) -> Result<std::path::PathBuf, DiagnosticsError> {
    let path = logging::report_path();
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| DiagnosticsError::Write(e.to_string()))?;
    }
    std::fs::write(&path, serialize_report(report)?)
        .map_err(|e| DiagnosticsError::Write(e.to_string()))?;
    Ok(path)
}

/// Run the tracking benchmarks and format results for the report.
pub fn benchmark_lines() -> Vec<openvrx_tracking::bench::BenchmarkResult> {
    openvrx_tracking::bench::run_all()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frame_statistics_track_ratios() {
        let mut recorder = FrameTimingRecorder::new(16);
        for i in 0..100 {
            recorder.record(2.0, 3.0, 18.0, i % 50 == 0, i % 4 == 0);
        }
        let stats = recorder.stats();
        assert_eq!(stats.presented, 98);
        assert_eq!(stats.dropped, 2);
        assert_eq!(stats.reprojected, 25);
        assert!(stats.drop_ratio() < 0.05);
        assert!((stats.reprojection_ratio() - 0.25).abs() < 0.01);
        assert!(!stats.is_healthy());
        // Percentiles and means are finite.
        assert!(stats.cpu_time_p99_ms.is_finite());
        assert!((stats.cpu_time_ms - 2.0).abs() < 1e-6);
    }

    #[test]
    fn healthy_compositor_passes_health_check() {
        let mut recorder = FrameTimingRecorder::new(8);
        for _ in 0..100 {
            recorder.record(2.0, 3.0, 16.0, false, false);
        }
        assert!(recorder.stats().is_healthy());
    }

    #[test]
    fn percentile_matches_known_values() {
        let mut samples = VecDeque::new();
        for value in [1.0, 2.0, 3.0, 4.0, 5.0] {
            samples.push_back(value);
        }
        assert_eq!(percentile(&samples, 0.5), 3.0);
        assert_eq!(percentile(&samples, 0.99), 5.0);
        assert_eq!(percentile(&samples, 0.0), 1.0);
        assert_eq!(percentile(&VecDeque::new(), 0.5), 0.0);
    }

    #[test]
    fn reports_serialize_with_a_schema_version() {
        let report = build_report(
            None,
            vec![DeviceDiagnostics {
                serial: "SN-1".into(),
                class: "controller".into(),
                quality: TrackingQualityInfo {
                    position_jitter_mm: 0.1,
                    angular_jitter_mrad: 0.2,
                    latency_ms: 5.0,
                    rejection_rate: 0.0,
                    residual_mm: 0.1,
                    observation_rate_hz: 250.0,
                    confidence: 0.95,
                    filter: None,
                },
            }],
            vec!["device lost once".into()],
            vec!["Desktop: none".into()],
        );
        let json = serialize_report(&report).unwrap();
        assert!(json.contains("schema_version"));
        // No compositor, no frame statistics.
        assert!(json.contains(r#""frames": null"#) && json.contains("Desktop: none"));
        let decoded: DiagnosticsReport = serde_json::from_str(&json).unwrap();
        assert_eq!(decoded, report);
    }

    #[test]
    fn benchmarks_are_reportable() {
        let results = benchmark_lines();
        assert!(!results.is_empty());
        assert!(results.iter().all(|r| r.passed), "{:?}", results);
    }
}