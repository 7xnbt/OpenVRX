//! Whose filter can be chosen: all devices, the kinds of them, and every
//! single one, also those that are off now but have settings of their own.

use openvrx_brand::icons;
use openvrx_core::DeviceSnapshot;
use openvrx_tracking::filters::{distinct_names, EffectiveFilter, FilterConfig, FilterKind, FilterTarget};

use crate::model::{device_order, display_name, Model};

/// One that can be chosen.
pub(super) struct Entry<'a> {
    pub target: FilterTarget,
    /// What it is called in the list.
    pub name: String,
    /// `None` only for all devices.
    pub kind: Option<FilterKind>,
    /// The device, while the runtime knows it.
    pub device: Option<&'a DeviceSnapshot>,
    /// What it uses.
    pub filter: EffectiveFilter,
    /// The simulation made it up.  Only the devices of drivers are filtered.
    pub simulated: bool,
}

impl Entry<'_> {
    /// Its poses go through a filter.
    pub fn filtered(&self) -> bool {
        !self.simulated && self.filter.numbers().is_some()
    }

    /// It is a device that is switched on.
    pub fn on(&self) -> bool {
        self.device.is_some_and(|device| device.connected)
    }

    /// It has settings of its own.
    pub fn has_own(&self) -> bool {
        self.target != FilterTarget::All && self.filter.from == self.target
    }

    pub fn glyph(&self) -> &'static str {
        match self.kind {
            None => icons::SQUARES_FOUR,
            Some(FilterKind::Headset) => icons::VIRTUAL_REALITY,
            Some(FilterKind::Controllers) => icons::GAME_CONTROLLER,
            Some(FilterKind::Trackers) => icons::TARGET,
        }
    }

    /// How it is filtered, in one short line.
    pub fn line(&self) -> String {
        if self.simulated {
            return "Simulated, never filtered".into();
        }
        let off = if matches!(self.target, FilterTarget::Device(_)) && !self.on() { " · switched off" } else { "" };
        format!("{}{off}", self.filter.line(&self.target))
    }
}

/// Everybody, in the order of the list.
pub(super) fn list<'a>(model: &'a Model, filters: &FilterConfig) -> Vec<Entry<'a>> {
    let all = filters.used_by(&FilterTarget::All, None);
    let mut list = vec![Entry { target: FilterTarget::All, name: "All devices".into(), kind: None, device: None, filter: all, simulated: false }];
    list.extend(FilterKind::ALL.map(|kind| Entry {
        target: FilterTarget::Kind(kind),
        name: kind.name().into(),
        kind: Some(kind),
        device: None,
        filter: filters.of_kind(kind),
        simulated: false,
    }));
    let first = list.len();
    let mut devices: Vec<&DeviceSnapshot> = model.devices.iter().filter(|device| !device.descriptor.serial.is_empty()).collect();
    devices.sort_by_key(|device| device_order(device));
    for device in devices {
        let (serial, class) = (&device.descriptor.serial, device.descriptor.class);
        let Some(kind) = FilterKind::of(class) else { continue };
        list.push(Entry {
            target: FilterTarget::Device(serial.clone()),
            name: display_name(device),
            kind: Some(kind),
            device: Some(device),
            filter: filters.effective(kind, serial),
            simulated: is_simulated(model, device),
        });
    }
    for (serial, own) in &filters.devices {
        let target = FilterTarget::Device(serial.clone());
        if list.iter().any(|entry| entry.target == target) {
            continue;
        }
        let kind = own.kind.unwrap_or(FilterKind::Trackers);
        list.push(Entry {
            name: if own.name.is_empty() { serial.clone() } else { own.name.clone() },
            kind: Some(kind),
            device: None,
            filter: filters.effective(kind, serial),
            simulated: false,
            target,
        });
    }
    let names: Vec<(String, String)> = list[first..].iter().filter_map(|entry| Some((entry.name.clone(), entry.target.serial()?.to_owned()))).collect();
    for (entry, name) in list[first..].iter_mut().zip(distinct_names(&names)) {
        entry.name = name;
    }
    list
}

/// Whether a device comes from OpenVRX's simulation and not from a driver.
fn is_simulated(model: &Model, device: &DeviceSnapshot) -> bool {
    let Some(info) = &model.info else { return false };
    let provider = &device.descriptor.provider;
    let driver = info.native_drivers.iter().any(|driver| driver.name == *provider);
    !driver && info.providers.iter().any(|known| known.simulation && known.id == *provider)
}
