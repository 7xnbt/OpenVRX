//! The lighthouse device provider.
//!
//! The provider owns one [`LighthouseTracker`] per tracked device and is fed by
//! a [`SweepSource`]: the thing that actually reads hardware (USB HID watchman
//! firmware on Vive/Index hardware, the simulator in tests).  Keeping the
//! transport behind a trait is what lets the same tracking code run against
//! real hardware and the simulator without a single `#[cfg(test)]`.

use std::collections::BTreeMap;
use std::sync::Arc;

use openvrx_core::device::{DeviceClass, DeviceDescriptor, DeviceId};
use openvrx_core::error::OpenResult;
use openvrx_core::events::RuntimeEvent;
use openvrx_core::pose::TrackingResult;
use openvrx_core::provider::{DeviceProvider, ProviderContext, ProviderInfo};
use openvrx_core::time::Timestamp;

use crate::solver::SweepSample;
use crate::tracker::LighthouseTracker;

/// One device's worth of raw sweeps delivered by a transport.
#[derive(Debug, Clone)]
pub struct SweepSampleBatch {
    /// Serial of the device the samples belong to.
    pub serial: String,
    /// The samples themselves, in time order.
    pub samples: Vec<SweepSample>,
}

/// A transport that produces lighthouse sweep samples from hardware.
///
/// Implementors run on their own thread (the provider is `Send + Sync` and
/// `poll` must be non-blocking); they push into the queue the provider drains.
pub trait SweepSource: Send + Sync + ProviderInfo {
    /// Start listening for sweeps.
    fn start(&self) -> OpenResult<()>;
    /// Stop listening.
    fn stop(&self);
    /// Drain all sweep batches that arrived since the previous call.
    fn drain(&self) -> Vec<SweepSampleBatch>;
    /// Optionally report base station OOTX/pose updates.
    fn pop_base_stations(&self) -> Vec<crate::solver::BaseStationState> {
        Vec::new()
    }
}

/// Configuration of the lighthouse provider.
#[derive(Debug, Clone)]
pub struct LighthouseProviderConfig {
    /// Serial -> sensor layout for every device this provider drives.
    pub device_layouts: BTreeMap<String, crate::solver::SensorLayout>,
    /// Human readable device metadata (model/manufacturer hints).
    pub device_models: BTreeMap<String, (String, String)>,
    /// Base stations to install into every tracker up front (from a saved
    /// calibration); transports usually add more at runtime.
    pub base_stations: Vec<crate::solver::BaseStationState>,
    /// Tracking pipeline tuning for every device this provider tracks.
    pub tracking: openvrx_tracking::pipeline::TrackingConfig,
}

impl Default for LighthouseProviderConfig {
    fn default() -> Self {
        Self {
            device_layouts: BTreeMap::new(),
            device_models: BTreeMap::new(),
            base_stations: Vec::new(),
            tracking: openvrx_tracking::pipeline::TrackingConfig::default(),
        }
    }
}

/// Provider that turns sweep samples into tracked devices.
pub struct LighthouseProvider {
    source: Arc<dyn SweepSource>,
    config: LighthouseProviderConfig,
    /// Serial -> registry device id.
    devices: std::sync::RwLock<BTreeMap<String, DeviceId>>,
    /// Serial -> tracker.
    trackers: std::sync::RwLock<BTreeMap<String, LighthouseTracker>>,
    /// Base station id -> (registry device id, latest state).
    stations: std::sync::RwLock<BTreeMap<u16, (DeviceId, crate::solver::BaseStationState)>>,
    /// Current tracking tuning (live-updatable).
    tracking: std::sync::RwLock<openvrx_tracking::pipeline::TrackingConfig>,
    /// True once `start` ran successfully.
    started: std::sync::atomic::AtomicBool,
}

