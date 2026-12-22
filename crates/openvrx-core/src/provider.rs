//! Device providers: the extension point every hardware backend and native
//! driver implements.
//!
//! A provider owns one family of devices (a USB HID backend, the lighthouse
//! tracker, a native SteamVR driver, the simulator).  The runtime never talks
//! to hardware directly; it starts providers, polls the cheap ones and lets the
//! expensive ones run their own threads.  Everything a provider learns about the
//! world reaches the rest of the system through [`ProviderContext`].

use std::sync::Arc;

use crate::components::HapticEvent;
use crate::device::{BatteryStatus, DeviceDescriptor, DeviceId, InputState};
use crate::display::HeadsetDisplay;
use crate::events::{EventBus, RuntimeEvent};
use crate::pose::Pose;
use crate::properties::{PropertyId, PropertyValue};
use crate::registry::DeviceRegistry;
use crate::time::{TimeSource, Timestamp};

/// Runtime services handed to a provider on start.
#[derive(Clone)]
pub struct ProviderContext {
    registry: Arc<DeviceRegistry>,
    events: EventBus,
    time: Arc<dyn TimeSource>,
}

impl ProviderContext {
    /// Build a context.  Normally done by [`crate::Runtime`].
    pub fn new(
        registry: Arc<DeviceRegistry>,
        events: EventBus,
        time: Arc<dyn TimeSource>,
    ) -> Self {
        Self {
            registry,
            events,
            time,
        }
    }

    /// The registry the provider publishes into.
    pub fn registry(&self) -> &Arc<DeviceRegistry> {
        &self.registry
    }

    /// Event bus for advisory events.
    pub fn events(&self) -> &EventBus {
        &self.events
    }

    /// The shared clock; use it for timestamps so every subsystem agrees.
    pub fn time(&self) -> &dyn TimeSource {
        &*self.time
    }

    /// Current timestamp from the shared clock.
    pub fn now(&self) -> Timestamp {
        self.time.now()
    }

    /// Register a device; returns the registry entry with its final id.
    pub fn register_device(
        &self,
        descriptor: DeviceDescriptor,
    ) -> crate::error::OpenResult<Arc<crate::registry::DeviceEntry>> {
        self.registry.register(descriptor, self.now())
    }

    /// Unregister a device entirely.
    pub fn unregister_device(&self, id: DeviceId) {
        self.registry.remove(id, self.now())
    }

    /// Publish a pose for a device.
    pub fn publish_pose(&self, id: DeviceId, pose: Pose) {
        if let Some(entry) = self.registry.get(id) {
            entry.publish_pose(pose, self.now(), &self.events);
        }
    }

    /// Publish an input sample.
    pub fn publish_input(&self, id: DeviceId, input: InputState) {
        if let Some(entry) = self.registry.get(id) {
            entry.publish_input(input, self.now());
        }
    }

    /// Publish a battery status.
    pub fn publish_battery(&self, id: DeviceId, battery: Option<BatteryStatus>) {
        if let Some(entry) = self.registry.get(id) {
            entry.publish_battery(battery);
        }
    }

    /// Publish the display modes a headset supports.
    pub fn publish_display_modes(&self, id: DeviceId, modes: Vec<crate::device::DisplayMode>) {
        if let Some(entry) = self.registry.get(id) {
            entry.publish_display_modes(modes);
        }
    }

    /// Publish a property of a device.
    pub fn set_property(&self, id: DeviceId, property: PropertyId, value: PropertyValue) {
        if let Some(entry) = self.registry.get(id) {
            entry.set_property(property, value, &self.events);
        }
    }

    /// Publish a headset's display, or withdraw it.  The compositor starts
    /// and stops with it.
    pub fn publish_display(&self, id: DeviceId, display: Option<Arc<dyn HeadsetDisplay>>) {
        if let Some(entry) = self.registry.get(id) {
            entry.publish_display(display, &self.events);
        }
    }

    /// Report that a device came or went (see
    /// [`crate::registry::DeviceEntry::set_connected`]).
    pub fn set_connected(&self, id: DeviceId, connected: bool) {
        if let Some(entry) = self.registry.get(id) {
            entry.set_connected(connected, self.now(), &self.events);
        }
    }

    /// Mark a device as disconnected but keep its entry.
    pub fn mark_disconnected(&self, id: DeviceId) {
        self.registry.mark_disconnected(id, self.now());
    }

    /// Publish an advisory event.
    pub fn emit(&self, event: RuntimeEvent) {
        self.events.publish(event);
    }
}

/// Static metadata every provider exposes for the UI and driver manager.
pub trait ProviderInfo {
    /// Stable id used in config files and driver matching.
    fn provider_id(&self) -> &str;
    /// Human readable name.
    fn display_name(&self) -> &str;
    /// Version of the provider implementation.
    fn version(&self) -> (u16, u16, u16);
    /// True when the provider talks to real hardware (as opposed to simulation).
    fn is_simulation(&self) -> bool {
        false
    }
}

