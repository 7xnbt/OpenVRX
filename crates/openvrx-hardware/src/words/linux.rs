//! What to tell on Linux.

use openvrx_core::hardware::{PanelState, UsbId};

use super::{wrong, Explanation};
use crate::products::{self, Picture, Product};
use crate::ids;
use crate::scan::{Device, Problem};

/// The system's name, for messages.
pub(crate) const SYSTEM: &str = "Linux";

/// `product` is `None` for a headset that isn't in the table.
pub(super) fn headset(name: &str, _driver: &str, product: Option<&Product>, panel: &PanelState) -> Explanation {
    let picture = product.map_or(Picture::OpenVrx, |product| product.picture);
    let fine = |text: String| Explanation { ready: true, text, advice: None };
    match panel {
        PanelState::NotNeeded => fine(format!("The {name} is connected by USB. Its driver sends the pictures to it.")),
        PanelState::Reserved { .. } | PanelState::DirectMode { .. } if picture == Picture::Driver => wrong(
            format!("The {name} is connected, but its driver wants to show the pictures itself."),
            "OpenVRX can't let a driver do that on Linux yet, so the headset stays dark.",
        ),
        PanelState::Reserved { .. } => Explanation {
            ready: true,
            text: format!("The {name} is connected. The desktop leaves its display alone, and OpenVRX borrows it from the desktop to draw on it."),
            advice: Some(format!(
                "This hasn't been tried with a headset yet. If the {name} stays dark, close SteamVR and every other program for headsets, \
                 and try a session with Wayland: not every desktop lends displays."
            )),
        },
        PanelState::Desktop { monitor, refresh_hz, .. } => wrong(
            format!("The {name} is connected, but the desktop uses its display as an ordinary monitor, {monitor} at {refresh_hz:.0} Hz."),
            "Turn that monitor off in the desktop's display settings.",
        ),
        PanelState::DirectMode { vendor } => wrong(
            format!("The {name} is connected, but {vendor}'s graphics driver keeps its display to itself."),
            "Close SteamVR and every other program for headsets.",
        ),
        PanelState::Missing => wrong(format!("The {name} is connected by USB, but OpenVRX can't find its display."), FIND_DISPLAY),
    }
}

/// What to try when a headset's display isn't there or can't be told from
/// another headset's. The state doesn't say which of these it is.
const FIND_DISPLAY: &str = "Check that the headset has power and that its video cable is in the graphics card. If two headsets are connected, \
    unplug one. With NVIDIA's own driver, displays can only be seen when the kernel option nvidia-drm.modeset=1 is set. \
    OpenVRX's log lists every display that is connected.";

/// A headset of which Linux sees only a part.
pub(super) fn incomplete(name: &str, part: UsbId) -> Explanation {
    // The cameras of Windows Mixed Reality headsets are the one part that
    // doesn't work on an old USB port at all.
    if products::by_key("wmr").is_some_and(|wmr| wmr.needs == Some(part)) {
        return wrong(
            format!("The {name} is connected, but Linux doesn't see its cameras."),
            "Plug its USB cable into a USB 3 port of the PC itself, without a hub in between.",
        );
    }
    wrong(
        format!("The {name} is connected, but Linux sees only a part of it."),
        "Unplug its cables, the power supply too, wait ten seconds and plug everything in again. If that doesn't help, try another USB port.",
    )
}

/// What keeps a driver from a device, and what to do about it. `name` is that
/// of the product it's in.
pub(crate) fn blocked(name: &str, device: &Device) -> Option<String> {
    let UsbId { vid, pid } = device.id;
    // How udev knows it: a device on USB by its maker, one on Bluetooth, which
    // has no such property, by the kernel's name for it.
    let which = match ids::bluetooth_address(&device.instance) {
        Some(_) => format!("KERNELS==\"0005:{vid:04X}:{pid:04X}.*\""),
        None => format!("ATTRS{{idVendor}}==\"{vid:04x}\""),
    };
    Some(match device.problem.as_ref()? {
        Problem::Code(_) => return None,
        // The rule's number has to be below 73: udev gives the user the rights
        // in `73-seat-late.rules`.
        Problem::Closed(node) => format!(
            "Linux doesn't let you use the {name}: {node} is closed to your user. Install the udev rules for VR hardware. They come with Steam or \
             in a package that is mostly called steam-devices. If they don't cover this device, make the file /etc/udev/rules.d/70-openvrx.rules \
             with the line KERNEL==\"hidraw*\", {which}, TAG+=\"uaccess\" in it. Then unplug the {name} and plug it in again, or switch it off \
             and on. This only works for whoever sits at the PC, not over the network."
        ),
        Problem::NoNode(node) => format!(
            "OpenVRX can't reach the {name}: {node} isn't there. That happens to programs that run in a container or a sandbox. \
             Start OpenVRX outside of it, or let the container have the PC's devices."
        ),
        Problem::NotAllowed => format!(
            "Linux has locked the {name} out. A program that guards the USB ports does that, such as USBGuard. Allow the device there, \
             and all other parts of the {name} too."
        ),
    })
}

