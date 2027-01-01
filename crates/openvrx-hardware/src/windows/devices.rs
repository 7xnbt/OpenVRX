//! The USB and Bluetooth devices that are there now.

use std::io;

use windows_sys::Win32::Devices::Properties::{
    DEVPKEY_Device_BusReportedDeviceDesc, DEVPKEY_Device_CompatibleIds, DEVPKEY_Device_ContainerId, DEVPKEY_Device_FriendlyName,
    DEVPKEY_Device_LocationPaths,
};

use super::cfgmgr::{present, Node};
use crate::ids::{self, ContainerId};
use crate::scan::{Device, Problem};

/// The instance ids of everything that could be a device we look at.
///
/// The list of devices is used, not the list of device interfaces: it has
/// the hubs in it, and devices that don't have a driver yet, for which the
/// user needs OpenVRX's help most.
pub(super) fn instances() -> io::Result<Vec<String>> {
    let mut instances = present("USB")?;
    // Input devices on USB are there twice, so only those on Bluetooth are kept.
    // They exist while the device is connected, not while it's only paired.
    instances.extend(present("HID")?.into_iter().filter(|instance| is_bluetooth(instance)));
    Ok(instances)
}

/// Whether a hub is of this kind. Windows 10 and later say `USB\USB20_HUB` or
/// `USB\USB30_HUB`; the number of USB's own class for hubs is 09. The kind is
/// known before there is a driver, and whoever makes that.
fn is_hub(kind: &str) -> bool {
    let kind = kind.to_ascii_uppercase();
    kind.ends_with("_HUB") || kind.contains(r"\CLASS_09") || kind.contains(r"\DEVCLASS_09")
}

/// Bluetooth devices are named after the kind of service they offer.
fn is_bluetooth(instance: &str) -> bool {
    instance.get(..5).is_some_and(|start| start.eq_ignore_ascii_case(r"HID\{"))
}

/// All of them, with what is known about each.
pub(super) fn list() -> io::Result<Vec<Device>> {
    let mut devices: Vec<Device> = Vec::new();
    for instance in instances()? {
        // A device that is unplugged meanwhile is simply left out; its
        // removal is reported and leads to another look.
        let device = if is_bluetooth(&instance) { bluetooth(&instance) } else { usb(instance) };
        // A Bluetooth controller can be several input devices at once.
        devices.extend(device.filter(|new| !devices.iter().any(|old| old.instance == new.instance)));
    }
    Ok(devices)
}

fn usb(instance: String) -> Option<Device> {
    if ids::is_function(&instance) {
        return None;
    }
    // The hubs that are in the PC have no numbers, and end the search here.
    let id = ids::usb_id(&instance)?;
    let node = Node::find(&instance)?;
    Some(Device {
        id,
        name: node.text(&DEVPKEY_Device_BusReportedDeviceDesc).and_then(|name| ids::readable(&name)),
        container: container(node),
        port: node.texts(&DEVPKEY_Device_LocationPaths).iter().find_map(|location| ids::port(location)),
        parent: node.parent().and_then(Node::instance),
        hub: node.texts(&DEVPKEY_Device_CompatibleIds).iter().any(|kind| is_hub(kind)),
        problem: node.problem().map(Problem::Code),
        instance,
    })
}

fn bluetooth(input: &str) -> Option<Device> {
    let node = Node::find(input)?.parent()?;
    let instance = node.instance()?;
    Some(Device {
        id: ids::usb_id(&instance).or_else(|| ids::usb_id(input))?,
        name: bluetooth_name(&instance),
        container: container(node),
        port: None,
        parent: None,
        hub: false,
        problem: node.problem().map(Problem::Code),
        instance,
    })
}

fn container(node: Node) -> Option<ContainerId> {
    node.guid(&DEVPKEY_Device_ContainerId).and_then(ContainerId::new)
}

/// The name of the device that offers a Bluetooth service. Windows keeps it
/// with another entry, whose id has the same beginning and the same address:
/// `BTHENUM\{...}\8&1A2B3C4D&0&001122334455_C00000000` belongs to
/// `BTHENUM\DEV_001122334455\8&1A2B3C4D&0&BLUETOOTHDEVICE_001122334455`.
fn bluetooth_name(service: &str) -> Option<String> {
    let address = ids::bluetooth_address(service)?;
    let (radio, _) = ids::unit(service).rsplit_once('&')?;
    let device = Node::find(&format!(r"BTHENUM\DEV_{address}\{radio}&BLUETOOTHDEVICE_{address}"))?;
    device.text(&DEVPKEY_Device_FriendlyName).and_then(|name| ids::readable(&name))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hubs_are_known_by_their_kind() {
        for hub in [r"USB\USB20_HUB", r"USB\USB30_HUB", r"USB\Class_09&SubClass_00&Prot_01", r"USB\DevClass_09"] {
            assert!(is_hub(hub), "{hub}");
        }
        for other in [r"USB\COMPOSITE", r"USB\Class_03&SubClass_00&Prot_00", r"USB\COMPAT_VID_28DE&Class_03", r"USB\DevClass_00"] {
            assert!(!is_hub(other), "{other}");
        }
    }

    #[test]
    fn this_pc_has_usb_devices_and_every_one_is_read() {
        let devices = list().unwrap();
        if devices.is_empty() {
            eprintln!("skipped: this PC has no USB devices");
            return;
        }
        for (i, device) in devices.iter().enumerate() {
            assert!(devices[..i].iter().all(|other| other.instance != device.instance), "{} is there twice", device.id);
            assert_eq!(ids::usb_id(&device.instance), Some(device.id));
            // A hub that is named as parent is in the list too, unless it's in the PC.
            if let Some(parent) = device.parent.as_ref().filter(|parent| ids::usb_id(parent).is_some()) {
                let hub = devices.iter().find(|other| other.instance.eq_ignore_ascii_case(parent));
                assert!(hub.is_some_and(|hub| hub.hub), "the hub of {} is missing", device.id);
            }
        }
    }

    #[test]
    fn paired_bluetooth_controllers_have_a_name() {
        let services = present("BTHENUM").unwrap();
        let controllers: Vec<&String> = services.iter().filter(|service| service.to_ascii_uppercase().contains("{00001124-")).collect();
        if controllers.is_empty() {
            eprintln!("skipped: no Bluetooth input device is paired with this PC");
        }
        for service in controllers {
            assert!(bluetooth_name(service).is_some(), "{:?}", ids::usb_id(service));
        }
    }
}
