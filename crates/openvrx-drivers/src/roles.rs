//! What the user wears each tracker for, as in SteamVR's "Manage Trackers".
//!
//! SteamVR keeps a tracker's role in the section `trackers` of its settings,
//! under the tracker's name in the form `/devices/htc/vive_trackerLHR-00000001`
//! and with a value such as `TrackerRole_Waist`.  Programs learn the role
//! from the tracker's kind of controller (`Prop_ControllerType_String`),
//! which then reads `vive_tracker_waist`, and find the tracker at
//! `/user/waist` and the like.
//!
//! OpenVRX does the same.  What a tracker's driver gives as its kind is kept
//! here, the way [`crate::ipd`] keeps the headset's IPD, and while the
//! tracker has a role, the role's kind goes into the registry in its place.
//! A change of a role counts at once: programs read the new kind and hear
//! that the property changed.
//!
//! A device whose driver gives no kind at all gets one made from the name of
//! its tracking system, as from SteamVR: see [`TrackerRoles::settle`].
//!
//! The settings are read as drivers see them, so the roles the user chose
//! in SteamVR count until they are changed in OpenVRX, and OpenVRX's choices
//! go into its own file only.
//!
//! A tracker's name in the settings is, in this order:
//!
//! 1. `/devices/` and its `Prop_RegisteredDeviceType_String`, where its
//!    driver gives one; Valve's `lighthouse` driver gives
//!    `htc/vive_trackerLHR-00000001`;
//! 2. `/devices/<resource root>/<driver's kind><serial number>`, with the
//!    driver's name for a missing resource root;
//! 3. any name in the section that ends with the serial number.
//!
//! The first of these that has a role counts.  New roles go under the name
//! that has one already, or else under the first.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use openvrx_core::device::{DeviceClass, DeviceId};
use openvrx_core::properties::{id as prop, PropertyValue};
use openvrx_core::registry::DeviceEntry;

use crate::device::property_changed;
use crate::driver::{Run, Shared};
use crate::sync::lock;

/// The section of the settings with the roles.
pub const SECTION: &str = "trackers";

/// What the user wears a tracker for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TrackerRole {
    /// Nothing in particular: programs find it at no place on the body.
    None,
    /// Held in the hand.
    Handed,
    LeftFoot,
    RightFoot,
    LeftShoulder,
    RightShoulder,
    LeftElbow,
    RightElbow,
    LeftKnee,
    RightKnee,
    LeftWrist,
    RightWrist,
    LeftAnkle,
    RightAnkle,
    Waist,
    Chest,
    Camera,
    Keyboard,
}

impl TrackerRole {
    /// Every role, in the order of SteamVR's list.
    pub const ALL: [Self; 18] = [
        Self::None,
        Self::Handed,
        Self::LeftFoot,
        Self::RightFoot,
        Self::LeftShoulder,
        Self::RightShoulder,
        Self::LeftElbow,
        Self::RightElbow,
        Self::LeftKnee,
        Self::RightKnee,
        Self::LeftWrist,
        Self::RightWrist,
        Self::LeftAnkle,
        Self::RightAnkle,
        Self::Waist,
        Self::Chest,
        Self::Camera,
        Self::Keyboard,
    ];

