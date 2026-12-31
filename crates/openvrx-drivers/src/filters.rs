//! The tracking filters of OpenVRX for the devices of drivers, for those the
//! user chose one for (`TrackingConfig::filters`).
//!
//! Without one, which is the default, a driver's pose is published exactly as
//! the driver reported it, as SteamVR does: [`DeviceFilter::apply`] hands it
//! back untouched, without taking a lock.  With one, the device gets a
//! [`ReportedPoseFilter`] of its own; see there for what it does and why it
//! hardly adds latency.  Base stations and the like stay as they are.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use openvrx_core::device::{DeviceClass, DeviceId, TrackingQualityInfo};
use openvrx_core::time::Timestamp;
use openvrx_core::Pose;
use openvrx_tracking::filters::{FilterConfig, FilterKind};
use openvrx_tracking::reported::FilterParams;
use openvrx_tracking::{ReportedPoseFilter, TrackingConfig};

use crate::sync::lock;

/// The filter of one device, if it has one.
#[derive(Debug, Default)]
pub(crate) struct DeviceFilter {
    /// Whether there is one.  Only changed with `filter` locked.
    on: AtomicBool,
    filter: Mutex<Option<ReportedPoseFilter>>,
}

impl DeviceFilter {
    /// A pose the driver reported, as it is to be published.  `None` means
    /// the filter dropped it as a jump: the device stays where it was.
    pub fn apply(&self, pose: Pose, now: Timestamp) -> Option<Pose> {
        if !self.on.load(Ordering::Acquire) {
            return Some(pose);
        }
        let mut filter = lock(&self.filter);
        // Gone meanwhile.
        let Some(running) = &mut *filter else { return Some(pose) };
        let out = running.filter(pose, now);
        self.end_if_done(&mut filter);
        out
    }

    /// Use these settings from the next pose on, or none.  Nothing jumps: a
    /// filter that is turned off fades out first.
    fn set(&self, params: Option<FilterParams>) {
        let mut filter = lock(&self.filter);
        match (&mut *filter, params) {
            (Some(running), Some(params)) => running.set_params(params),
            (Some(running), None) => running.leave(),
            (None, Some(params)) => {
                *filter = Some(ReportedPoseFilter::new(params));
                self.on.store(true, Ordering::Release);
            }
            (None, None) => {}
        }
        self.end_if_done(&mut filter);
    }

    fn end_if_done(&self, filter: &mut Option<ReportedPoseFilter>) {
        if filter.as_ref().is_some_and(ReportedPoseFilter::is_done) {
            *filter = None;
            self.on.store(false, Ordering::Release);
        }
    }

    /// What the filter measured, while there is one.
    fn quality(&self) -> Option<TrackingQualityInfo> {
        lock(&self.filter).as_ref().filter(|filter| !filter.is_leaving()).map(ReportedPoseFilter::quality_info)
    }
}

/// The filters of all devices, and what the user chose for them.
#[derive(Debug, Default)]
pub(crate) struct DriverFilters(Mutex<Inner>);

#[derive(Debug, Default)]
struct Inner {
    config: FilterConfig,
    devices: HashMap<DeviceId, (FilterKind, String, Arc<DeviceFilter>)>,
}

impl Inner {
    fn params(&self, kind: FilterKind, serial: &str) -> Option<FilterParams> {
        self.config.effective(kind, serial).numbers().map(|numbers| numbers.params())
    }
}

impl DriverFilters {
    /// A device was added.  Its filter follows the settings from now on.
    pub fn add(&self, id: DeviceId, class: DeviceClass, serial: &str) -> Arc<DeviceFilter> {
        let filter = Arc::new(DeviceFilter::default());
        if let Some(kind) = FilterKind::of(class) {
            let mut inner = lock(&self.0);
            filter.set(inner.params(kind, serial));
            inner.devices.insert(id, (kind, serial.to_owned(), Arc::clone(&filter)));
        }
        filter
    }

    /// Use these settings from the next pose on.  Devices keep their
    /// estimates through a change, so nothing jumps.
    pub fn set(&self, config: &TrackingConfig) {
        let mut inner = lock(&self.0);
        if inner.config == config.filters {
            return;
        }
        inner.config = config.filters.clone();
        for (kind, serial, filter) in inner.devices.values() {
            filter.set(inner.params(*kind, serial));
        }
        tracing::info!("the tracking filters for the devices of drivers were changed");
    }

