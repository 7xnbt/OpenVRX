//! The input devices that are connected by Bluetooth, from
//! `/sys/bus/hid/devices`. They are there while the device is connected, not
//! while it's only paired.

use std::io;

use openvrx_core::hardware::UsbId;

use super::{access, text, Tree};
use crate::ids;
use crate::scan::{Device, Problem};

const FOLDER: &str = "bus/hid/devices";
/// The kernel's number for Bluetooth, in names such as `0005:045E:065B.0003`.
const BUS: &str = "0005:";

fn names(tree: &Tree) -> io::Result<Vec<String>> {
    let mut names = tree.names(FOLDER)?;
    names.retain(|name| name.starts_with(BUS));
    Ok(names)
}

/// Something that differs when [`list`] would. The number at the end of a
/// name counts up with every connection.
pub(super) fn mark(tree: &Tree) -> io::Result<Vec<(String, Option<Problem>)>> {
    let problem = |name: &String| access::problem(tree, &tree.sys.join(FOLDER).join(name));
    Ok(names(tree)?.into_iter().map(|name| (name.clone(), problem(&name))).collect())
}

/// All of them.
pub(super) fn list(tree: &Tree) -> io::Result<Vec<Device>> {
    let mut devices: Vec<Device> = Vec::new();
    for name in names(tree)? {
        // A controller can be several input devices at once.
        devices.extend(device(tree, &name).filter(|new| !devices.iter().any(|old| old.instance == new.instance)));
    }
    Ok(devices)
}

fn device(tree: &Tree, name: &str) -> Option<Device> {
    let folder = tree.sys.join(FOLDER).join(name);
    let told = text(&folder.join("uevent"))?;
    let value = |key: &str| told.lines().find_map(|line| line.strip_prefix(key)?.strip_prefix('='));
    let (vid, pid) = name.strip_prefix(BUS)?.split('.').next()?.split_once(':')?;
    let id = UsbId { vid: u16::from_str_radix(vid, 16).ok()?, pid: u16::from_str_radix(pid, 16).ok()? };
    let address: String = value("HID_UNIQ").unwrap_or_default().chars().filter(char::is_ascii_hexdigit).collect();
    // Without an address the kernel's number for it has to do.
    let unit = if address.len() == 12 { address.to_ascii_uppercase() } else { name.replace(':', "-") };
    Some(Device {
        // As Windows would name it, which is what the rest of this crate reads.
        instance: format!(r"BTHENUM\HID_VID&0002{:04X}_PID&{:04X}\&{unit}_0", id.vid, id.pid),
        id,
        name: value("HID_NAME").and_then(ids::readable),
        container: None,
        port: None,
        parent: None,
        hub: false,
        problem: access::problem(tree, &folder),
    })
}