    /// Its value in the settings, such as `TrackerRole_Waist`.
    pub fn setting(self) -> &'static str {
        match self {
            Self::None => "TrackerRole_None",
            Self::Handed => "TrackerRole_Handed",
            Self::LeftFoot => "TrackerRole_LeftFoot",
            Self::RightFoot => "TrackerRole_RightFoot",
            Self::LeftShoulder => "TrackerRole_LeftShoulder",
            Self::RightShoulder => "TrackerRole_RightShoulder",
            Self::LeftElbow => "TrackerRole_LeftElbow",
            Self::RightElbow => "TrackerRole_RightElbow",
            Self::LeftKnee => "TrackerRole_LeftKnee",
            Self::RightKnee => "TrackerRole_RightKnee",
            Self::LeftWrist => "TrackerRole_LeftWrist",
            Self::RightWrist => "TrackerRole_RightWrist",
            Self::LeftAnkle => "TrackerRole_LeftAnkle",
            Self::RightAnkle => "TrackerRole_RightAnkle",
            Self::Waist => "TrackerRole_Waist",
            Self::Chest => "TrackerRole_Chest",
            Self::Camera => "TrackerRole_Camera",
            Self::Keyboard => "TrackerRole_Keyboard",
        }
    }

    /// The role a value in the settings stands for.
    pub fn from_setting(text: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|role| role.setting().eq_ignore_ascii_case(text.trim()))
    }

    /// The kind of controller programs see, such as `vive_tracker_waist`;
    /// `None` leaves the driver's own.
    pub fn controller_type(self) -> Option<&'static str> {
        Some(match self {
            Self::None => return None,
            Self::Handed => "vive_tracker_handed",
            Self::LeftFoot => "vive_tracker_left_foot",
            Self::RightFoot => "vive_tracker_right_foot",
            Self::LeftShoulder => "vive_tracker_left_shoulder",
            Self::RightShoulder => "vive_tracker_right_shoulder",
            Self::LeftElbow => "vive_tracker_left_elbow",
            Self::RightElbow => "vive_tracker_right_elbow",
            Self::LeftKnee => "vive_tracker_left_knee",
            Self::RightKnee => "vive_tracker_right_knee",
            Self::LeftWrist => "vive_tracker_left_wrist",
            Self::RightWrist => "vive_tracker_right_wrist",
            Self::LeftAnkle => "vive_tracker_left_ankle",
            Self::RightAnkle => "vive_tracker_right_ankle",
            Self::Waist => "vive_tracker_waist",
            Self::Chest => "vive_tracker_chest",
            Self::Camera => "vive_tracker_camera",
            Self::Keyboard => "vive_tracker_keyboard",
        })
    }
}

/// What is known of a device's kind of controller, besides its role.
#[derive(Debug, Clone, Default)]
struct Kind {
    /// The driver's own, or the one of the input profile it named.  `None`
    /// while it has given none.
    own: Option<PropertyValue>,
    /// What stands in for a missing one, from [`TrackerRoles::settle`] on.
    made: Option<PropertyValue>,
}

impl Kind {
    /// The driver's own kind.  SteamVR takes an empty one for none.
    fn own(&self) -> Option<&str> {
        self.own.as_ref().and_then(PropertyValue::as_str).filter(|kind| !kind.trim().is_empty())
    }

    /// The kind programs see where the device has no role.
    fn seen(&self) -> Option<PropertyValue> {
        if self.own().is_some() || self.made.is_none() {
            self.own.clone()
        } else {
            self.made.clone()
        }
    }
}

/// The kinds of controller drivers gave their devices.
#[derive(Debug, Default)]
pub(crate) struct TrackerRoles {
    kinds: Mutex<HashMap<DeviceId, Kind>>,
}

impl TrackerRoles {
    /// The driver writes a device's kind of controller: `publish` gets what
    /// goes into the registry.  The lock is held meanwhile, so that a change
    /// of the role can't come in between.
    pub fn driver_writes<R>(
        &self,
        shared: &Shared,
        entry: &DeviceEntry,
        value: Option<PropertyValue>,
        publish: impl FnOnce(Option<PropertyValue>) -> R,
    ) -> R {
        let mut kinds = lock(&self.kinds);
        let kind = kinds.entry(entry.id()).or_default();
        kind.own = value;
        publish(published(shared, entry, kind))
    }

    /// Whether the driver has given the device a kind of controller, or one
    /// was taken from its input profile.
    pub fn has_own_type(&self, entry: &DeviceEntry) -> bool {
        lock(&self.kinds).get(&entry.id()).is_some_and(|kind| kind.own().is_some())
    }