impl LighthouseProvider {
    /// Create the provider around a transport.
    pub fn new(source: Arc<dyn SweepSource>, config: LighthouseProviderConfig) -> Self {
        let tracking = config.tracking.clone();
        Self {
            source,
            config,
            devices: std::sync::RwLock::new(BTreeMap::new()),
            trackers: std::sync::RwLock::new(BTreeMap::new()),
            stations: std::sync::RwLock::new(BTreeMap::new()),
            tracking: std::sync::RwLock::new(tracking),
            started: std::sync::atomic::AtomicBool::new(false),
        }
    }

    /// Re-tune every tracker's pipeline (UI sliders, `SetConfig`).
    ///
    /// Devices keep tracking through the change; only a different filter
    /// structure (motion model, noise model) restarts a device's filter.
    pub fn set_tracking_config(&self, config: openvrx_tracking::pipeline::TrackingConfig) {
        let mut rebuilt = 0usize;
        for tracker in self.trackers.write().unwrap().values_mut() {
            if tracker.pipeline_mut().reconfigure(config.clone()) {
                rebuilt += 1;
            }
        }
        tracing::info!(rebuilt, "lighthouse tracking configuration applied");
        *self.tracking.write().unwrap() = config;
    }

    /// The tracking tuning currently in effect.
    pub fn tracking_config(&self) -> openvrx_tracking::pipeline::TrackingConfig {
        self.tracking.read().unwrap().clone()
    }

    /// Register (or refresh) a base station as a tracking reference device.
    fn publish_station(&self, ctx: &ProviderContext, station: &crate::solver::BaseStationState) {
        let existing = self.stations.read().unwrap().get(&station.id).map(|(id, _)| *id);
        let id = match existing {
            Some(id) => id,
            None => {
                let generation = match station.generation {
                    crate::solver::Generation::Lighthouse1 => "1.0",
                    crate::solver::Generation::Lighthouse2 => "2.0",
                };
                let simulated = self.source.is_simulation();
                let descriptor = DeviceDescriptor {
                    id: DeviceId::INVALID,
                    class: DeviceClass::TrackingReference,
                    serial: if simulated {
                        format!("LHB-SIM-{:04X}", station.id)
                    } else {
                        format!("LHB-{:08X}", station.id)
                    },
                    model: format!("Lighthouse {generation} base station"),
                    manufacturer: if simulated { "OpenVRX Simulator".into() } else { "Valve".into() },
                    tracking_system: "lighthouse".into(),
                    provider: self.provider_id().to_string(),
                    firmware: String::new(),
                    interfaces: vec!["tracking_reference".into(), "lighthouse".into()],
                    autospawn: true,
                    handedness: None,
                    appearance: base_station_appearance(station.generation),
                };
                match ctx.register_device(descriptor) {
                    Ok(entry) => entry.id(),
                    Err(err) => {
                        tracing::warn!(station = station.id, error = %err, "cannot register base station");
                        return;
                    }
                }
            }
        };
        self.stations
            .write()
            .unwrap()
            .insert(station.id, (id, station.clone()));
        self.republish_station(ctx, id, station);
    }

    /// Publish a known base station's pose (stations are static, but the
    /// registry treats a silent device as disconnected).
    fn republish_station(
        &self,
        ctx: &ProviderContext,
        id: DeviceId,
        station: &crate::solver::BaseStationState,
    ) {
        let mut pose = station.pose;
        // A calibrated station's pose is a measurement of where it is; an
        // uncalibrated one is still being located.
        pose.result = if station.calibrated {
            TrackingResult::Valid
        } else {
            TrackingResult::Calibrating
        };
        pose.timestamp = ctx.now();
        ctx.publish_pose(id, pose);
    }

