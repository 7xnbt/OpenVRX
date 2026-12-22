//! A driver as the runtime sees it: a source of devices like any other.

use std::sync::Arc;

use openvrx_core::components::{ComponentKind, HapticEvent};
use openvrx_core::device::{DeviceClass, DeviceId, TrackingQualityInfo};
use openvrx_core::error::OpenResult;
use openvrx_core::provider::{DeviceProvider, ProviderContext, ProviderInfo};

use crate::driver::{Driver, NO_DEVICE};
use crate::driver_host::DriverHost;
use crate::find::DriverSource;
use crate::openvr::numbers::{component, event};
use crate::openvr::EventData;
use crate::status::DriverState;

/// One installed driver.  It's loaded while this is started.
pub(crate) struct DriverProvider {
    host: Arc<DriverHost>,
    number: usize,
}

impl DriverProvider {
    pub fn new(host: Arc<DriverHost>, number: usize) -> Self {
        Self { host, number }
    }

    fn driver(&self) -> &Driver {
        self.host.driver(self.number)
    }
}

impl ProviderInfo for DriverProvider {
    fn provider_id(&self) -> &str {
        self.driver().name()
    }

    fn display_name(&self) -> &str {
        self.driver().name()
    }

    /// Always zero: a driver has no way to tell its version.
    fn version(&self) -> (u16, u16, u16) {
        (0, 0, 0)
    }

    /// SteamVR's `null` driver makes up a headset.  Whether others do nobody
    /// can tell.
    fn is_simulation(&self) -> bool {
        let installed = &self.driver().installed;
        installed.source == DriverSource::SteamVr && installed.name == "null"
    }
}

impl DeviceProvider for DriverProvider {
    /// Returns at once.  The driver's devices come when it's ready, which can
    /// take many seconds; a failure is reported as an event.
    fn start(&self, context: &ProviderContext) -> OpenResult<()> {
        Ok(self.host.start(self.number, context)?)
    }

    /// Returns when the driver is gone, or after some seconds if it doesn't
    /// go.
    fn stop(&self) {
        self.host.stop(self.number);
    }

    fn supports_class(&self, _class: DeviceClass) -> bool {
        self.driver().state() == DriverState::Running
    }

    /// Running drivers look for new devices all the time.  One that couldn't
    /// start, for instance because its headset wasn't connected, gets another
    /// try.
    fn rescan(&self, context: &ProviderContext) -> OpenResult<()> {
        match self.driver().state() {
            DriverState::Stopped | DriverState::Failed => self.start(context),
            _ => Ok(()),
        }
    }

    /// Calls the device's `EnterStandby`, as SteamVR does for "Turn off
    /// controller", on the drivers' thread.  Only for an active device of this
    /// driver.
    fn turn_off(&self, id: DeviceId) -> bool {
        let active = self.driver().run().and_then(|run| run.device_by_id(id)).is_some_and(|device| device.active());
        active && self.host.turn_off(id).is_ok()
    }

    fn trigger_haptic(&self, id: DeviceId, index: Option<u32>, vibration: HapticEvent) -> bool {
        let driver = self.driver();
        let Some((run, device)) = driver.run().and_then(|run| run.device_by_id(id).map(|device| (run, device))) else {
            return false;
        };
        let components = device.entry.components();
        let index = index.or_else(|| components.all().iter().position(|c| c.kind == ComponentKind::Haptic).map(|place| place as u32));
        let motor = index.and_then(|index| components.get(index).filter(|c| c.kind == ComponentKind::Haptic).and(component::handle(id, index)));
        let Some(motor) = motor.filter(|_| device.active()) else {
            return false;
        };
        let data = EventData::default()
            .with(0, &device.container().to_le_bytes())
            .with(8, &motor.to_le_bytes())
            .with(16, &vibration.duration_secs.to_le_bytes())
            .with(20, &vibration.frequency_hz.to_le_bytes())
            .with(24, &vibration.amplitude.to_le_bytes());
        driver.push_event(event::HAPTIC_VIBRATION, NO_DEVICE, data, run.context.now());
        true
    }

    /// Only while OpenVRX's tracking filters are on for drivers' devices:
    /// otherwise nothing measures it.
    fn tracking_quality(&self, id: DeviceId) -> Option<TrackingQualityInfo> {
        self.driver().run().and_then(|run| run.device_by_id(id)).and_then(|_| self.host.tracking_quality(id))
    }
}
