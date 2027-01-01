//! The USB devices that are there now, from `/sys/bus/usb/devices`.
//!
//! The kernel names a device after its place: `1-6.1` is port 1 of the hub in
//! port 6 of bus 1, `usb1` is the hub in the PC that bus 1 begins with, and
//! `1-6.1:1.0` is one function of the device `1-6.1`.

use std::collections::HashMap;
use std::fs;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io;
use std::path::{Path, PathBuf};

use openvrx_core::hardware::UsbId;

use super::{access, target_name, text, Tree};
use crate::ids::{self, ContainerId};
use crate::scan::{Device, Problem};

const FOLDER: &str = "bus/usb/devices";
/// USB's own class for hubs.
const HUB: &str = "09";

/// The kernel's names of all devices, without the hubs in the PC and without
/// functions.
fn names(tree: &Tree) -> io::Result<Vec<String>> {
    let mut names = tree.names(FOLDER)?;
    names.retain(|name| !name.contains(':') && name.contains('-'));
    Ok(names)
}

/// The kernel's name of a device, its number, and why it can't be used.
type Mark = (String, Option<String>, Option<Problem>);

/// Something that differs when [`list`] would.
pub(super) fn mark(tree: &Tree) -> io::Result<Vec<Mark>> {
    let one = |name: String| {
        let folder = tree.sys.join(FOLDER).join(&name);
        // Counts up with every plug-in, so another device in the same port differs.
        let number = text(&folder.join("devnum"));
        let problem = access::usb_problem(tree, &folder, &name);
        (name, number, problem)
    };
    Ok(names(tree)?.into_iter().map(one).collect())
}

/// All of them, with what is known about each.
pub(super) fn list(tree: &Tree) -> io::Result<Vec<Device>> {
    let mut found: Vec<(String, Device)> = Vec::new();
    for name in names(tree)? {
        // A device that is unplugged meanwhile is simply left out; its
        // removal is reported and leads to another look.
        let Some(device) = device(tree, &name) else { continue };
        let taken = |instance: &str| found.iter().any(|(_, other)| other.instance.eq_ignore_ascii_case(instance));
        // Two devices can say the same serial number. Only one can be named after it.
        let instance = if taken(&device.instance) { instance(device.id, None, &name) } else { device.instance.clone() };
        found.push((name, Device { instance, ..device }));
    }
    let instances: HashMap<String, String> = found.iter().map(|(name, device)| (name.clone(), device.instance.clone())).collect();
    let with_parent = |(name, device): (String, Device)| {
        let hub = parent(&name);
        // A hub in the PC keeps the kernel's name: it's the end of the way.
        Device { parent: Some(instances.get(&hub).cloned().unwrap_or(hub)), ..device }
    };
    Ok(found.into_iter().map(with_parent).collect())
}

fn device(tree: &Tree, name: &str) -> Option<Device> {
    let folder = tree.sys.join(FOLDER).join(name);
    let number = |file: &str| u16::from_str_radix(&text(&folder.join(file))?, 16).ok();
    let id = UsbId { vid: number("idVendor")?, pid: number("idProduct")? };
    Some(Device {
        instance: instance(id, text(&folder.join("serial")).as_deref(), name),
        id,
        name: text(&folder.join("product")).and_then(|name| ids::readable(&name)),
        container: container(tree, name),
        port: port(tree, name),
        parent: None,
        hub: is_hub(&folder),
        problem: access::usb_problem(tree, &folder, name),
    })
}

/// A name like the one Windows would give the device, which is what the rest
/// of this crate reads. Without a serial number it's made from the place.
fn instance(id: UsbId, serial: Option<&str>, name: &str) -> String {
    let fits = |serial: &&str| serial.bytes().all(|byte| byte.is_ascii_graphic() && !matches!(byte, b'\\' | b'&' | b'/' | b','));
    let unit = serial.filter(fits).map_or_else(|| format!("&{name}"), str::to_owned);
    format!(r"USB\VID_{:04X}&PID_{:04X}\{unit}", id.vid, id.pid)
}

fn is_hub(folder: &Path) -> bool {
    text(&folder.join("bDeviceClass")).as_deref() == Some(HUB)
}

/// The kernel's name of the hub a device is plugged into.
fn parent(name: &str) -> String {
    match name.rsplit_once('.') {
        Some((hub, _)) => hub.to_owned(),
        None => root(name),
    }
}

/// The kernel's name of the hub in the PC at the beginning of the way.
fn root(name: &str) -> String {
    format!("usb{}", name.split('-').next().unwrap_or_default())
}

/// A short name for a port that is still the same after the next start of the
/// PC. The numbers of the buses aren't, so the USB controller stands for them,
/// with the version of the bus: a controller has one for USB 2 and one for 3.
fn port(tree: &Tree, name: &str) -> Option<String> {
    let root = tree.sys.join(FOLDER).join(root(name));
    let controller = fs::canonicalize(&root).ok()?.parent()?.file_name()?.to_str()?.replace(':', ".");
    let version = text(&root.join("version"))?;
    let (_, ports) = name.split_once('-')?;
    Some(format!("{controller}-{}.{ports}", version.split('.').next()?))
}