    /// Register a device with a known serial and sensor layout.
    pub fn register_device(&self, ctx: &ProviderContext, serial: &str) -> OpenResult<DeviceId> {
        let Some(layout) = self.config.device_layouts.get(serial) else {
            return Err(openvrx_core::error::OpenVrXError::DriverLoad {
                driver: self.provider_id().to_string(),
                message: format!("no sensor layout configured for device {serial}"),
            });
        };
        let (model, manufacturer) = self
            .config
            .device_models
            .get(serial)
            .cloned()
            .unwrap_or_else(|| ("Lighthouse device".into(), "Unknown".into()));
        let model_for_appearance = model.clone();
        let descriptor = DeviceDescriptor {
            id: DeviceId::INVALID,
            class: DeviceClass::GenericTracker,
            serial: serial.to_string(),
            model,
            manufacturer,
            tracking_system: "lighthouse".into(),
            provider: self.provider_id().to_string(),
            firmware: String::new(),
            interfaces: vec!["tracked".into(), "lighthouse".into()],
            autospawn: true,
            handedness: None,
            appearance: tracker_appearance(&model_for_appearance),
        };
        let entry = ctx.register_device(descriptor)?;
        let id = entry.id();
        let mut tracker = LighthouseTracker::with_config(
            serial,
            layout.clone(),
            self.tracking_config(),
            crate::solver::SolverConfig::default(),
        );
        for station in &self.config.base_stations {
            tracker.set_base_station(station.clone());
        }
        // Stations the transport reported since start apply to late devices too.
        for (_, station) in self.stations.read().unwrap().values() {
            tracker.set_base_station(station.clone());
        }
        self.devices.write().unwrap().insert(serial.to_string(), id);
        self.trackers.write().unwrap().insert(serial.to_string(), tracker);
        Ok(id)
    }

    /// True when the provider has a tracker for this serial.
    pub fn has_device(&self, serial: &str) -> bool {
        self.trackers.read().unwrap().contains_key(serial)
    }

    /// Device id for a serial, when registered.
    pub fn device_id(&self, serial: &str) -> Option<DeviceId> {
        self.devices.read().unwrap().get(serial).copied()
    }
}

impl ProviderInfo for LighthouseProvider {
    fn provider_id(&self) -> &str {
        self.source.provider_id()
    }
    fn display_name(&self) -> &str {
        self.source.display_name()
    }
    fn version(&self) -> (u16, u16, u16) {
        self.source.version()
    }
    fn is_simulation(&self) -> bool {
        self.source.is_simulation()
    }
}

impl DeviceProvider for LighthouseProvider {
    fn start(&self, ctx: &ProviderContext) -> OpenResult<()> {
        // Base stations from the saved calibration are tracking references.
        for station in &self.config.base_stations {
            self.publish_station(ctx, station);
        }
        // Devices are registered up front when their layouts are known; the
        // transport may reveal more later, and `poll` registers those.
        let serials: Vec<String> = self.config.device_layouts.keys().cloned().collect();
        for serial in serials {
            if let Err(err) = self.register_device(ctx, &serial) {
                tracing::error!(serial, error = %err, "failed to register lighthouse device");
                ctx.emit(RuntimeEvent::ProviderError {
                    provider: self.provider_id().to_string(),
                    message: err.to_string(),
                });
            }
        }
        self.source.start()?;
        self.started.store(true, std::sync::atomic::Ordering::SeqCst);
        Ok(())
    }

    fn stop(&self) {
        self.source.stop();
        self.started.store(false, std::sync::atomic::Ordering::SeqCst);
    }

