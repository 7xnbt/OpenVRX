//! Made-up hardware, to use OpenVRX without any: a headset and controllers
//! that move by a script, and for products with base stations a tracker whose
//! position is solved from simulated laser sweeps.

use std::collections::BTreeMap;
use std::sync::Arc;

use openvrx_core::runtime::Runtime;
use openvrx_lighthouse::{LighthouseProvider, LighthouseProviderConfig, SensorLayout};
use openvrx_sim::{simulated_room_for, HardwareProfile, MotionScript, OrientationScript, SimulatedHeadsetProvider, SimulatedLighthouseSource};
use openvrx_tracking::pipeline::TrackingConfig;

/// Serial number of the simulated tracker.
const TRACKER: &str = "SIM-LH-1";

/// The simulated devices.
pub struct Simulation {
    /// Product being imitated.
    pub profile: HardwareProfile,
    headset: Arc<SimulatedHeadsetProvider>,
    tracker: Option<Arc<LighthouseProvider>>,
}

impl Simulation {
    /// Make them up.
    pub fn new(profile: HardwareProfile, tracking: &TrackingConfig) -> Self {
        tracing::info!(profile = profile.key(), "simulated hardware: {}", profile.spec().label);
        Self {
            profile,
            headset: Arc::new(SimulatedHeadsetProvider::with_tracking(simulated_room_for(profile), tracking.clone())),
            tracker: profile.spec().lighthouse.is_some().then(|| tracker(profile, tracking)),
        }
    }

    /// Hand them to the runtime.
    pub fn add_to(&self, runtime: &Runtime) {
        runtime.add_provider(Arc::clone(&self.headset) as _);
        if let Some(tracker) = &self.tracker {
            runtime.add_provider(Arc::clone(tracker) as _);
        }
    }

    /// Change how their positions are filtered.
    pub fn set_tracking(&self, tracking: &TrackingConfig) {
        self.headset.set_tracking_config(tracking.clone());
        if let Some(tracker) = &self.tracker {
            tracker.set_tracking_config(tracking.clone());
        }
    }
}

/// A tracker worn on the hip, whose sweeps go through the real solver and
/// filter.
fn tracker(profile: HardwareProfile, tracking: &TrackingConfig) -> Arc<LighthouseProvider> {
    let room = simulated_room_for(profile);
    let layout = room.sensor_layout.clone().unwrap_or_else(|| SensorLayout::new(vec![]));
    let source = Arc::new(SimulatedLighthouseSource::new(TRACKER, layout.clone(), room.base_stations.clone()));
    // It follows the body's sway and faces forward.
    source.set_device_script(
        TRACKER,
        [0.0, 0.98, 0.06],
        MotionScript::Sway { amplitude: [0.05, 0.01, 0.04], period_secs: [7.3, 3.1, 9.7] },
        OrientationScript::LookAround { yaw: 0.0, pitch: 0.0, yaw_amplitude: 0.2, pitch_amplitude: 0.03, period_secs: 11.0 },
    );
    let model = match profile {
        HardwareProfile::Generic => "Simulated puck (hip)",
        _ => "VIVE Tracker 3.0 (simulated, hip)",
    };
    Arc::new(LighthouseProvider::new(
        source,
        LighthouseProviderConfig {
            device_layouts: BTreeMap::from([(TRACKER.to_owned(), layout)]),
            device_models: BTreeMap::from([(TRACKER.to_owned(), (model.to_owned(), "OpenVRX Simulator".to_owned()))]),
            base_stations: room.base_stations.clone(),
            tracking: tracking.clone(),
        },
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use openvrx_core::device::DeviceClass;

    #[test]
    fn tracking_settings_reach_the_devices_while_they_run() {
        let runtime = Runtime::new();
        let simulation = Simulation::new(HardwareProfile::Generic, &TrackingConfig::default());
        simulation.add_to(&runtime);
        runtime.start().unwrap();
        let mut tracking = TrackingConfig::default();
        tracking.smoothing.enabled = true;
        tracking.prediction.lookahead_secs = 0.015;
        simulation.set_tracking(&tracking);
        assert!(simulation.headset.tracking().smoothing.enabled);
        assert_eq!(simulation.tracker.as_ref().unwrap().tracking_config().prediction.lookahead_secs, 0.015);

        let devices = runtime.registry().snapshot();
        let count = |class| devices.iter().filter(|d| d.descriptor.class == class).count();
        assert_eq!((count(DeviceClass::HeadMountedDisplay), count(DeviceClass::TrackingReference)), (1, 2));
        runtime.shutdown();
    }
}
