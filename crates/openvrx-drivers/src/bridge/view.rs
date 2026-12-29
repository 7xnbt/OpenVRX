//! Which device is what to the bridge.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::Ordering;
use std::sync::Arc;

use openvrx_core::device::{DeviceClass, DeviceDescriptor, DeviceId};

use super::status::{BridgeDevice, BridgeRefusal};
use crate::device::DriverDevice;
use crate::driver::{Driver, Run, Shared};
use crate::ipd::HEADSET;

/// The tracking system of base stations, and Valve's driver for it.
const LIGHTHOUSE: &str = "lighthouse";
/// Drivers that move the poses of base stations' devices to the headset
/// themselves.  Two of them would move everything twice.
const SAME_WORK: [&str; 3] = ["lighthouse_bridge", "beaconbridge", "01spacecalibrator"];

/// The devices as they are now.
#[derive(Debug, Default)]
pub(super) struct View {
    /// The headset, once it is activated.
    pub headset: Option<DeviceId>,
    /// Its tracking system.
    pub headset_system: String,
    /// The devices that base stations track, except a headset.  With their
    /// serial numbers.
    pub lighthouse: HashMap<DeviceId, String>,
    /// Every device there is.
    pub known: HashSet<DeviceId>,
    /// A driver that does the same work.
    pub other_driver: Option<String>,
}

/// Every device of a running driver.
pub(super) fn devices(shared: &Shared) -> impl Iterator<Item = (&Driver, Arc<Run>, Arc<DriverDevice>)> {
    shared.drivers.iter().filter_map(|driver| Some((driver, driver.run()?))).flat_map(|(driver, run)| {
        let devices = run.devices();
        devices.into_iter().map(move |device| (driver, Arc::clone(&run), device))
    })
}

/// Whether the poses of a driver's device are in the space of the base
/// stations.
///
/// The tracking system says so, but some drivers make up devices and name the
/// system of those they are made after.  They work out the poses from what
/// OpenVRX publishes (`GetRawTrackedDevicePoses`), and that is lined up
/// already.  The headset's driver has its devices where the headset is.
fn is_tracked_by_base_stations(driver: &Driver, descriptor: &DeviceDescriptor, headset_driver: Option<usize>) -> bool {
    if !descriptor.tracking_system.eq_ignore_ascii_case(LIGHTHOUSE) || Some(driver.number) == headset_driver {
        return false;
    }
    driver.name().eq_ignore_ascii_case(LIGHTHOUSE) || !driver.reads_poses.load(Ordering::Relaxed)
}

impl View {
    pub fn new(shared: &Shared) -> Self {
        let mut view = Self { other_driver: other_driver(shared), ..Self::default() };
        let headset_driver = headset(shared).map(|(number, device)| {
            view.headset = Some(device.id);
            view.headset_system = device.entry.descriptor().tracking_system;
            number
        });
        for (driver, _, device) in devices(shared) {
            view.known.insert(device.id);
            let descriptor = device.entry.descriptor();
            let is_headset = device.class == DeviceClass::HeadMountedDisplay;
            if !is_headset && is_tracked_by_base_stations(driver, &descriptor, headset_driver) {
                view.lighthouse.insert(device.id, descriptor.serial);
            }
        }
        view
    }

    /// Whether base stations track the headset itself.
    pub fn has_lighthouse_headset(&self) -> bool {
        self.headset.is_some() && self.headset_system.eq_ignore_ascii_case(LIGHTHOUSE)
    }

    /// Whether this device is the one with the serial number.
    pub fn is(&self, id: DeviceId, serial: Option<&str>) -> bool {
        serial.is_some() && self.lighthouse.get(&id).map(String::as_str) == serial
    }
}

/// The headset and the number of its driver.
fn headset(shared: &Shared) -> Option<(usize, Arc<DriverDevice>)> {
    let (driver, _, device) = shared.device(HEADSET)?;
    (device.class == DeviceClass::HeadMountedDisplay && device.active()).then_some((driver.number, device))
}

/// A driver that runs and does the same work.
pub(super) fn other_driver(shared: &Shared) -> Option<String> {
    let running = SAME_WORK.into_iter().filter_map(|name| shared.driver(name)).find(|driver| driver.run().is_some());
    running.map(|driver| driver.name().to_owned())
}

/// The devices that can be fixed to a headset.
pub(super) fn candidates(shared: &Shared, view: &View) -> Vec<BridgeDevice> {
    if view.has_lighthouse_headset() {
        return Vec::new();
    }
    let can_be = |device: &DriverDevice| {
        let fits = matches!(device.class, DeviceClass::Controller | DeviceClass::GenericTracker);
        fits && device.active() && view.lighthouse.contains_key(&device.id)
    };
    let mut found: Vec<BridgeDevice> = devices(shared)
        .filter(|(_, _, device)| can_be(device))
        .map(|(_, _, device)| {
            let descriptor = device.entry.descriptor();
            let kind = if device.class == DeviceClass::Controller { "Controller" } else { "Tracker" };
            BridgeDevice {
                name: if descriptor.model.is_empty() { kind.to_owned() } else { descriptor.model },
                serial: descriptor.serial,
                class: device.class,
                connected: device.entry.connected(),
            }
        })
        .collect();
    found.sort_by(|a, b| a.serial.cmp(&b.serial));
    found
}

/// Whether a calibration with this device can begin.
pub(super) fn check(shared: &Shared, view: &View, serial: &str) -> Result<(), BridgeRefusal> {
    if let Some(driver) = &view.other_driver {
        return Err(BridgeRefusal::OtherDriver(driver.clone()));
    }
    if view.headset.is_none() {
        return Err(BridgeRefusal::NoHeadset);
    }
    if view.has_lighthouse_headset() {
        return Err(BridgeRefusal::LighthouseHeadset);
    }
    match candidates(shared, view).into_iter().find(|device| device.serial == serial) {
        None => Err(BridgeRefusal::UnknownDevice(serial.to_owned())),
        Some(device) if !device.connected => Err(BridgeRefusal::NotConnected(serial.to_owned())),
        Some(_) => Ok(()),
    }
}