    fn poll(&self, ctx: &ProviderContext, _budget: std::time::Duration) {
        if !self.started.load(std::sync::atomic::Ordering::SeqCst) {
            return;
        }
        let now = ctx.now();
        // Keep the known stations alive in the registry.
        let known: Vec<(DeviceId, crate::solver::BaseStationState)> =
            self.stations.read().unwrap().values().cloned().collect();
        for (id, station) in &known {
            self.republish_station(ctx, *id, station);
        }
        // Adopt base station updates from the transport.
        for station in self.source.pop_base_stations() {
            if known.iter().any(|(_, k)| *k == station) {
                continue;
            }
            {
                let mut trackers = self.trackers.write().unwrap();
                for tracker in trackers.values_mut() {
                    tracker.set_base_station(station.clone());
                }
            }
            self.publish_station(ctx, &station);
        }
        // Dispatch sweeps to the right tracker, registering devices lazily.
        let batches = self.source.drain();
        let mut solved = 0usize;
        for batch in batches {
            if !self.has_device(&batch.serial) {
                if self.config.device_layouts.contains_key(&batch.serial) {
                    if let Err(err) = self.register_device(ctx, &batch.serial) {
                        tracing::debug!(serial = batch.serial, error = %err, "cannot register device");
                        continue;
                    }
                } else {
                    // Unknown device: say so loudly instead of silently
                    // pretending it does not exist.
                    ctx.emit(RuntimeEvent::ProviderError {
                        provider: self.provider_id().to_string(),
                        message: format!(
                            "sweeps from unconfigured device {} (no sensor layout)",
                            batch.serial
                        ),
                    });
                    continue;
                }
            }
            let mut trackers = self.trackers.write().unwrap();
            if let Some(tracker) = trackers.get_mut(&batch.serial) {
                for sample in batch.samples {
                    tracker.push_sample(sample);
                }
            }
        }
        // Solve one frame per device at tracker rate, then publish every
        // device's time-aligned pose so the registry always has a current
        // answer for this frame (and a `Lost` one when it does not).
        let serials: Vec<String> = self.trackers.read().unwrap().keys().cloned().collect();
        for serial in serials {
            let mut trackers = self.trackers.write().unwrap();
            let Some(tracker) = trackers.get_mut(&serial) else {
                continue;
            };
            if tracker.pending() > 0 {
                match tracker.solve_frame() {
                    Ok(_) => solved += 1,
                    Err(_) => {
                        // A single unsolvable frame is normal (temporary
                        // occlusion); only sustained failure is escalated by
                        // the quality metrics.
                    }
                }
            }
            let Some(id) = self.devices.read().unwrap().get(&serial).copied() else {
                continue;
            };
            match tracker.tick(now) {
                Some(pose) => ctx.publish_pose(id, pose),
                None => {
                    // No honest estimate: mark lost instead of reusing a stale
                    // pose (the registry consumer must know).
                    let mut lost = openvrx_core::pose::Pose::default()
                        .with_result(TrackingResult::Lost);
                    lost.timestamp = now;
                    ctx.publish_pose(id, lost);
                }
            }
        }
        if solved > 0 {
            tracing::trace!(solved, "lighthouse frames solved");
        }
    }

    fn supports_class(&self, class: DeviceClass) -> bool {
        matches!(
            class,
            DeviceClass::GenericTracker | DeviceClass::Controller | DeviceClass::HeadMountedDisplay
        )
    }

    fn tracking_quality(&self, id: DeviceId) -> Option<openvrx_core::device::TrackingQualityInfo> {
        let serial = self
            .devices
            .read()
            .unwrap()
            .iter()
            .find(|(_, device)| **device == id)
            .map(|(serial, _)| serial.clone())?;
        let trackers = self.trackers.read().unwrap();
        trackers.get(&serial).map(|tracker| tracker.pipeline().quality_info())
    }

    fn rescan(&self, ctx: &ProviderContext) -> OpenResult<()> {
        // Re-register every configured device: hardware that went away and
        // came back must not be lost forever.
        let serials: Vec<String> = self.config.device_layouts.keys().cloned().collect();
        for serial in serials {
            if self.device_id(&serial).is_none() {
                self.register_device(ctx, &serial)?;
            }
        }
        Ok(())
    }
}

