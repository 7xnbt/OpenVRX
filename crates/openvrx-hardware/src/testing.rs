//! Made-up PCs for the tests.
//!
//! The trees of devices are like those of real headsets: the same numbers, the
//! same hubs, the same use of serial numbers and container ids. The serial
//! numbers themselves are invented.

use std::hash::{DefaultHasher, Hash, Hasher};
use std::io;
use std::sync::{Arc, Mutex, MutexGuard};

use openvrx_core::hardware::UsbId;

use crate::edid::{self, Edid};
use crate::ids::{self, ContainerId};
use crate::panel::{Display, Reach};
use crate::scan::{Device, DriverDisplay, Source};

/// What the link boxes of all Vives report as their container id here. It's
/// more than the truth, which is only known of one, to test the worst case.
const EVERY_LINK_BOX: u128 = 0x6c62;
/// The hub in the headset, and what is soldered to it. See [`ContainerId::new`].
const EVERY_VIVE: u128 = 0x63736d73_7835_7878_0000_000000000001;
/// How the names of this PC's USB ports begin.
const CONTROLLER: &str = "0.0000-0.";

pub(crate) fn container(number: u128) -> Option<ContainerId> {
    ContainerId::new(number)
}

/// The position of a device in the tree: what it's plugged into.
#[derive(Clone)]
pub(crate) struct Place {
    parent: Option<String>,
    ports: String,
}

/// A port of the PC.
pub(crate) fn port(number: u8) -> Place {
    Place { parent: None, ports: format!("{number}") }
}

impl Place {
    /// A device that is plugged in here.
    pub fn device(&self, vid: u16, pid: u16, serial: &str, name: &str) -> Device {
        // Like Windows: without a serial number the id is made from the port.
        let unit = if serial.is_empty() { format!("6&1&0&{}", self.ports) } else { serial.to_owned() };
        Device {
            instance: format!(r"USB\VID_{vid:04X}&PID_{pid:04X}\{unit}"),
            id: UsbId { vid, pid },
            name: ids::readable(name),
            container: None,
            port: Some(format!("{CONTROLLER}{}", self.ports)),
            parent: self.parent.clone(),
            hub: false,
            problem: None,
        }
    }

    /// A hub that is plugged in here.
    pub fn hub(&self, vid: u16, pid: u16) -> Device {
        Device { hub: true, ..self.device(vid, pid, "", "USB2.0 HUB") }
    }
}

impl Device {
    /// A port of this hub.
    pub fn port(&self, number: u8) -> Place {
        let own = self.port.as_deref().and_then(|port| port.strip_prefix(CONTROLLER)).unwrap_or_default();
        Place { parent: Some(self.instance.clone()), ports: format!("{own}.{number}") }
    }

    pub fn within(self, number: u128) -> Self {
        Self { container: container(number), ..self }
    }
}

/// A Vive with its link box, as Windows lists it. `serial` is the headset's.
pub(crate) fn vive(place: &Place, serial: &str) -> Vec<Device> {
    let link_box = place.hub(0x0bb4, 0x2210).within(EVERY_LINK_BOX);
    let headset = link_box.port(1).hub(0x0bb4, 0x2134).within(EVERY_VIVE);
    let digits = serial.trim_start_matches(|c: char| !c.is_ascii_digit());
    vec![
        // Windows has no useful order either.
        headset.port(6).device(0x28de, 0x2101, &format!("A{digits}"), "Watchman Dongle").within(EVERY_VIVE),
        headset.port(2).device(0x0bb4, 0x2c87, "", "HTC Vive"),
        headset.port(5).device(0x0bb4, 0x2c87, &format!("B{digits}"), "HTC Vive").within(EVERY_VIVE),
        link_box.clone(),
        headset.port(7).device(0x28de, 0x2101, &format!("C{digits}"), "Watchman Dongle").within(EVERY_VIVE),
        headset.port(1).device(0x28de, 0x2000, serial, "Lighthouse FPGA RX"),
        headset,
        link_box.port(2).device(0x0bb4, 0x0306, &format!("D{digits}"), "BCM2045A0"),
    ]
}

/// The container id of the Visor below.
pub(crate) const VISOR: u128 = 0xde11;