    /// The device's kind of controller comes from elsewhere than its driver:
    /// it counts as the driver's own.
    pub fn set_own_type(&self, shared: &Shared, run: &Run, entry: &DeviceEntry, index: u32, kind: &str) {
        let mut kinds = lock(&self.kinds);
        let known = kinds.entry(entry.id()).or_default();
        known.own = Some(PropertyValue::string(kind));
        put(shared, run, entry, index, published(shared, entry, known));
    }

    /// The driver has taken the device into use, and has described it: if it
    /// has given no kind until now, one is made.  SteamVR does so with
    /// headsets, controllers and trackers, from the name of the tracking
    /// system: a Quest is an `oculus_hmd` when it's ALVR's, whose driver
    /// gives neither a kind nor an input profile.
    ///
    /// Programs count on it.  The OpenVR plugin of Unity leaves out every
    /// device without a kind, so such a game doesn't follow the head.
    ///
    /// What the driver gives later still counts, and a tracker's name in the
    /// settings isn't made from this kind.
    pub fn settle(&self, shared: &Shared, run: &Run, entry: &DeviceEntry, index: u32) {
        let descriptor = entry.descriptor();
        let ending = match descriptor.class {
            DeviceClass::HeadMountedDisplay => "hmd",
            DeviceClass::Controller => "controller",
            DeviceClass::GenericTracker => "tracker",
            _ => return,
        };
        let system = entry.with_properties(|properties| properties.string(prop::TRACKING_SYSTEM_NAME).map(str::to_owned));
        let system = system.filter(|system| !system.trim().is_empty()).unwrap_or(descriptor.provider);
        let made = format!("{system}_{ending}");
        let mut kinds = lock(&self.kinds);
        let kind = kinds.entry(entry.id()).or_default();
        if kind.own().is_none() {
            tracing::info!(serial = descriptor.serial, kind = made, "the driver doesn't say what kind of controller the device is; it goes by its tracking system");
        }
        kind.made = Some(PropertyValue::string(&made));
        put(shared, run, entry, index, published(shared, entry, kind));
    }

    /// Look at a device's role again: the settings, or what its name in them
    /// is made of, may have changed.  Other devices than trackers have no
    /// role.
    pub fn apply(&self, shared: &Shared, run: &Run, entry: &DeviceEntry, index: u32) {
        if entry.descriptor().class != DeviceClass::GenericTracker {
            return;
        }
        let kinds = lock(&self.kinds);
        let kind = kinds.get(&entry.id()).cloned().unwrap_or_default();
        put(shared, run, entry, index, published(shared, entry, &kind));
    }

    /// The same for every tracker that is in use.
    pub fn apply_all(&self, shared: &Shared) {
        for driver in &shared.drivers {
            let Some(run) = driver.run() else { continue };
            for device in run.devices().into_iter().filter(|device| device.class == DeviceClass::GenericTracker && device.active()) {
                self.apply(shared, &run, &device.entry, device.index);
            }
        }
    }

    /// The device is gone.
    pub fn forget(&self, id: DeviceId) {
        lock(&self.kinds).remove(&id);
    }

    /// The name of a tracker in the section [`SECTION`]: the one that has a
    /// role already, or else the one SteamVR would give it.  `None` if no
    /// tracker in use has this serial number.
    pub fn key_of(&self, shared: &Shared, serial: &str) -> Option<String> {
        let entry = trackers(shared).into_iter().find(|entry| entry.descriptor().serial == serial)?;
        let kind = lock(&self.kinds).get(&entry.id()).cloned().unwrap_or_default();
        let names = names(&entry, &kind);
        let found = role_of(shared, &entry, &names).map(|(key, _)| key);
        found.or_else(|| names.into_iter().next())
    }
}