/// Publish helper used by the runtime tick: push each tracker's current pose.
///
/// The provider's own `poll` solves frames; this is called by the runtime at
/// frame rate so poses are time-aligned with rendering.
pub fn publish_poses(provider: &LighthouseProvider, ctx: &ProviderContext, now: Timestamp) {
    for (serial, id) in provider.devices.read().unwrap().iter() {
        let mut trackers = provider.trackers.write().unwrap();
        if let Some(tracker) = trackers.get_mut(serial) {
            match tracker.tick(now) {
                Some(pose) => ctx.publish_pose(*id, pose),
                None => {
                    // No honest estimate: mark lost instead of reusing a stale
                    // pose (the registry consumer must know).
                    let mut lost = openvrx_core::pose::Pose::default().with_result(TrackingResult::Lost);
                    lost.timestamp = now;
                    ctx.publish_pose(*id, lost);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Minimal in-memory transport for tests.
    struct TestSource {
        batches: std::sync::Mutex<Vec<SweepSampleBatch>>,
        started: std::sync::atomic::AtomicBool,
    }

    impl ProviderInfo for TestSource {
        fn provider_id(&self) -> &str {
            "lighthouse-test"
        }
        fn display_name(&self) -> &str {
            "Lighthouse Test Transport"
        }
        fn version(&self) -> (u16, u16, u16) {
            (0, 1, 0)
        }
        fn is_simulation(&self) -> bool {
            true
        }
    }

    impl SweepSource for TestSource {
        fn start(&self) -> OpenResult<()> {
            self.started.store(true, std::sync::atomic::Ordering::SeqCst);
            Ok(())
        }
        fn stop(&self) {
            self.started.store(false, std::sync::atomic::Ordering::SeqCst);
        }
        fn drain(&self) -> Vec<SweepSampleBatch> {
            std::mem::take(&mut *self.batches.lock().unwrap())
        }
    }

    fn station(id: u16, position: Vec3, yaw: f32, tilt: f32) -> crate::solver::BaseStationState {
        crate::solver::BaseStationState {
            id,
            channel: 0,
            generation: crate::solver::Generation::Lighthouse2,
            pose: openvrx_core::pose::Pose::stationary(
                position,
                glam::Quat::from_rotation_y(yaw),
                openvrx_core::time::Timestamp::ZERO,
            ),
            rotor_tilt_rad: tilt,
            calibrated: true,
        }
    }

    use glam::Vec3;

    #[test]
    fn provider_registers_devices_and_publishes_poses() {
        use openvrx_core::provider::ProviderContext;
        use std::sync::atomic::Ordering;

        let events = openvrx_core::events::EventBus::new();
        let registry = Arc::new(openvrx_core::registry::DeviceRegistry::new(events.clone()));
        let time: Arc<dyn openvrx_core::time::TimeSource> =
            Arc::new(openvrx_core::time::SystemClock::new());
        let ctx = ProviderContext::new(Arc::clone(&registry), events, time);

        let source = Arc::new(TestSource {
            batches: std::sync::Mutex::new(Vec::new()),
            started: std::sync::atomic::AtomicBool::new(false),
        });
        let mut layouts = BTreeMap::new();
        layouts.insert(
            "TEST-0001".to_string(),
            crate::solver::SensorLayout::new(vec![
                Vec3::new(-0.03, -0.03, 0.0),
                Vec3::new(0.03, -0.03, 0.0),
                Vec3::new(0.03, 0.03, 0.0),
                Vec3::new(-0.03, 0.03, 0.0),
            ]),
        );
        let provider = LighthouseProvider::new(
            Arc::clone(&source) as Arc<dyn SweepSource>,
            LighthouseProviderConfig {
                device_layouts: layouts,
                base_stations: vec![
                    station(1, Vec3::new(2.0, 2.5, 0.0), -0.4, 0.2),
                    station(2, Vec3::new(-2.0, 2.5, 1.0), std::f32::consts::PI + 0.4, -0.2),
                ],
                ..Default::default()
            },
        );
        provider.start(&ctx).expect("start");
        assert!(source.started.load(Ordering::SeqCst));
        let id = provider.device_id("TEST-0001").expect("registered");
        assert!(registry.get(id).is_some());
        // Both calibrated base stations are published as tracking references
        // with their calibrated pose.
        let references: Vec<_> = registry
            .snapshot()
            .into_iter()
            .filter(|d| d.descriptor.class == DeviceClass::TrackingReference)
            .collect();
        assert_eq!(references.len(), 2);
        assert!(references.iter().all(|d| d.pose.result == TrackingResult::Valid));
        assert!(references
            .iter()
            .any(|d| (d.pose.position - Vec3::new(2.0, 2.5, 0.0)).length() < 1e-6));

        // Feed one frame of synthetic sweeps through the transport.
        let truth = crate::solver::PoseEstimate {
            position: Vec3::new(0.2, 1.2, 0.0),
            orientation: glam::Quat::IDENTITY,
        };
        let mut samples = crate::solver::synthesize_samples(
            truth,
            &provider.config.device_layouts["TEST-0001"],
            &provider.config.base_stations,
        );
        // Stamp the samples "recently": the tracker gates stale observations.
        let now = openvrx_core::time::Timestamp::from_ns(1_000_000_000);
        for sample in &mut samples {
            sample.timestamp = openvrx_core::time::Timestamp::from_ns(999_000_000);
        }
        source.batches.lock().unwrap().push(SweepSampleBatch {
            serial: "TEST-0001".into(),
            samples,
        });
        provider.poll(&ctx, std::time::Duration::from_millis(1));

        publish_poses(&provider, &ctx, now);
        let pose = registry.pose(id).expect("published pose");
        assert!(pose.result.is_valid());
        assert!((pose.position - truth.position).length() < 0.01);
        // The pipeline's measurements are reported for the device.
        let quality = provider.tracking_quality(id).expect("quality for a tracked device");
        assert!(quality.confidence >= 0.0 && quality.confidence <= 1.0);

        // Live re-tuning reaches the running tracker.
        let mut tuned = openvrx_tracking::pipeline::TrackingConfig::default();
        tuned.smoothing.enabled = true;
        provider.set_tracking_config(tuned);
        assert!(provider.tracking_config().smoothing.enabled);
        assert!(provider.trackers.read().unwrap()["TEST-0001"].pipeline().config().smoothing.enabled);
        provider.stop();
        assert!(!source.started.load(Ordering::SeqCst));
    }
}

/// SteamVR's artwork for a base station of `generation`.
fn base_station_appearance(generation: crate::solver::Generation) -> openvrx_core::device::DeviceAppearance {
    let model = match generation {
        crate::solver::Generation::Lighthouse1 => "lh_basestation_vive",
        crate::solver::Generation::Lighthouse2 => "lh_basestation_valve_gen2",
    };
    openvrx_core::device::DeviceAppearance::new(Some(model), Some("lighthouse"), Some("TrackingReference"))
}

/// SteamVR's artwork for a lighthouse-tracked device, by its model name.
/// Unknown models get no render model (front-ends show a generic one).
fn tracker_appearance(model: &str) -> openvrx_core::device::DeviceAppearance {
    use openvrx_core::device::DeviceAppearance;
    let m = model.to_ascii_lowercase();
    if m.contains("tundra") {
        DeviceAppearance::new(Some("{tundra_labs}tundra_tracker"), Some("tundra_labs"), Some("Tracker"))
    } else if m.contains("tracker") && (m.contains("1.0") || m.contains("2018")) {
        DeviceAppearance::new(Some("{htc}vr_tracker_vive_1_0"), Some("htc"), Some("Tracker"))
    } else if m.contains("tracker") {
        DeviceAppearance::new(Some("{htc}vr_tracker_vive_3_0"), Some("htc"), Some("Tracker"))
    } else {
        DeviceAppearance::new(None, Some("lighthouse"), None)
    }
}