/// What to do about a driver that is registered, but whose library isn't there.
pub(crate) fn repair(driver: &str) -> String {
    match driver {
        "lighthouse" | "vrlink" => "SteamVR is there, but the file with this driver's code for Linux isn't. Let Steam check SteamVR's files: \
            Properties, Installed Files, \"Verify integrity\"."
            .to_owned(),
        _ if is_for_windows(driver) => get(driver).to_owned(),
        _ => "The driver is registered with SteamVR, but its code for Linux isn't there. Install the program that it belongs to again. \
            Perhaps it's only made for Windows."
            .to_owned(),
    }
}

/// Drivers of programs that only exist for Windows, as of SteamVR 2.19.
fn is_for_windows(driver: &str) -> bool {
    matches!(driver, "oculus" | "oasis" | "playstation_vr2" | "pico")
}

/// How to get a driver.
pub(crate) fn get(driver: &str) -> &'static str {
    match driver {
        "lighthouse" | "vrlink" => "Install SteamVR. It's free on Steam, and OpenVRX uses the driver in it, also on Linux.",
        _ if is_for_windows(driver) => {
            "This driver is only made for Windows, so OpenVRX can't use the headset on Linux. Monado, another runtime for VR, has drivers of \
             its own for some headsets."
        }
        _ => "Install the software its maker offers for SteamVR, if there is any for Linux.",
    }
}

#[cfg(test)]
mod tests {
    use openvrx_core::display::PixelRect;
    use openvrx_core::hardware::HardwareItem;

    use super::super::explain;
    use super::super::tests::item;
    use super::*;
    use crate::testing;

    /// The part of a Vive that its driver needs.
    fn vive(problem: Problem) -> Device {
        Device { problem: Some(problem), ..testing::port(1).device(0x28de, 0x2000, "LHR-00000001", "Lighthouse FPGA RX") }
    }

    fn closed() -> Problem {
        Problem::Closed("/dev/hidraw3".into())
    }

    #[test]
    fn a_display_that_is_kept_for_headsets_is_used() {
        let told = explain(&HardwareItem { panel: PanelState::Reserved { target: 1 }, ..item("htc_vive") });
        assert!(told.ready && told.text.contains("borrows"), "{}", told.text);
        assert!(told.advice.is_some_and(|advice| advice.contains("hasn't been tried")));
    }

    #[test]
    fn a_driver_that_shows_the_pictures_itself_is_no_use_yet() {
        let told = explain(&HardwareItem { panel: PanelState::Reserved { target: 1 }, ..item("oculus_rift") });
        assert!(!told.ready && told.advice.unwrap().contains("on Linux yet"), "{}", told.text);
    }

    #[test]
    fn whoever_may_not_use_a_headset_gets_the_rule_for_it() {
        let blocked = blocked("HTC Vive", &vive(closed())).unwrap();
        for word in ["/dev/hidraw3", "steam-devices", r#"KERNEL=="hidraw*", ATTRS{idVendor}=="28de", TAG+="uaccess""#, "plug it in again"] {
            assert!(blocked.contains(word), "{word}: {blocked}");
        }
        let told = explain(&HardwareItem { panel: PanelState::Reserved { target: 1 }, blocked: Some(blocked.clone()), ..item("htc_vive") });
        assert!(!told.ready && told.advice == Some(blocked), "{}", told.text);
    }

    #[test]
    fn every_reason_has_its_own_words() {
        let all = [closed(), Problem::NoNode("/dev/hidraw3".into()), Problem::NotAllowed];
        let told = all.map(|problem| blocked("HTC Vive", &vive(problem)).unwrap());
        assert!(told[1].contains("container") && told[2].contains("USBGuard"));
        assert_ne!(told[0], told[1]);
        assert_eq!(blocked("HTC Vive", &vive(Problem::Code(43))), None);
        assert_eq!(blocked("HTC Vive", &Device { problem: None, ..vive(closed()) }), None);
    }

    #[test]
    fn the_rule_for_a_bluetooth_device_goes_by_the_kernels_name() {
        let instance = r"BTHENUM\HID_VID&0002045E_PID&065B\&001122AABBCC_0".to_owned();
        let device = Device { instance, id: UsbId { vid: 0x045e, pid: 0x065b }, ..vive(closed()) };
        let blocked = blocked("Controller", &device).unwrap();
        assert!(blocked.contains(r#"KERNELS=="0005:045E:065B.*""#) && !blocked.contains("idVendor"), "{blocked}");
    }

    #[test]
    fn a_monitor_is_named_with_its_refresh_rate() {
        let panel = PanelState::Desktop { monitor: "DP-1".into(), bounds: PixelRect::default(), refresh_hz: 89.9 };
        let told = explain(&HardwareItem { panel, ..item("htc_vive") });
        assert!(!told.ready && told.text.contains("DP-1 at 90 Hz"), "{}", told.text);
    }
}