/// Every tracker of a running driver, active or not yet.
fn trackers(shared: &Shared) -> Vec<Arc<DeviceEntry>> {
    let runs = shared.drivers.iter().filter_map(crate::driver::Driver::run);
    runs.flat_map(|run| run.devices())
        .filter(|device| device.class == DeviceClass::GenericTracker)
        .map(|device| Arc::clone(&device.entry))
        .collect()
}

/// What goes into the registry for a device whose kind is this.
fn published(shared: &Shared, entry: &DeviceEntry, kind: &Kind) -> Option<PropertyValue> {
    if entry.descriptor().class != DeviceClass::GenericTracker {
        return kind.seen();
    }
    let names = names(entry, kind);
    match role_of(shared, entry, &names).and_then(|(_, role)| role.controller_type()) {
        Some(worn) => Some(PropertyValue::string(worn)),
        None => kind.seen(),
    }
}

/// The names a tracker may have in the settings, the one SteamVR gives first.
fn names(entry: &DeviceEntry, kind: &Kind) -> Vec<String> {
    let descriptor = entry.descriptor();
    let (registered, root) = entry.with_properties(|properties| {
        let text = |property| properties.string(property).map(str::trim).filter(|text| !text.is_empty()).map(str::to_owned);
        (text(prop::REGISTERED_DEVICE_TYPE), text(prop::RESOURCE_ROOT))
    });
    let kind = kind.own().map(str::trim).unwrap_or_default();
    let root = root.unwrap_or(descriptor.provider);
    let mut names: Vec<String> = registered.map(|registered| format!("/devices/{registered}")).into_iter().collect();
    let made = format!("/devices/{root}/{kind}{}", descriptor.serial);
    if !names.contains(&made) {
        names.push(made);
    }
    names
}

/// The tracker's role and the name it was found under, if it has one.
fn role_of(shared: &Shared, entry: &DeviceEntry, names: &[String]) -> Option<(String, TrackerRole)> {
    let serial = entry.descriptor().serial;
    let found = names.iter().find_map(|name| Some((name.clone(), shared.settings.string(SECTION, name)?)));
    let found = found.or_else(|| {
        // The shortest name, so that one doesn't stand in for another whose
        // serial number ends the same way.
        let mut others: Vec<String> = shared.settings.keys(SECTION).into_iter().filter(|name| !serial.is_empty() && name.ends_with(&serial)).collect();
        others.sort_by_key(|name| (name.len(), name.clone()));
        let name = others.into_iter().next()?;
        let value = shared.settings.string(SECTION, &name)?;
        Some((name, value))
    })?;
    match TrackerRole::from_setting(&found.1) {
        Some(role) => Some((found.0, role)),
        None => {
            tracing::warn!(serial, setting = found.0, value = found.1, "a tracker's role is unknown; it has none");
            None
        }
    }
}

/// Put the kind of controller into the registry, if it isn't there already,
/// and tell whoever needs to know.
fn put(shared: &Shared, run: &Run, entry: &DeviceEntry, index: u32, value: Option<PropertyValue>) {
    if entry.with_properties(|properties| properties.get(prop::CONTROLLER_TYPE) == value.as_ref()) {
        return;
    }
    match value {
        Some(value) => entry.set_property(prop::CONTROLLER_TYPE, value, run.context.events()),
        None => entry.erase_property(prop::CONTROLLER_TYPE, run.context.events()),
    }
    property_changed(shared, run, entry, index, prop::CONTROLLER_TYPE);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_role_reads_as_steamvr_writes_it() {
        for role in TrackerRole::ALL {
            assert_eq!(TrackerRole::from_setting(role.setting()), Some(role));
        }
        assert_eq!(TrackerRole::from_setting(" trackerrole_waist "), Some(TrackerRole::Waist));
        assert_eq!(TrackerRole::from_setting("TrackerRole_Tail"), None);
        assert_eq!(TrackerRole::LeftFoot.controller_type(), Some("vive_tracker_left_foot"));
        assert_eq!(TrackerRole::None.controller_type(), None);
    }
}
