//! What a look at the PC brings back, before anybody has made sense of it.

use std::io;

use openvrx_core::hardware::UsbId;

use crate::edid::Edid;
use crate::ids::ContainerId;
use crate::panel::Display;

/// A device that is plugged in, or connected by Bluetooth.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Device {
    /// Windows' name for it, unique in this PC.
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
    /// Why Windows can't use it, as the number the Device Manager shows.
    pub problem: Option<u32>,
}

/// A display that a graphics driver knows, and whose driver that is.
pub(crate) type DriverDisplay = (Edid, &'static str);

/// Where the facts come from: Windows, or a story told by a test.
pub(crate) trait Source {
    /// Every USB device with its hubs, and every connected Bluetooth input device.
    fn devices(&mut self) -> io::Result<Vec<Device>>;

    /// A number that changes when `devices` would. Costs much less.
    fn devices_mark(&mut self) -> u64;

    /// The displays Windows knows, always in the same order. Windows can refuse
    /// to tell, for example in a remote session.
    fn displays(&mut self) -> io::Result<Vec<Display>>;

    /// The displays the graphics drivers know, always in the same order.
    ///
    /// With `search` the drivers go through all their connectors, which mostly
    /// takes a tenth of a second, but can take seconds. Without it they only say
    /// what is at the connectors that were there at the last search.
    fn driver_displays(&mut self, search: bool) -> Vec<DriverDisplay>;
}
