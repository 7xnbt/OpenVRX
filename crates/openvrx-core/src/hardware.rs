//! VR hardware plugged into the PC, as opposed to devices being tracked.
//!
//! A headset shows up here the moment its USB cable is connected, before any
//! driver runs.  That is how the runtime knows which driver to start, and
//! what to tell the user when there is none.

use serde::{Deserialize, Serialize};

use crate::display::{EdidId, PixelRect};

/// What a piece of hardware is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HardwareKind {
    /// A headset.
    Headset,
    /// A controller connected by cable or Bluetooth.
    Controller,
    /// A tracker connected by cable.
    Tracker,
    /// A radio that controllers or trackers connect to.
    Receiver,
    /// Anything else a driver cares about.
    Other,
}

/// Identity of a USB (or Bluetooth) device.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct UsbId {
    /// Vendor.
    pub vid: u16,
    /// Product.
    pub pid: u16,
}

impl std::fmt::Display for UsbId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{:04X}:{:04X}", self.vid, self.pid)
    }
}

/// How a headset's panel can be reached.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "state")]
pub enum PanelState {
    /// Not a headset, or one whose pictures its own driver sends (streaming).
    NotNeeded,
    /// No display with the headset's identity is connected: the video cable
    /// is out or the headset is off.
    Missing,
    /// Windows uses it as an ordinary monitor.
    Desktop {
        /// Device name, `\\.\DISPLAY3`.
        monitor: String,
        /// Where it is on the desktop.
        bounds: PixelRect,
        /// Refresh rate in hertz.
        refresh_hz: f32,
    },
    /// Windows knows it as a headset and keeps the desktop off it.
    Reserved {
        /// Id of the display target.
        target: u32,
    },
    /// The graphics driver hides it from Windows and only offers it through
    /// its own interface.
    DirectMode {
        /// Whose driver.
        vendor: String,
    },
}

/// The driver for a piece of hardware.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "state")]
pub enum DriverMatch {
    /// A driver for it is installed.
    Installed {
        /// Name of the driver (`lighthouse`).
        name: String,
        /// Its folder.
        path: String,
    },
    /// None is installed, but it is known which one would do.
    Missing {
        /// Name of the driver.
        name: String,
        /// What to install, in words for the user.
        get: String,
    },
    /// No driver is known.
    Unknown,
}

/// One product that is plugged in.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HardwareItem {
    /// Stable key of the product and unit, used in events.
    pub key: String,
    /// Product name, e.g. `HTC Vive`.
    pub name: String,
    /// Who makes it.
    pub vendor: String,
    /// What it is.
    pub kind: HardwareKind,
    /// Serial number, when USB reveals one.
    pub serial: Option<String>,
    /// The USB devices that make it up; the one that identified it is first.
    pub usb: Vec<UsbId>,
    /// The panel, for headsets.
    pub panel: PanelState,
    /// The identity of the panel, as Windows or the graphics driver reports
    /// it.  Some headsets' drivers don't say it, and without it the panel
    /// can't be found in direct mode.
    #[serde(default)]
    pub display: Option<EdidId>,
    /// The driver.
    pub driver: DriverMatch,
    /// On Linux: what keeps the driver from the hardware, and what to do about
    /// it, in words for the user.  Mostly that this user may not use it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blocked: Option<String>,
}

/// Everything that is plugged in.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct HardwareReport {
    /// Products, headsets first.
    pub items: Vec<HardwareItem>,
    /// Counts changes, so a reader can tell whether it has seen this report.
    pub generation: u64,
}

impl HardwareReport {
    /// The headsets.
    pub fn headsets(&self) -> impl Iterator<Item = &HardwareItem> {
        self.items.iter().filter(|i| i.kind == HardwareKind::Headset)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reports_survive_json() {
        let report = HardwareReport {
            items: vec![HardwareItem {
                key: "htc_vive/LHR-1".into(),
                name: "HTC Vive".into(),
                vendor: "HTC".into(),
                kind: HardwareKind::Headset,
                serial: Some("LHR-1".into()),
                usb: vec![UsbId { vid: 0x28de, pid: 0x2000 }],
                panel: PanelState::DirectMode { vendor: "NVIDIA".into() },
                display: Some(EdidId { vendor: 0xd222, product: 0xaa01 }),
                driver: DriverMatch::Installed { name: "lighthouse".into(), path: r"C:\drivers\lighthouse".into() },
                blocked: None,
            }],
            generation: 3,
        };
        let text = serde_json::to_string(&report).unwrap();
        assert_eq!(serde_json::from_str::<HardwareReport>(&text).unwrap(), report);
        assert_eq!(report.headsets().count(), 1);
        assert_eq!(report.items[0].usb[0].to_string(), "28DE:2000");
    }
}
