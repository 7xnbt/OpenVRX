//! Trackers that are worn or attached to things
//! (`XR_HTCX_vive_tracker_interaction`).
//!
//! A tracker has a path of its own, made from its serial number, and one for
//! what it is used for, if the user has said so.  Drivers tell that with the
//! controller type, as SteamVR's do: `vive_tracker_left_foot`.

use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};

use openvrx_client::RuntimeLink;
use openvrx_core::properties::id;
use openvrx_ipc::session::DeviceDetail;
use openvrx_ipc::shared::DEVICE_CONNECTED;

use crate::border::{enumerate_structures, guard};
use crate::error::Outcome;
use crate::events::Event;
use crate::extensions::Extension;
use crate::instance::Instance;
use crate::lock;
use crate::sys::*;

/// OpenVR's device class of a tracker.
const CLASS: u32 = 3;

/// A tracker's own path is this and its serial number.
const OWN: &str = "/devices/htc/vive_tracker";
/// The path of its role is this and one of [`ROLES`].
const ROLE: &str = "/user/vive_tracker_htcx/role/";

/// What a tracker can be used for.
const ROLES: &[&str] = &[
    "handheld_object",
    "left_foot",
    "right_foot",
    "left_shoulder",
    "right_shoulder",
    "left_elbow",
    "right_elbow",
    "left_knee",
    "right_knee",
    "left_wrist",
    "right_wrist",
    "left_ankle",
    "right_ankle",
    "waist",
    "chest",
    "camera",
    "keyboard",
];

/// Whether a path names a tracker.
pub fn is_tracker(path: &str) -> bool {
    let own = path.strip_prefix(OWN).is_some_and(super::paths::is_name);
    own || path.strip_prefix(ROLE).is_some_and(|role| ROLES.contains(&role))
}

/// A connected tracker.
#[derive(Clone)]
pub struct Tracker {
    /// Its device index.
    pub device: u32,
    /// What there is to know about it.
    pub detail: Arc<DeviceDetail>,
}

impl Tracker {
    /// Its own path.  Without a serial number the device index has to do.
    fn own_path(&self) -> String {
        let serial = self.detail.properties.string(id::SERIAL_NUMBER).unwrap_or_default().to_lowercase();
        let allowed = |c: char| if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.') { c } else { '-' };
        let serial: String = serial.chars().map(allowed).collect();
        if super::paths::is_name(&serial) {
            format!("{OWN}{serial}")
        } else {
            format!("{OWN}{}", self.device)
        }
    }

    /// What the user uses it for.
    fn role(&self) -> Option<&'static str> {
        let told = self.detail.properties.string(id::CONTROLLER_TYPE)?.strip_prefix("vive_tracker_")?;
        let told = if told == "handed" { "handheld_object" } else { told };
        ROLES.iter().copied().find(|role| *role == told)
    }

    /// Whether `path` means this tracker.
    pub fn is(&self, path: &str) -> bool {
        match path.strip_prefix(ROLE) {
            Some(role) => self.role() == Some(role),
            None => self.own_path() == path,
        }
    }

    /// Both paths; the second is `XR_NULL_PATH` without a role.
    fn paths(&self, instance: &Instance) -> Outcome<(XrPath, XrPath)> {
        let role = match self.role() {
            Some(role) => instance.paths.number(&format!("{ROLE}{role}"))?,
            None => XR_NULL_PATH,
        };
        Ok((instance.paths.number(&self.own_path())?, role))
    }
}

/// All trackers that are connected.
pub fn connected(link: &RuntimeLink) -> Vec<Tracker> {
    if !link.is_alive() {
        return Vec::new();
    }
    let devices = link.block().devices.iter().zip(0..);
    let trackers = devices.filter(|(block, _)| block.class.load(Ordering::Acquire) == CLASS && block.pose.load().has(DEVICE_CONNECTED));
    trackers.filter_map(|(_, device)| Some(Tracker { device, detail: link.device(device)? })).collect()
}

/// The trackers a program was told about.
#[derive(Default)]
pub struct Known(Mutex<Told>);

