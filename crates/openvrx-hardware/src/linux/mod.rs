//! What Linux says, in the files of the kernel below `/sys`.
//!
//! * [`usb`]: the USB devices, with their hubs and housings.
//! * [`bluetooth`]: the input devices that are connected by Bluetooth.
//! * [`access`]: whether this user may talk to them.
//! * [`displays`]: what is at the connectors of the graphics cards.
//! * [`notify`]: the kernel's and udev's reports of plug-ins.
//!
//! Only files are read. No device is opened, so nothing is woken, and the
//! desktop keeps its rights over the graphics cards.

mod access;
mod bluetooth;
mod displays;
mod notify;
#[cfg(test)]
pub(crate) mod testing;
mod usb;

use std::ffi::OsStr;
use std::fs;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io;
use std::path::{Path, PathBuf};

pub use displays::{connector_of, connector_with, connectors, Card, Connector, ConnectorError, DeviceNumber, PciAddress};

use crate::panel::Display;
use crate::scan::{Device, DriverDisplay, Source};
use crate::watcher::Nudge;

/// Where the kernel's files are. Tests make up their own.
#[derive(Debug, Clone)]
pub(crate) struct Tree {
    sys: PathBuf,
    dev: PathBuf,
    /// Whether this user may read and write a device's node.
    access: fn(&Path) -> io::Result<()>,
}

impl Default for Tree {
    fn default() -> Self {
        Self { sys: "/sys".into(), dev: "/dev".into(), access: access::read_and_write }
    }
}

impl Tree {
    /// The names in one of the kernel's folders, sorted. A folder that isn't
    /// there means that the kernel has no such devices (or was built without
    /// them), but only while `/sys` itself is there: without that, nothing is
    /// known at all.
    fn names(&self, folder: &str) -> io::Result<Vec<String>> {
        let entries = match fs::read_dir(self.sys.join(folder)) {
            Ok(entries) => entries,
            Err(error) if error.kind() == io::ErrorKind::NotFound && self.sys.join("class").is_dir() => return Ok(Vec::new()),
            Err(error) => return Err(io::Error::new(error.kind(), format!("{}: {error}", self.sys.join(folder).display()))),
        };
        // An entry that goes away meanwhile is one that was unplugged.
        let mut names: Vec<String> = entries.flatten().filter_map(|entry| entry.file_name().into_string().ok()).collect();
        names.sort();
        Ok(names)
    }

    fn devices(&self) -> io::Result<Vec<Device>> {
        let mut devices = usb::list(self)?;
        devices.extend(bluetooth::list(self)?);
        Ok(devices)
    }

    fn mark(&self) -> u64 {
        let mut hasher = DefaultHasher::new();
        // An error is a mark like any other: when it goes away, that's a change.
        usb::mark(self).map_err(|error| error.kind()).hash(&mut hasher);
        bluetooth::mark(self).map_err(|error| error.kind()).hash(&mut hasher);
        hasher.finish()
    }
}

/// What is in one of the kernel's small files, without the end of the line.
/// `None` when it isn't there or empty: which files there are depends on the
/// device and on the version of the kernel.
fn text(file: &Path) -> Option<String> {
    let content = fs::read(file).ok()?;
    let text = String::from_utf8_lossy(&content).trim().to_owned();
    (!text.is_empty()).then_some(text)
}

/// The last part of the path that a link leads to.
fn target_name(link: &Path) -> Option<String> {
    fs::canonicalize(link).ok()?.file_name().and_then(OsStr::to_str).map(str::to_owned)
}

/// One look at this PC's devices and displays, for a program that only asks
/// once and wants to hear of nothing later.
#[derive(Default)]
pub(crate) struct OneLook(Tree);

impl Source for OneLook {
    fn devices(&mut self) -> io::Result<Vec<Device>> {
        self.0.devices()
    }

    fn devices_mark(&mut self) -> u64 {
        0
    }

    fn displays(&mut self) -> io::Result<Vec<Display>> {
        displays::list(&self.0)
    }

    fn driver_displays(&mut self, _search: bool) -> Vec<DriverDisplay> {
        Vec::new()
    }
}

/// This PC. Lives on the watcher's thread.
pub(crate) struct ThisPc {
    tree: Tree,
    /// Tells the log what is at the connectors, when that changes.
    log: displays::Log,
    /// Reports plug-ins for as long as it exists. `None` when the kernel
    /// refuses to: then the regular checks find them, some seconds later.
    _notifications: Option<notify::Notifications>,
}

impl ThisPc {
    /// Have plug-ins reported to `nudge` from now on.
    pub fn new(nudge: Nudge) -> Self {
        let notifications = notify::Notifications::start(nudge)
            .inspect_err(|error| tracing::warn!(%error, "the kernel doesn't report plug-ins; new devices are noticed later"));
        Self { tree: Tree::default(), log: displays::Log::default(), _notifications: notifications.ok() }
    }
}

impl Source for ThisPc {
    fn devices(&mut self) -> io::Result<Vec<Device>> {
        self.tree.devices()
    }

    fn devices_mark(&mut self) -> u64 {
        self.tree.mark()
    }

    fn displays(&mut self) -> io::Result<Vec<Display>> {
        self.log.tell(&self.tree);
        displays::list(&self.tree)
    }

    /// No graphics driver for Linux hides a headset's display from the kernel.
    fn driver_displays(&mut self, _search: bool) -> Vec<DriverDisplay> {
        Vec::new()
    }
}

#[cfg(test)]
mod tests;