    /// The quality the filter measured for a device, while it has one and
    /// has had poses.
    pub fn quality(&self, id: DeviceId) -> Option<TrackingQualityInfo> {
        let filter = lock(&self.0).devices.get(&id).map(|(_, _, filter)| Arc::clone(filter));
        filter.and_then(|filter| filter.quality())
    }

    /// The device is gone.
    pub fn forget(&self, id: DeviceId) {
        lock(&self.0).devices.remove(&id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use glam::{Quat, Vec3};
    use openvrx_core::pose::TrackingResult;
    use openvrx_tracking::filters::{FilterNumbers, FilterPreset, FilterSettings};

    const MS: u64 = 1_000_000;

    fn config(filters: FilterConfig) -> TrackingConfig {
        TrackingConfig { filters, ..TrackingConfig::default() }
    }

    fn all(preset: FilterPreset) -> TrackingConfig {
        config(FilterConfig::all(FilterSettings::of(preset)))
    }

    /// A controller swinging along x with some jitter, as a driver reports it.
    fn swing(ms: u64, jitter: f32) -> Pose {
        let t = ms as f32 / 1000.0;
        Pose {
            position: Vec3::new(2.0 * t + jitter, 1.2, -0.4),
            orientation: Quat::from_rotation_z(0.7 + 3.0 * t),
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

    /// Send a filter poses; whether they came out as they went in, to the bit.
    fn untouched(filter: &DeviceFilter, ms: std::ops::Range<u64>) -> bool {
        ms.map(|ms| swing(ms, jitter(ms))).all(|pose| filter.apply(pose, pose.timestamp).is_some_and(|out| same_bits(&out, &pose)))
    }

    fn same_bits(a: &Pose, b: &Pose) -> bool {
        let bits = |pose: &Pose| {
            let numbers = [pose.position, pose.linear_velocity, pose.angular_velocity].map(|v| v.to_array().map(f32::to_bits));
            (numbers, pose.orientation.to_array().map(f32::to_bits), pose.confidence.to_bits(), pose.timestamp, pose.result)
        };
        bits(a) == bits(b)
    }

    #[test]
    fn without_a_filter_every_pose_passes_to_the_bit_and_without_a_lock() {
        let filters = DriverFilters::default();
        let filter = filters.add(DeviceId(3), DeviceClass::Controller, "LHR-00000001");
        // Somebody holds every lock there is; a pose that needed one would
        // wait for good.
        let (_all, _one) = (lock(&filters.0), lock(&filter.filter));
        let (done, answer) = std::sync::mpsc::channel();
        let poses = Arc::clone(&filter);
        std::thread::spawn(move || {
            let mut jump = swing(100, 9.0);
            // A rotation that isn't quite of length 1, and a zero with a sign.
            (jump.orientation, jump.position.y) = (Quat::from_xyzw(0.1, 0.2, 0.3, 0.9), -0.0);
            let lost = swing(101, 0.0).with_result(TrackingResult::Lost);
            let odd = [jump, lost].iter().all(|pose| same_bits(&poses.apply(*pose, pose.timestamp).unwrap(), pose));
            done.send(untouched(&poses, 0..100) && odd)
        });
        assert_eq!(answer.recv_timeout(std::time::Duration::from_secs(20)), Ok(true));
    }

    #[test]
    fn only_the_chosen_device_is_filtered() {
        let filters = DriverFilters::default();
        let mut chosen = FilterConfig::default();
        chosen.set_device("LHR-00000002", "Tracker", FilterKind::Trackers, FilterSettings::of(FilterPreset::Strong));
        filters.set(&config(chosen));
        let device = |id, class, serial| filters.add(DeviceId(id), class, serial);
        let (controller, tracker, chosen) = (
            device(1, DeviceClass::Controller, "LHR-00000001"),
            device(3, DeviceClass::GenericTracker, "LHR-00000003"),
            device(2, DeviceClass::GenericTracker, "LHR-00000002"),
        );
        assert!(untouched(&controller, 0..100) && untouched(&tracker, 0..100) && !untouched(&chosen, 0..100));
        assert!(filters.quality(DeviceId(1)).is_none() && filters.quality(DeviceId(3)).is_none());
        assert!(filters.quality(DeviceId(2)).expect("measured").filter.is_some());
    }

    #[test]
    fn a_filter_takes_the_jitter_and_leaves_the_velocities() {
        let filters = DriverFilters::default();
        filters.set(&all(FilterPreset::Balanced));
        let filter = filters.add(DeviceId(3), DeviceClass::Controller, "LHR-00000001");
        for ms in 0..300 {
            let pose = swing(ms, jitter(ms));
            let out = filter.apply(pose, pose.timestamp).expect("nothing to drop");
            assert_eq!((out.linear_velocity, out.angular_velocity, out.timestamp), (pose.linear_velocity, pose.angular_velocity, pose.timestamp));
            // Filtered, but not behind: the jitter is 0.4 mm to both sides.
            assert!(out.position.distance(pose.position) < 1e-3, "{ms} ms: {:?} for {:?}", out.position, pose.position);
        }
        let jump = swing(300, 9.0);
        assert_eq!(filter.apply(jump, jump.timestamp), None, "a jump of 9 m is dropped");
        let quality = filters.quality(DeviceId(3)).expect("measured");
        assert!(quality.observation_rate_hz > 900.0, "{quality:?}");
        assert_eq!(quality.filter.unwrap().jumps, 1);
    }

    #[test]
    fn base_stations_are_never_filtered() {
        let filters = DriverFilters::default();
        filters.set(&all(FilterPreset::Strong));
        assert!(untouched(&filters.add(DeviceId(1), DeviceClass::TrackingReference, "LHB-00000001"), 0..10));
        assert_eq!(filters.quality(DeviceId(1)), None);
    }

    #[test]
    fn a_running_device_changes_over_without_a_jump_and_off_is_off_again() {
        let filters = DriverFilters::default();
        let filter = filters.add(DeviceId(2), DeviceClass::GenericTracker, "LHR-00000001");
        assert!(untouched(&filter, 0..50));
        // Turned on for all, then its own, then off for it.
        filters.set(&all(FilterPreset::Balanced));
        let mut own = FilterConfig::all(FilterSettings::of(FilterPreset::Balanced));
        own.set_device("LHR-00000001", "Tracker", FilterKind::Trackers, FilterSettings::custom(FilterNumbers { lookahead_ms: 10.0, ..FilterNumbers::nothing() }));
        let mut last = swing(49, jitter(49));
        let mut follow = |from: u64, to: u64| {
            for ms in from..to {
                let pose = swing(ms, jitter(ms));
                let out = filter.apply(pose, pose.timestamp).expect("nothing to drop");
                // 2 mm a pose, the jitter, and the prediction on its way.
                assert!(out.position.distance(last.position) < 0.0035, "{ms} ms: {} m", out.position.distance(last.position));
                last = out;
            }
        };
        follow(50, 300);
        filters.set(&config(own.clone()));
        follow(300, 600);
        assert!((filters.quality(DeviceId(2)).unwrap().filter.unwrap().ahead_ms - 10.0).abs() < 1e-3);
        own.devices.get_mut("LHR-00000001").unwrap().settings = FilterSettings::of(FilterPreset::Off);
        filters.set(&config(own));
        assert_eq!(filters.quality(DeviceId(2)), None, "it is off for the user at once");
        follow(600, 900);
        assert!(untouched(&filter, 900..950));
        assert!(!filter.on.load(Ordering::Acquire) && lock(&filter.filter).is_none(), "it still costs a lock");
    }

    #[test]
    fn a_filter_nobody_used_yet_goes_at_once() {
        let filters = DriverFilters::default();
        filters.set(&all(FilterPreset::Light));
        let filter = filters.add(DeviceId(2), DeviceClass::Controller, "LHR-00000001");
        filters.set(&TrackingConfig::default());
        assert!(!filter.on.load(Ordering::Acquire));
        filters.forget(DeviceId(2));
        assert!(lock(&filters.0).devices.is_empty());
    }
}
