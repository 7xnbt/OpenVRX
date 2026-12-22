//! Turning a controller or tracker off, as the panels show it.
//!
//! [`Request::TurnOffDevice`](crate::Request::TurnOffDevice) asks the
//! device's driver, the way SteamVR's "Turn off controller" does.  Whether the
//! device went off only shows afterwards: it disconnects.  A driver may also
//! ignore the request, so the panels wait for that a while ([`PATIENCE`]),
//! and then tell the user that the device stayed on, instead of pretending.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use openvrx_core::device::{DeviceClass, DeviceSnapshot};

/// How long a device may take to go off.  Controllers of `lighthouse` take
/// a second or two.
pub const PATIENCE: Duration = Duration::from_secs(10);

/// What the panels say when a device's driver can't turn it off.
pub const CANT: &str = "Its driver can't turn it off.";

/// Whether the panels offer to turn off devices of this kind: controllers
/// and trackers, as in SteamVR.  The headset and base stations aren't
/// turned off this way.
pub fn offered_for(class: DeviceClass) -> bool {
    matches!(class, DeviceClass::Controller | DeviceClass::GenericTracker)
}

/// Whether a device can be turned off now: it is a kind that is offered, it
/// is on, and its driver says it can do it.
pub fn possible(device: &DeviceSnapshot) -> bool {
    offered_for(device.descriptor.class) && device.connected && device.can_power_off
}

/// The devices that were asked to turn off, until they went off or the
/// patience ran out.
#[derive(Debug, Default, Clone)]
pub struct TurningOff {
    asked: HashMap<u32, Instant>,
}

impl TurningOff {
    /// The runtime has asked the device's driver, at `at`.
    pub fn asked(&mut self, device: u32, at: Instant) {
        self.asked.insert(device, at);
    }

    /// Whether the device is on its way off.
    pub fn is_turning(&self, device: u32) -> bool {
        self.asked.contains_key(&device)
    }

    /// Look at the devices as `(id, connected)`.  Those that went off, or are
    /// gone, are done with.  Returns the ones that are still on after
    /// [`PATIENCE`], once each.
    pub fn check(&mut self, devices: impl IntoIterator<Item = (u32, bool)>, now: Instant) -> Vec<u32> {
        let on: HashMap<u32, bool> = devices.into_iter().collect();
        let mut stayed = Vec::new();
        self.asked.retain(|device, at| {
            if !on.get(device).copied().unwrap_or(false) {
                return false;
            }
            if now.saturating_duration_since(*at) >= PATIENCE {
                stayed.push(*device);
                return false;
            }
            true
        });
        stayed.sort_unstable();
        stayed
    }

    /// Forget everything, for instance when the runtime is gone.
    pub fn clear(&mut self) {
        self.asked.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_device_is_off_when_it_disconnects_and_stays_on_otherwise() {
        let start = Instant::now();
        let mut turning = TurningOff::default();
        turning.asked(1, start);
        turning.asked(2, start);
        turning.asked(3, start);
        assert!(turning.check([(1, true), (2, true), (3, true)], start + Duration::from_secs(1)).is_empty());
        assert!(turning.is_turning(1) && turning.is_turning(2));
        // One went off, one is gone from the list altogether.
        assert!(turning.check([(1, false), (3, true)], start + Duration::from_secs(2)).is_empty());
        assert!(!turning.is_turning(1) && !turning.is_turning(2) && turning.is_turning(3));
        // The third one's driver ignored the request.
        assert_eq!(turning.check([(3, true)], start + PATIENCE), [3]);
        assert!(turning.check([(3, true)], start + PATIENCE * 2).is_empty(), "it is told once");
        assert!(!turning.is_turning(3));
    }

    #[test]
    fn only_controllers_and_trackers_are_offered() {
        for class in [DeviceClass::Controller, DeviceClass::GenericTracker] {
            assert!(offered_for(class));
        }
        for class in [DeviceClass::HeadMountedDisplay, DeviceClass::TrackingReference, DeviceClass::DisplayRedirect] {
            assert!(!offered_for(class));
        }
    }
}