/// A Dell Visor. A USB 3 hub is two hubs to Windows, and the two halves of the
/// headset hang on different ones; only the container id is the same.
pub(crate) fn visor(slow: &Place, fast: &Place) -> Vec<Device> {
    let (slow, fast) = (slow.hub(0x04b4, 0x6506).within(VISOR), fast.hub(0x04b4, 0x6504).within(VISOR));
    vec![
        fast.port(1).device(0x045e, 0x0659, "SENSORS-0001", "HoloLens Sensors").within(VISOR),
        slow.port(3).device(0x413c, 0xb0d5, "VISOR-0001", "QHMD").within(VISOR),
        slow,
        fast,
    ]
}

/// Home-made receivers on two plain hubs, and a tracker that is charging next to them.
pub(crate) fn receivers_and_tracker(place: &Place) -> Vec<Device> {
    let outer = place.hub(0x0a05, 0x7211).within(0x0a05_0001);
    let inner = outer.port(4).hub(0x0a05, 0x7211).within(0x0a05_0002);
    let radio = |place: Place, serial: &str| place.device(0x28de, 0x2102, serial, "Valve VR Radio & HMD Mic");
    vec![
        radio(outer.port(1), "RADIO-1"),
        radio(outer.port(2), "RADIO-2"),
        radio(inner.port(3), "RADIO-3"),
        inner.port(1).device(0x28de, 0x2300, "LHR-00000009", "LHR"),
        outer,
        inner,
    ]
}

/// A display, named as Windows names it: `HVRAA01`.
pub(crate) fn display(name: &str, reach: Reach) -> Display {
    Display { id: edid::from_windows_name(name), alias: None, container: None, headset: false, reach }
}

pub(crate) fn on_desktop(name: &str, number: u8) -> Display {
    let bounds = openvrx_core::display::PixelRect { x: 0, y: 0, width: 2160, height: 1200 };
    display(name, Reach::Desktop { monitor: format!(r"\\.\DISPLAY{number}"), bounds, refresh_hz: 90.0 })
}

/// What NVIDIA's driver says about a display.
pub(crate) fn nvidia(name: &str, housing: u128) -> DriverDisplay {
    (Edid { id: edid::from_windows_name(name).unwrap(), container: container(housing), headset: housing != 0 }, "NVIDIA")
}

/// A PC that a test plugs things into.
#[derive(Default)]
pub(crate) struct FakePc {
    pub devices: Vec<Device>,
    pub displays: Vec<Display>,
    /// All displays the graphics driver knows.
    pub nvidia: Vec<DriverDisplay>,
    /// Windows fails to list the devices.
    pub broken: bool,
    /// Windows fails to list the displays.
    pub blind: bool,
    /// What Windows' displays turn into while the graphics driver searches.
    pub meanwhile: Option<Vec<Display>>,
    /// How often the devices were listed.
    pub looks: usize,
    /// How often the graphics driver had to search its connectors.
    pub searches: usize,
}

impl Source for FakePc {
    fn devices(&mut self) -> io::Result<Vec<Device>> {
        self.looks += 1;
        if self.broken {
            return Err(io::Error::other("broken by the test"));
        }
        Ok(self.devices.clone())
    }

    fn devices_mark(&mut self) -> u64 {
        let mut hasher = DefaultHasher::new();
        self.broken.hash(&mut hasher);
        self.devices.iter().for_each(|device| device.instance.hash(&mut hasher));
        hasher.finish()
    }

    fn displays(&mut self) -> io::Result<Vec<Display>> {
        if self.blind {
            return Err(io::Error::other("broken by the test"));
        }
        Ok(self.displays.clone())
    }

    fn driver_displays(&mut self, search: bool) -> Vec<DriverDisplay> {
        if search {
            self.searches += 1;
            self.displays = self.meanwhile.take().unwrap_or_else(|| std::mem::take(&mut self.displays));
        }
        self.nvidia.clone()
    }
}

/// The same PC in the hands of a test and of the watcher's thread.
#[derive(Clone, Default)]
pub(crate) struct SharedPc(Arc<Mutex<FakePc>>);

impl SharedPc {
    pub fn lock(&self) -> MutexGuard<'_, FakePc> {
        self.0.lock().unwrap()
    }
}

impl Source for SharedPc {
    fn devices(&mut self) -> io::Result<Vec<Device>> {
        self.lock().devices()
    }

    fn devices_mark(&mut self) -> u64 {
        self.lock().devices_mark()
    }

    fn displays(&mut self) -> io::Result<Vec<Display>> {
        self.lock().displays()
    }

    fn driver_displays(&mut self, search: bool) -> Vec<DriverDisplay> {
        self.lock().driver_displays(search)
    }
}
