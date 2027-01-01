//! What Windows' names for devices say.
//!
//! Every device has an *instance id*: its bus, what it is, and which one:
//!
//! ```text
//! USB\VID_28DE&PID_2102\A1B2C3D4E5                         with a serial number
//! USB\VID_0BB4&PID_2C87\8&12345678&0&2                     without: Windows made this up
//! HID\{00001124-...}_VID&0002045E_PID&065B&COL01\A&...     connected by Bluetooth
//! ```

use openvrx_core::hardware::UsbId;

/// Says which housing a device is in. Windows gives everything in one housing
/// the same number, and some headsets repeat it in their display's data.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct ContainerId(u128);

impl ContainerId {
    /// From the digits of the id as Windows writes it. `None` for values that
    /// don't tell housings apart.
    pub fn new(digits: u128) -> Option<Self> {
        const NOTHING: u128 = 0;
        const THIS_PC: u128 = 0x0000_0000_0000_0000_ffff_ffff_ffff_ffff;
        /// "smsc5xxx" in ASCII, with the bytes in the order of a GUID. The hub chip of
        /// SMSC's (now Microchip's) in an HTC Vive says this (seen). That's the chip's
        /// name and not an id for the headset, so other devices may say it as well.
        const HUB_CHIP: u128 = 0x6373_6d73_7835_7878;
        (digits != NOTHING && digits != THIS_PC && digits >> 64 != HUB_CHIP).then_some(Self(digits))
    }
}

/// Vendor and product number from an instance id: of USB devices, and of
/// Bluetooth devices that use numbers from the USB list.
#[cfg_attr(not(windows), allow(dead_code))] // Linux tells it in other ways.
pub(crate) fn usb_id(instance: &str) -> Option<UsbId> {
    let device = instance.split('\\').nth(1)?.to_ascii_uppercase();
    if let (Some(vid), Some(pid)) = (hex_after(&device, "VID_"), hex_after(&device, "PID_")) {
        return Some(UsbId { vid: number(vid)?, pid: number(pid)? });
    }
    // Over Bluetooth the last four digits are the vendor. Those before say
    // who gave the number out: 2 is the USB list, 1 is Bluetooth's own.
    let vendor = hex_after(&device, "VID&")?;
    let (list, vid) = vendor.split_at(vendor.len().checked_sub(4)?);
    if number(list)? != 2 {
        return None;
    }
    Some(UsbId { vid: number(vid)?, pid: number(hex_after(&device, "PID&")?)? })
}

#[cfg_attr(not(windows), allow(dead_code))] // Linux tells it in other ways.
fn hex_after<'a>(text: &'a str, mark: &str) -> Option<&'a str> {
    let rest = &text[text.find(mark)? + mark.len()..];
    let end = rest.find(|c: char| !c.is_ascii_hexdigit()).unwrap_or(rest.len());
    Some(&rest[..end])
}

#[cfg_attr(not(windows), allow(dead_code))] // Linux tells it in other ways.
fn number(digits: &str) -> Option<u16> {
    u16::from_str_radix(digits, 16).ok()
}

/// True for one function of a USB device that has several, such as the
/// microphone of a headset. Windows lists them like devices.
pub(crate) fn is_function(instance: &str) -> bool {
    instance.to_ascii_uppercase().contains("&MI_")
}

/// The serial number of a USB device. A device without one gets an id that
/// Windows makes up, and that always has an `&` in it.
pub(crate) fn serial(instance: &str) -> Option<&str> {
    let mut parts = instance.splitn(3, '\\');
    let (bus, unit) = (parts.next()?, parts.nth(1)?);
    let real = bus.eq_ignore_ascii_case("USB") && !is_function(instance) && !unit.is_empty() && !unit.contains('&');
    real.then_some(unit)
}

/// The last part of an instance id.
pub(crate) fn unit(instance: &str) -> &str {
    instance.rsplit('\\').next().unwrap_or(instance)
}

/// A short name for a USB port, from a location such as
/// `PCIROOT(0)#PCI(0103)#PCI(0000)#USBROOT(0)#USB(6)#USB(1)`. That one is
/// port 1 of the hub in port 6, and becomes `0.0103.0000-0.6.1`.
#[cfg_attr(not(windows), allow(dead_code))] // Linux tells it in other ways.
pub(crate) fn port(location: &str) -> Option<String> {
    let (mut controller, mut ports) = (Vec::new(), Vec::new());
    for step in location.split('#') {
        let (kind, rest) = step.split_once('(')?;
        let number = rest.strip_suffix(')')?;
        match kind {
            "PCIROOT" | "PCI" => controller.push(number),
            "USBROOT" | "USB" => ports.push(number),
            _ => return None,
        }
    }
    (!controller.is_empty() && ports.len() > 1).then(|| format!("{}-{}", controller.join("."), ports.join(".")))
}

/// The address in the id of a Bluetooth service,
/// `BTHENUM\{...}_VID&0002045E_PID&065B\8&1A2B3C4D&0&001122334455_C00000000`.
pub(crate) fn bluetooth_address(instance: &str) -> Option<&str> {
    let address = unit(instance).rsplit('&').next()?.split('_').next()?;
    (address.len() == 12 && address.bytes().all(|b| b.is_ascii_hexdigit())).then_some(address)
}

