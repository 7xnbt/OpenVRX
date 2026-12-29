//! Runtime event bus.
//!
//! Providers, the compositor and the IPC layer all need to react to things
//! like "controller just paired" or "user entered the dashboard".  The bus is
//! a broadcast channel so every subsystem can subscribe independently and
//! misses simply cost them one event rather than stalling the emitter.

use std::sync::Arc;

use tokio::sync::broadcast;

use crate::device::DeviceId;
use crate::time::Timestamp;

/// Capacity of the event bus.  Events are advisory; dropping is preferred over
/// unbounded memory growth, and subscribers that fall behind resyncing from the
/// registry snapshot instead of the event log.
const EVENT_CAPACITY: usize = 2048;

/// Where the room can be set up: in the app on the PC, or in the dashboard in
/// the headset.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SetupPlace {
    /// On the PC.
    Pc,
    /// In the headset.
    Headset,
}

/// Application-level events crossing subsystem boundaries.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum RuntimeEvent {
    /// A device provider registered a new device.
    DeviceAdded { device: DeviceId, at: Timestamp },
    /// A provider removed a device (unplug, sleep, driver unload).
    DeviceRemoved { device: DeviceId, at: Timestamp },
    /// A device's class or input layout was re-enumerated.
    DeviceUpdated { device: DeviceId, at: Timestamp },
    /// One of a device's properties changed (see [`crate::properties`]).
    PropertyChanged { device: DeviceId, property: u32 },
    /// A headset's display appeared, changed or went away.
    DisplayChanged { device: DeviceId },
    /// VR hardware was plugged in.  `key` names the product.
    HardwareConnected { key: String, name: String },
    /// VR hardware was unplugged.
    HardwareDisconnected { key: String, name: String },
    /// The device's tracking result changed (valid -> lost -> valid).
    TrackingStateChanged {
        device: DeviceId,
        result: crate::pose::TrackingResult,
        at: Timestamp,
    },
    /// A device was activated for use by applications.
    DeviceActivated { device: DeviceId },
    /// A device was deactivated (used by another runtime, user disabled it).
    DeviceDeactivated { device: DeviceId },
    /// The user entered the VR dashboard / standing overlay.
    DashboardOpened { at: Timestamp },
    /// The user left the dashboard.
    DashboardClosed { at: Timestamp },
    /// An application connected over IPC and identified itself.
    ApplicationLaunched {
        app_key: String,
        pid: Option<u32>,
    },
    /// The last VR application exited.
    ApplicationExited { app_key: String },
    /// Somebody changed the runtime's settings.  Whoever shows or edits them
    /// should read them again.
    SettingsChanged,
    /// The room was set up anew, or its seated origin was moved.
    RoomChanged,
    /// Somebody is drawing the edge of the room: the line so far, x and z in
    /// the tracking space.  Without points it is over.
    RoomDrawing {
        line: Vec<[f32; 2]>,
        /// It can't be used the way it is.
        wrong: bool,
        /// Where it is drawn, if whoever draws has said so.
        #[serde(default)]
        by: Option<SetupPlace>,
    },
    /// Somebody began to set up the room or ended that, or the room belongs
    /// to another tracking space.  Whoever shows the room should read it
    /// again.
    RoomStatusChanged,
    /// The runtime is shutting down; subscribers should release hardware fast.
    ShuttingDown,
    /// A driver/provider failed; carries enough text to diagnose the device.
    ProviderError { provider: String, message: String },
    /// A driver isn't needed now, because its headset isn't connected.
    ProviderUnused { provider: String, message: String },
    /// Play area boundary crossed by a tracked device (chaperone breach).
    BoundaryCrossed {
        device: DeviceId,
        distance: f32,
    },
    /// System notifications (low battery, base station lost, driver update).
    Notification {
        level: NotificationLevel,
        text: String,
    },
}

/// Severity of a notification surfaced to the user.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum NotificationLevel {
    Info,
    Warning,
    Error,
}

impl RuntimeEvent {
    /// Device id this event concerns, if any.
    pub fn device(&self) -> Option<DeviceId> {
        match self {
            RuntimeEvent::DeviceAdded { device, .. }
            | RuntimeEvent::DeviceRemoved { device, .. }
            | RuntimeEvent::DeviceUpdated { device, .. }
            | RuntimeEvent::PropertyChanged { device, .. }
            | RuntimeEvent::DisplayChanged { device }
            | RuntimeEvent::TrackingStateChanged { device, .. }
            | RuntimeEvent::DeviceActivated { device }
            | RuntimeEvent::DeviceDeactivated { device }
            | RuntimeEvent::BoundaryCrossed { device, .. } => Some(*device),
            _ => None,
        }
    }
}

/// Broadcast bus of [`RuntimeEvent`]s.
#[derive(Debug, Clone)]
pub struct EventBus {
    tx: broadcast::Sender<RuntimeEvent>,
}

impl EventBus {
    /// Create a new empty bus.
    pub fn new() -> Self {
        let (tx, _rx) = broadcast::channel(EVENT_CAPACITY);
        Self { tx }
    }

    /// Subscribe to all events; the receiver lags when the consumer is slow.
    pub fn subscribe(&self) -> broadcast::Receiver<RuntimeEvent> {
        self.tx.subscribe()
    }

    /// Publish an event.  Never blocks; with no subscribers the event is
    /// dropped silently, which is intended (events are advisory).
    pub fn publish(&self, event: RuntimeEvent) {
        let _ = self.tx.send(event);
    }

    /// Number of live subscribers.  Used by tests and diagnostics.
    pub fn subscriber_count(&self) -> usize {
        self.tx.receiver_count()
    }
}

impl Default for EventBus {
    fn default() -> Self {
        Self::new()
    }
}

/// Convenience alias for shared bus references.
pub type SharedEventBus = Arc<EventBus>;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn events_reach_subscribers() {
        let bus = EventBus::new();
        let mut rx = bus.subscribe();
        bus.publish(RuntimeEvent::DashboardOpened {
            at: Timestamp::from_ns(1),
        });
        let event = rx.try_recv().unwrap();
        assert!(matches!(event, RuntimeEvent::DashboardOpened { .. }));
        assert!(bus.subscriber_count() >= 1);
    }

    #[test]
    fn device_events_expose_device() {
        let e = RuntimeEvent::DeviceRemoved {
            device: DeviceId(9),
            at: Timestamp::from_ns(2),
        };
        assert_eq!(e.device(), Some(DeviceId(9)));
    }

    #[test]
    fn non_device_events_have_no_device() {
        assert_eq!(
            RuntimeEvent::ShuttingDown.device(),
            None
        );
    }
}