/// The housing a device is in, as far as Linux lets that be known: the device
/// says it itself, or it's soldered to a hub that knows, or it's one half of a
/// USB 3 hub, whose two halves are plugged into the same socket.
fn container(tree: &Tree, name: &str) -> Option<ContainerId> {
    let folder = tree.sys.join(FOLDER).join(name);
    // Newer kernels only.
    let own = fs::read(folder.join("bos_descriptors")).ok().and_then(|data| container_of(&data));
    own.or_else(|| {
        let hub = name.rsplit_once('.').map(|(hub, _)| hub);
        let is_soldered = text(&folder.join("removable")).as_deref() == Some("fixed");
        hub.filter(|_| is_soldered).and_then(|hub| container(tree, hub))
    })
    .or_else(|| is_hub(&folder).then(|| both_halves(&folder, name)).flatten())
}

/// A made-up id for a USB 3 hub, the same for both of its halves. `None` when
/// the kernel doesn't know the other half.
fn both_halves(folder: &Path, name: &str) -> Option<ContainerId> {
    let other: PathBuf = folder.join("port/peer/device");
    let other_name = target_name(&other).filter(|_| is_hub(&other))?;
    let mut hasher = DefaultHasher::new();
    [name, &other_name].iter().min().hash(&mut hasher);
    let digits = u128::from(hasher.finish());
    ContainerId::new(digits << 64 | digits)
}

/// The container id in a device's "binary object store", the descriptor that
/// USB has for it (USB 3.2, 9.6.2.3).
fn container_of(data: &[u8]) -> Option<ContainerId> {
    const CAPABILITY: u8 = 0x10;
    const CONTAINER_ID: u8 = 0x04;
    let mut rest = data.get(usize::from(*data.first()?).max(1)..)?;
    while let [length, kind, capability, ..] = *rest {
        let content = rest.get(..usize::from(length))?;
        if (kind, capability) == (CAPABILITY, CONTAINER_ID) {
            let id: [u8; 16] = content.get(4..20)?.try_into().ok()?;
            // The digits in the order in which the id is written down: the
            // first three groups have their lowest byte first.
            let [a, b, c, d, e, f, g, h, rest @ ..] = id;
            let mut digits = [0; 16];
            digits[..8].copy_from_slice(&[d, c, b, a, f, e, h, g]);
            digits[8..].copy_from_slice(&rest);
            return ContainerId::new(u128::from_be_bytes(digits));
        }
        rest = rest.get(usize::from(length).max(1)..)?;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    const ID: UsbId = UsbId { vid: 0x28de, pid: 0x2000 };

    #[test]
    fn devices_are_named_by_their_serial_or_their_place() {
        let with = instance(ID, Some("LHR-00000001"), "1-6.1");
        assert_eq!((ids::serial(&with), ids::usb_id(&with)), (Some("LHR-00000001"), Some(ID)));
        for serial in [None, Some("a&b"), Some(r"a\b"), Some("a b"), Some("a/b"), Some("\u{e9}")] {
            let without = instance(ID, serial, "1-6.1");
            assert_eq!((ids::serial(&without), ids::usb_id(&without)), (None, Some(ID)), "{serial:?}");
            assert!(without.ends_with("&1-6.1"), "{without}");
        }
    }

    #[test]
    fn the_way_to_a_device_is_in_its_name() {
        assert_eq!(parent("1-6.1.4"), "1-6.1");
        assert_eq!(parent("1-6"), "usb1");
        assert_eq!(parent("12-6"), "usb12");
        assert_eq!(root("12-6.3"), "usb12");
    }

    #[test]
    fn a_device_can_name_its_housing() {
        // The same id that a display would write as 00112233-4455-6677-8899-aabbccddeeff.
        let id = [0x33, 0x22, 0x11, 0x00, 0x55, 0x44, 0x77, 0x66, 0x88, 0x99, 0xaa, 0xbb, 0xcc, 0xdd, 0xee, 0xff];
        let head = [5, 0x0f, 0, 0, 2];
        let power = [7, 0x10, 0x02, 2, 0, 0, 0];
        let all = [&head[..], &power, &[20, 0x10, 0x04, 0], &id].concat();
        assert_eq!(container_of(&all), ContainerId::new(0x00112233_4455_6677_8899_aabbccddeeff));
        for end in 0..all.len() {
            assert_eq!(container_of(&all[..end]), None, "cut off at {end}");
        }
        assert_eq!(container_of(&[5, 0x0f, 0, 0, 1, 0, 0, 0, 0]), None, "doesn't go round in circles");
        // "smsc5xxx": the name of a chip, not of a housing.
        let chip = [&head[..], &[20, 0x10, 0x04, 0], b"smsc5xxx", &[0; 8]].concat();
        assert_eq!(container_of(&chip), None);
    }
}