#[derive(Default)]
struct Told {
    /// What they were like the last time, to notice quickly that nothing has
    /// changed.
    trackers: Vec<Tracker>,
    /// Their paths.
    paths: Vec<(XrPath, XrPath)>,
}

/// Tell the program about new trackers, and about new roles of old ones.
pub fn follow(instance: &Instance) {
    let trackers = connected(&instance.link());
    let mut told = lock(&instance.trackers.0);
    let same = |(a, b): (&Tracker, &Tracker)| a.device == b.device && Arc::ptr_eq(&a.detail, &b.detail);
    if told.trackers.len() == trackers.len() && told.trackers.iter().zip(&trackers).all(same) {
        return;
    }
    let mut paths = Vec::with_capacity(trackers.len());
    for tracker in &trackers {
        match tracker.paths(instance) {
            Ok(pair) => paths.push(pair),
            Err(failure) => tracing::warn!("a tracker can't be told about: {}", failure.text),
        }
    }
    for (persistent_path, role_path) in paths.iter().filter(|pair| !told.paths.contains(pair)) {
        instance.events.push(Event::ViveTrackerConnected { persistent_path: *persistent_path, role_path: *role_path });
    }
    *told = Told { trackers, paths };
}

/// `xrEnumerateViveTrackerPathsHTCX`
pub unsafe extern "system" fn enumerate(instance: XrInstance, capacity: u32, count: *mut u32, paths: *mut XrViveTrackerPathsHTCX) -> XrResult {
    const FUNCTION: &str = "xrEnumerateViveTrackerPathsHTCX";
    guard(FUNCTION, || {
        let instance = instance.get()?;
        instance.need(Extension::ViveTracker)?;
        let trackers = connected(&instance.link());
        let all = trackers.iter().map(|tracker| tracker.paths(&instance)).collect::<Outcome<Vec<_>>>()?;
        // SAFETY: the program passes pointers as the specification says.
        unsafe {
            enumerate_structures(&all, (capacity, count, paths), FUNCTION, |(own, role), out| {
                (out.persistent_path, out.role_path) = (*own, *role);
            })
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use openvrx_core::properties::PropertyValue;

    fn tracker(serial: &str, kind: &str) -> Tracker {
        let properties = [(id::SERIAL_NUMBER, serial), (id::CONTROLLER_TYPE, kind)];
        let properties = properties.into_iter().map(|(id, value)| (id, PropertyValue::string(value))).collect();
        let detail = DeviceDetail { index: 5, property_generation: 0, properties, components: Vec::new() };
        Tracker { device: 5, detail: Arc::new(detail) }
    }

    #[test]
    fn a_tracker_is_found_by_serial_number_and_by_role() {
        let foot = tracker("LHR-12AB", "vive_tracker_left_foot");
        assert_eq!(foot.own_path(), "/devices/htc/vive_trackerlhr-12ab");
        assert!(foot.is("/devices/htc/vive_trackerlhr-12ab") && foot.is("/user/vive_tracker_htcx/role/left_foot"));
        assert!(!foot.is("/user/vive_tracker_htcx/role/right_foot") && !foot.is("/devices/htc/vive_trackerlhr-12"));
        assert_eq!(tracker("x", "vive_tracker_handed").role(), Some("handheld_object"));
        assert_eq!(tracker("x", "vive_tracker").role(), None);
        assert_eq!(tracker("x", "vive_tracker_tail").role(), None);
    }

    #[test]
    fn every_path_a_tracker_gets_is_a_path() {
        for serial in ["LHR-12AB", "", "A B/C", "ä", "..."] {
            let path = tracker(serial, "").own_path();
            assert!(is_tracker(&path), "{serial}: {path}");
        }
        for role in ROLES {
            assert!(is_tracker(&format!("{ROLE}{role}")));
        }
        for other in ["/user/hand/left", OWN, ROLE, "/user/vive_tracker_htcx/role/tail", "/devices/htc/vive_trackera/b"] {
            assert!(!is_tracker(other), "{other}");
        }
    }
}