/// A source of tracked devices.
///
/// Implementors must be cheap to send between threads and callable from several
/// runtime threads (`Sync`).  `poll` is invoked on a fixed cadence by the
/// runtime for providers that are cheap to tick; providers doing blocking I/O
/// or hardware scanning should spawn their own thread in [`DeviceProvider::start`]
/// and keep `poll` empty.
pub trait DeviceProvider: ProviderInfo + Send + Sync {
    /// Called once when the runtime enables the provider.  All registration of
    /// devices may happen here or lazily on the first polling iterations.
    fn start(&self, ctx: &ProviderContext) -> crate::error::OpenResult<()>;

    /// Called once on shutdown / disable.
    fn stop(&self);

    /// Cheap per-tick work.  `budget` is the wall clock the runtime can afford
    /// for this tick; implementations should respect it.
    fn poll(&self, _ctx: &ProviderContext, _budget: std::time::Duration) {}

    /// True when the provider can handle the given device class right now.
    fn supports_class(&self, class: crate::device::DeviceClass) -> bool;

    /// Optional: run a blocking scan for new hardware (used by the UI
    /// "rescan devices" action).  The default does nothing.
    fn rescan(&self, _ctx: &ProviderContext) -> crate::error::OpenResult<()> {
        Ok(())
    }

    /// Optional: activate / deactivate a device (e.g. exclusive ownership).
    fn set_device_activated(&self, _id: DeviceId, _active: bool) {}

    /// Optional: vibrate a device.  `component` is the index of a haptic
    /// component, `None` for the device's only one.  Returns whether the
    /// request was passed on.
    fn trigger_haptic(&self, _id: DeviceId, _component: Option<u32>, _event: HapticEvent) -> bool {
        false
    }

    /// Optional: have a device turn itself off, as SteamVR's "Turn off
    /// controller" does.  Returns whether the request was passed on to the
    /// device's driver; the device is off once it disconnects, and a driver
    /// may also ignore the request.  The default can't turn anything off.
    fn turn_off(&self, _id: DeviceId) -> bool {
        false
    }

    /// Optional: hand text to the driver of a device and return its answer.
    /// Only the two ends know what it means.  `None` when the device's driver
    /// can't be asked.
    fn debug_request(&self, _id: DeviceId, _request: &str) -> Option<String> {
        None
    }

    /// Optional: tracking quality the provider measured for one of its
    /// devices.  Providers without a tracking pipeline return `None` rather
    /// than inventing numbers.
    fn tracking_quality(&self, _id: DeviceId) -> Option<crate::device::TrackingQualityInfo> {
        None
    }
}

/// Shared reference to a provider.
pub type ProviderRef = Arc<dyn DeviceProvider>;

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering};
    use crate::device::DeviceClass;

    struct TestProvider {
        started: AtomicBool,
    }

    impl ProviderInfo for TestProvider {
        fn provider_id(&self) -> &str {
            "test"
        }
        fn display_name(&self) -> &str {
            "Test Provider"
        }
        fn version(&self) -> (u16, u16, u16) {
            (1, 0, 0)
        }
    }

    impl DeviceProvider for TestProvider {
        fn start(&self, _ctx: &ProviderContext) -> crate::error::OpenResult<()> {
            self.started.store(true, Ordering::SeqCst);
            Ok(())
        }
        fn stop(&self) {}
        fn supports_class(&self, class: DeviceClass) -> bool {
            class == DeviceClass::GenericTracker
        }
    }

    #[test]
    fn provider_can_register_and_publish() {
        let events = EventBus::new();
        let registry = Arc::new(DeviceRegistry::new(events.clone()));
        let time: Arc<dyn TimeSource> = Arc::new(crate::time::SystemClock::new());
        let ctx = ProviderContext::new(Arc::clone(&registry), events, time);
        let provider = Arc::new(TestProvider {
            started: AtomicBool::new(false),
        });
        provider.start(&ctx).unwrap();
        assert!(provider.started.load(Ordering::SeqCst));

        let id = ctx
            .register_device(DeviceDescriptor {
                id: DeviceId::INVALID,
                class: DeviceClass::GenericTracker,
                serial: "T-1".into(),
                model: "Tracker".into(),
                manufacturer: "OpenVRX".into(),
                tracking_system: "test".into(),
                provider: "test".into(),
                firmware: "0".into(),
                interfaces: vec![],
                autospawn: true,
                handedness: None,
                appearance: Default::default(),
            })
            .unwrap()
            .id();

        let mut pose = Pose::identity_valid();
        pose.position = crate::math::clamp_vec3(glam::Vec3::new(0.1, 0.0, -0.2), 10.0);
        ctx.publish_pose(id, pose);
        let stored = registry.pose(id).unwrap();
        assert_eq!(stored.position.x, 0.1);
        assert!(provider.supports_class(DeviceClass::GenericTracker));
        assert!(!provider.supports_class(DeviceClass::Controller));
    }
}