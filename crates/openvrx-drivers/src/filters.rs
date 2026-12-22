//! The tracking filters of OpenVRX for the devices of drivers, when the user
//! turns them on (`TrackingConfig::driver_devices`).
//!
//! Off, which is the default, a driver's pose is published exactly as the
//! driver reported it, as SteamVR does: [`DriverFilters::apply`] hands it
//! back untouched, without taking a lock.  On, every headset, controller and
//! tracker gets a [`ReportedPoseFilter`] of its own; see there for what it
//! does and why it doesn't add latency.  Base stations and the like stay as
//! they are.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

use openvrx_core::device::{DeviceClass, DeviceId, TrackingQualityInfo};
use openvrx_core::time::Timestamp;
use openvrx_core::Pose;
use openvrx_tracking::{ReportedPoseFilter, TrackingConfig};

use crate::sync::lock;

/// The filters, and whether they are used.
#[derive(Debug, Default)]
pub(crate) struct DriverFilters {
    /// Whether the user turned them on.  Only changed with `inner` locked.
    on: AtomicBool,
    inner: Mutex<Inner>,
}

#[derive(Debug, Default)]
struct Inner {
    config: TrackingConfig,
    devices: HashMap<DeviceId, ReportedPoseFilter>,
}

/// Whether poses of this kind of device are filtered.
fn filtered(class: DeviceClass) -> bool {
    matches!(class, DeviceClass::HeadMountedDisplay | DeviceClass::Controller | DeviceClass::GenericTracker)
}

/// The pose moved on by the prediction the user added.  It keeps its moment,
/// so that applications still predict it as far as they always do.
fn ahead(pose: Pose, seconds: f32) -> Pose {
    if seconds <= 0.0 || !pose.result.is_valid() {
        return pose;
    }
    Pose { timestamp: pose.timestamp, ..pose.predict(seconds) }
}

impl DriverFilters {
    /// Use these settings from the next pose on.  Devices keep their
    /// estimates through a change, so nothing jumps.
    pub fn set(&self, config: &TrackingConfig) {
        let mut inner = lock(&self.inner);
        let on = config.driver_devices;
        if on {
            for filter in inner.devices.values_mut() {
                filter.set_config(config.clone());
            }
        } else {
            inner.devices.clear();
        }
        inner.config = config.clone();
        if self.on.swap(on, Ordering::AcqRel) != on {
            tracing::info!(on, "the tracking filters for the devices of drivers were turned {}", if on { "on" } else { "off" });
        }
    }

    /// Whether they are on.
    pub fn on(&self) -> bool {
        self.on.load(Ordering::Acquire)
    }

    /// A pose a driver reported for a device, as it is to be published.
    /// `None` means the filter dropped it as an outlier: the device stays
    /// where it was.
    pub fn apply(&self, id: DeviceId, class: DeviceClass, pose: Pose, now: Timestamp) -> Option<Pose> {
        if !filtered(class) || !self.on() {
            return Some(pose);
        }
        let mut inner = lock(&self.inner);
        // Turned off meanwhile.
        if !self.on() {
            return Some(pose);
        }
        let Inner { config, devices } = &mut *inner;
        let lookahead = config.driver_lookahead_secs;
        let filtered = devices.entry(id).or_insert_with(|| ReportedPoseFilter::new(config.clone())).filter(pose, now)?;
        Some(ahead(filtered, lookahead))
    }

    /// The quality the filter measured for a device, while the filters are
    /// on and it has had poses.
    pub fn quality(&self, id: DeviceId) -> Option<TrackingQualityInfo> {
        if !self.on() {
            return None;
        }
        lock(&self.inner).devices.get(&id).map(ReportedPoseFilter::quality_info)
    }