/// A name that a device gives itself, fit to be shown. `None` when there is
/// nothing in it.
pub(crate) fn readable(name: &str) -> Option<String> {
    const LONGEST: usize = 64;
    let words: Vec<&str> = name.split(|c: char| c.is_whitespace() || c.is_control()).filter(|word| !word.is_empty()).collect();
    let text: String = words.join(" ").chars().take(LONGEST).collect();
    (!text.is_empty()).then_some(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(vid: u16, pid: u16) -> Option<UsbId> {
        Some(UsbId { vid, pid })
    }

    #[test]
    fn numbers_are_read_from_usb_ids() {
        assert_eq!(usb_id(r"USB\VID_28DE&PID_2101\ABCDEF0123"), id(0x28de, 0x2101));
        assert_eq!(usb_id(r"usb\vid_28de&pid_2101&mi_00\9&1&0&0000"), id(0x28de, 0x2101));
        assert_eq!(usb_id(r"HID\VID_0BB4&PID_2C87&MI_03&COL01\a&1&0&0000"), id(0x0bb4, 0x2c87));
    }

    #[test]
    fn numbers_are_read_from_bluetooth_ids() {
        let classic = r"HID\{00001124-0000-1000-8000-00805F9B34FB}_VID&0002045E_PID&065B&COL01\A&1&0&0000";
        assert_eq!(usb_id(classic), id(0x045e, 0x065b));
        let low_energy = r"HID\{00001812-0000-1000-8000-00805F9B34FB}_DEV_VID&02045E_PID&0B13_REV&0517_001122334455\A&1&0&0000";
        assert_eq!(usb_id(low_energy), id(0x045e, 0x0b13));
    }

    #[test]
    fn numbers_from_bluetooths_own_list_are_not_usb_numbers() {
        assert_eq!(usb_id(r"HID\{00001124-0000-1000-8000-00805F9B34FB}_VID&0001045E_PID&065B\A&1&0&0000"), None);
    }

    #[test]
    fn ids_without_numbers_give_nothing() {
        for odd in ["", "USB", r"USB\ROOT_HUB30\5&1&0&0", r"USB\VID_&PID_\1", r"USB\VID_28DE\1", r"USB\VID_12345&PID_1\1", r"HID\VID&45E_PID&1\1"] {
            assert_eq!(usb_id(odd), None, "{odd}");
        }
    }

    #[test]
    fn only_serials_the_device_has_count() {
        assert_eq!(serial(r"USB\VID_28DE&PID_2000\LHR-00000001"), Some("LHR-00000001"));
        assert_eq!(serial(r"USB\VID_0BB4&PID_2C87\8&12345678&0&2"), None);
        assert_eq!(serial(r"USB\VID_0BB4&PID_2C87&MI_00\SERIAL"), None);
        assert_eq!(serial(r"HID\VID_0BB4&PID_2C87\SERIAL"), None);
        assert_eq!(serial(r"USB\VID_0BB4&PID_2C87\"), None);
        assert_eq!(serial("USB"), None);
    }

    #[test]
    fn a_port_is_named_after_the_way_to_it() {
        let location = "PCIROOT(0)#PCI(0103)#PCI(0000)#USBROOT(0)#USB(14)#USB(4)#USB(3)";
        assert_eq!(port(location).as_deref(), Some("0.0103.0000-0.14.4.3"));
        assert_eq!(port("PCIROOT(0)#PCI(0103)#PCI(0000)#USBROOT(0)"), None, "that is the hub in the PC, not a port");
        assert_eq!(port("ACPI(_SB_)#ACPI(PCI0)#USBROOT(0)#USB(1)"), None);
        assert_eq!(port(""), None);
        assert_eq!(port("PCIROOT(0"), None);
    }

    #[test]
    fn bluetooth_addresses_are_found() {
        let service = r"BTHENUM\{00001124-0000-1000-8000-00805F9B34FB}_VID&0002045E_PID&065B\8&1A2B3C4D&0&001122AABBCC_C00000000";
        assert_eq!(bluetooth_address(service), Some("001122AABBCC"));
        assert_eq!(bluetooth_address(r"USB\VID_0BB4&PID_2C87\8&12345678&0&2"), None);
        assert_eq!(bluetooth_address(""), None);
    }

    #[test]
    fn names_are_tidied() {
        assert_eq!(readable("CB USB2                 ").as_deref(), Some("CB USB2"));
        assert_eq!(readable("Quest\u{a0}3\0\r\n").as_deref(), Some("Quest 3"));
        assert_eq!(readable(" \t\0"), None);
        assert_eq!(readable(&"é".repeat(500)).map(|name| name.chars().count()), Some(64));
    }

    #[test]
    fn containers_that_say_nothing_are_ignored() {
        assert_eq!(ContainerId::new(0), None);
        assert_eq!(ContainerId::new(u128::from(u64::MAX)), None);
        assert_eq!(ContainerId::new(0x63736d73_7835_7878_0000_000000000001), None, "the name of a chip");
        assert!(ContainerId::new(7).is_some());
    }
}
