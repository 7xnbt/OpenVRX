//! What Windows and the graphics driver say.

mod cfgmgr;
mod devices;
mod displays;
mod notify;
mod nvapi;

use std::hash::{DefaultHasher, Hash, Hasher};
use std::io;

use crate::panel::Display;
use crate::scan::{Device, DriverDisplay, Source};
use crate::watcher::Nudge;

/// One look at this PC's devices and displays, for a program that only asks
/// once and wants to hear of nothing later: no notifications, and none of
/// the displays NVIDIA hides (a headset is known by its USB devices).
#[derive(Default)]
pub(crate) struct OneLook;

impl Source for OneLook {
    fn devices(&mut self) -> io::Result<Vec<Device>> {
        devices::list()
    }

    fn devices_mark(&mut self) -> u64 {
        0
    }

    fn displays(&mut self) -> io::Result<Vec<Display>> {
        displays::list()
    }

    fn driver_displays(&mut self, _search: bool) -> Vec<DriverDisplay> {
        Vec::new()
    }
}

/// This PC. Lives on the watcher's thread.
pub(crate) struct ThisPc {
    /// NVIDIA's interface. It's only loaded when a headset's display is missing,
    /// so that the graphics card of a laptop can sleep.
    nvidia: Option<nvapi::NvApi>,
    /// Reports plug-ins for as long as it exists.
    _notifications: Vec<notify::Notification>,
}

impl ThisPc {
    /// Have plug-ins reported to `nudge` from now on.
    pub fn new(nudge: Nudge) -> Self {
        Self { nvidia: None, _notifications: notify::all(&nudge) }
    }

    /// Have NVIDIA's driver go through its connectors.
    ///
    /// A failure isn't remembered, so that the next search starts from scratch:
    /// the driver can be installed or updated while this program runs. Windows
    /// reports the monitors when the new one starts, which leads to a search.
    fn search_nvidia(&mut self) {
        let mut api = match self.nvidia.take().map_or_else(nvapi::NvApi::load, Ok) {
            Ok(api) => api,
            Err(reason) => return tracing::debug!(reason, "no headsets in NVIDIA's direct mode can be found"),
        };
        match api.search() {
            Ok(()) => self.nvidia = Some(api),
            Err(error) => tracing::warn!(%error, "NVIDIA's driver can't list its displays"),
        }
    }
}

impl Source for ThisPc {
    fn devices(&mut self) -> io::Result<Vec<Device>> {
        devices::list()
    }

    fn devices_mark(&mut self) -> u64 {
        let mut hasher = DefaultHasher::new();
        // An error is a mark like any other: when it goes away, that's a change.
        devices::instances().map_err(|error| error.raw_os_error()).hash(&mut hasher);
        hasher.finish()
    }

    fn displays(&mut self) -> io::Result<Vec<Display>> {
        displays::list()
    }

    fn driver_displays(&mut self, search: bool) -> Vec<DriverDisplay> {
        if search {
            self.search_nvidia();
        }
        let edids = self.nvidia.as_ref().map(nvapi::NvApi::displays).unwrap_or_default();
        edids.into_iter().map(|edid| (edid, nvapi::VENDOR)).collect()
    }
}