    /// The device is gone.
    pub fn forget(&self, id: DeviceId) {
        lock(&self.inner).devices.remove(&id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use glam::{Quat, Vec3};
    use openvrx_core::pose::TrackingResult;

    const MS: u64 = 1_000_000;

    fn config(on: bool) -> TrackingConfig {
        TrackingConfig { driver_devices: on, ..TrackingConfig::default() }
    }

    /// A controller swinging along x with some jitter, as a driver reports it.
    fn swing(ms: u64, jitter: f32) -> Pose {
        let t = ms as f32 / 1000.0;
        Pose {
            position: Vec3::new(2.0 * t + jitter, 1.2, -0.4),
            orientation: Quat::from_rotation_z(0.7),
            linear_velocity: Vec3::new(2.0, 0.0, 0.0),
            angular_velocity: Vec3::new(0.0, 0.0, 3.0),
            timestamp: Timestamp::from_ns(ms * MS),
            result: TrackingResult::Valid,
            confidence: 1.0,
        }
    }

    fn jitter(ms: u64) -> f32 {
        if ms % 2 == 0 {
            4e-4
        } else {
            -4e-4
        }
    }

    #[test]
    fn off_every_pose_passes_exactly_as_the_driver_said() {
        let filters = DriverFilters::default();
        filters.set(&config(false));
        for ms in 0..100 {
            let pose = swing(ms, jitter(ms));
            assert_eq!(filters.apply(DeviceId(3), DeviceClass::Controller, pose, pose.timestamp), Some(pose));
        }
        // A jump too: nothing is dropped.
        let jump = swing(100, 9.0);
        assert_eq!(filters.apply(DeviceId(3), DeviceClass::Controller, jump, jump.timestamp), Some(jump));
        assert_eq!(filters.quality(DeviceId(3)), None);
    }

    #[test]
    fn on_poses_are_filtered_and_keep_their_velocities() {
        let filters = DriverFilters::default();
        filters.set(&config(true));
        let mut changed = false;
        for ms in 0..300 {
            let pose = swing(ms, jitter(ms));
            let out = filters.apply(DeviceId(3), DeviceClass::Controller, pose, pose.timestamp).expect("nothing to drop");
            assert_eq!((out.linear_velocity, out.angular_velocity), (pose.linear_velocity, pose.angular_velocity));
            assert_eq!((out.orientation, out.timestamp), (pose.orientation, pose.timestamp));
            // Filtered, but not behind: the jitter is ±0.4 mm.
            assert!(out.position.distance(pose.position) < 5e-4, "{ms} ms: {:?} for {:?}", out.position, pose.position);
            changed |= out.position != pose.position;
        }
        assert!(changed, "the jitter went through untouched");
        let jump = swing(300, 9.0);
        assert_eq!(filters.apply(DeviceId(3), DeviceClass::Controller, jump, jump.timestamp), None, "a jump of 9 m is dropped");
        let quality = filters.quality(DeviceId(3)).expect("measured");
        assert!(quality.observation_rate_hz > 900.0, "{quality:?}");
    }

    #[test]
    fn the_extra_prediction_moves_poses_ahead_of_their_moment() {
        let filters = DriverFilters::default();
        filters.set(&TrackingConfig { driver_lookahead_secs: 0.02, ..config(true) });
        for ms in 0..50 {
            let pose = swing(ms, 0.0);
            let out = filters.apply(DeviceId(3), DeviceClass::Controller, pose, pose.timestamp).expect("nothing to drop");
            // 2 m/s for 20 ms, and 3 rad/s.
            assert!((out.position.x - pose.position.x - 0.04).abs() < 1e-3, "{ms} ms: {:?}", out.position);
            assert!((out.orientation.angle_between(pose.orientation) - 0.06).abs() < 1e-3);
            assert_eq!(out.timestamp, pose.timestamp);
        }
        filters.set(&TrackingConfig { driver_lookahead_secs: 0.02, ..config(false) });
        let pose = swing(50, 0.0);
        assert_eq!(filters.apply(DeviceId(3), DeviceClass::Controller, pose, pose.timestamp), Some(pose), "off is off");
    }

    #[test]
    fn base_stations_are_never_filtered() {
        let filters = DriverFilters::default();
        filters.set(&config(true));
        for ms in 0..10 {
            let pose = swing(ms, jitter(ms));
            assert_eq!(filters.apply(DeviceId(1), DeviceClass::TrackingReference, pose, pose.timestamp), Some(pose));
        }
        assert_eq!(filters.quality(DeviceId(1)), None);
    }

    #[test]
    fn turning_them_off_lets_poses_through_at_once() {
        let filters = DriverFilters::default();
        filters.set(&config(true));
        for ms in 0..50 {
            let pose = swing(ms, jitter(ms));
            filters.apply(DeviceId(2), DeviceClass::GenericTracker, pose, pose.timestamp);
        }
        filters.set(&config(false));
        let pose = swing(50, jitter(50));
        assert_eq!(filters.apply(DeviceId(2), DeviceClass::GenericTracker, pose, pose.timestamp), Some(pose));
        assert!(lock(&filters.inner).devices.is_empty());
    }
}
