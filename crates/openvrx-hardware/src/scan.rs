//! What a look at the PC brings back, before anybody has made sense of it.

use std::io;

use openvrx_core::hardware::UsbId;

use crate::edid::Edid;
use crate::ids::ContainerId;
use crate::panel::Display;

/// A device that is plugged in, or connected by Bluetooth.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Device {
    /// Windows' name for it, unique in this PC. On Linux it's put together the
    /// same way, see `linux/usb.rs`.
    pub instance: String,
    /// Vendor and product number.
    pub id: UsbId,
    /// What it calls itself.
    pub name: Option<String>,
    /// The housing it's in.
    pub container: Option<ContainerId>,
    /// The USB port it's in.
    pub port: Option<String>,
    /// Instance id of the hub it's plugged into.
    pub parent: Option<String>,
    /// It's a hub itself.
    pub hub: bool,
    /// Why it can't be used.
    pub problem: Option<Problem>,
}

/// Why a device can't be used although it's plugged in.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) enum Problem {
    /// Windows has a problem with it: the number the Device Manager shows.
    #[cfg_attr(not(windows), allow(dead_code))]
    Code(u32),
    /// Linux: this user may not read and write through this node.
    #[cfg_attr(windows, allow(dead_code))]
    Closed(String),
    /// Linux: this node should be there. It's hidden from programs that run in
    /// a box of their own (a container).
    #[cfg_attr(windows, allow(dead_code))]
    NoNode(String),
    /// Linux: the administrator hasn't allowed the device.
    #[cfg_attr(windows, allow(dead_code))]
    NotAllowed,
}

/// A display that a graphics driver knows, and whose driver that is.
pub(crate) type DriverDisplay = (Edid, &'static str);

/// Where the facts come from: Windows, Linux, or a story told by a test.
pub(crate) trait Source {
    /// Every USB device with its hubs, and every connected Bluetooth input device.
    fn devices(&mut self) -> io::Result<Vec<Device>>;

    /// A number that changes when `devices` would. Costs much less.
    fn devices_mark(&mut self) -> u64;

    /// The displays Windows knows, always in the same order. Windows can refuse
    /// to tell, for example in a remote session. On Linux only those of headsets.
    fn displays(&mut self) -> io::Result<Vec<Display>>;

    /// The displays the graphics drivers know, always in the same order.
    ///
    /// With `search` the drivers go through all their connectors, which mostly
    /// takes a tenth of a second, but can take seconds. Without it they only say
    /// what is at the connectors that were there at the last search.
    fn driver_displays(&mut self, search: bool) -> Vec<DriverDisplay>;
}
