//! From a list of devices to the products on the desk.
//!
//! A headset is several USB devices behind a hub of its own. They are brought
//! together by what they share: the hub, or the container id that Windows gives
//! to everything in one housing. Only devices that are known to be in such a
//! headset join it through the hub: a tracker that is charging in the
//! headset's spare USB socket stays a tracker.

use std::cmp::Reverse;
use std::collections::HashMap;

use openvrx_core::hardware::{HardwareKind, UsbId};

use crate::drivers::{fit, Fit, KnownDriver};
use crate::ids::{self, ContainerId};
use crate::products::{self, Mark, Product, HEADSETS, OTHERS};
use crate::scan::Device;

/// Vendors whose numbers are in devices of many makers, because they come with
/// a chip or a tool. SteamVR's lighthouse driver claims all of Keil's, which
/// are in hobbyists' programming adapters as well.
const SHARED_VENDORS: [u16; 1] = [0xc251];

/// One product that is plugged in.
#[derive(Debug)]
pub(crate) struct Unit {
    /// Its entry in the table. `None` when only a driver claims it.
    pub product: Option<&'static Product>,
    /// The first half of its key.
    pub slug: String,
    /// Name for the user.
    pub name: String,
    /// Who makes it, or nothing.
    pub vendor: String,
    /// What it is.
    pub kind: HardwareKind,
    /// Positions of its devices in the list: the one that identifies it, then
    /// the others, hubs last.
    pub members: Vec<usize>,
}

impl Unit {
    /// Its key when nothing else is known about it: the product with the serial
    /// number, the Bluetooth address or the port.
    pub fn key(&self, devices: &[Device]) -> String {
        let first = &devices[self.members[0]];
        let which = match (self.serial(devices), &first.port) {
            (Some(serial), _) => serial.to_owned(),
            (None, Some(port)) => format!("port-{port}"),
            (None, None) => ids::bluetooth_address(&first.instance).unwrap_or_else(|| ids::unit(&first.instance)).to_owned(),
        };
        format!("{}/{which}", self.slug)
    }

    /// The serial number of the device that identifies it.
    pub fn serial<'a>(&self, devices: &'a [Device]) -> Option<&'a str> {
        ids::serial(&devices[self.members[0]].instance)
    }

    /// The numbers of its devices, each once.
    pub fn usb(&self, devices: &[Device]) -> Vec<UsbId> {
        let mut usb = Vec::new();
        for &member in &self.members {
            if !usb.contains(&devices[member].id) {
                usb.push(devices[member].id);
            }
        }
        usb
    }
}

/// Find the products among the devices.
pub(crate) fn units(devices: &[Device], drivers: &[KnownDriver]) -> Vec<Unit> {
    let mut search = Search::new(devices);
    for product in HEADSETS {
        search.find(product);
    }
    search.complete();
    for product in OTHERS {
        search.find(product);
    }
    search.find_claimed(drivers);
    search.units
}

/// What the devices of one product have in common.
struct Housing {
    /// The hub they are behind. To Windows a USB 3 hub is two.
    hubs: Vec<usize>,
    container: Option<ContainerId>,
}

struct Search<'a> {
    devices: &'a [Device],
    /// The hub each device is plugged into.
    parent: Vec<Option<usize>>,
    taken: Vec<bool>,
    units: Vec<Unit>,
}

impl<'a> Search<'a> {
    fn new(devices: &'a [Device]) -> Self {
        // Windows doesn't care about capitals in these ids.
        let place: HashMap<String, usize> = devices.iter().enumerate().map(|(i, device)| (device.instance.to_ascii_uppercase(), i)).collect();
        let parent = devices.iter().map(|device| place.get(&device.parent.as_ref()?.to_ascii_uppercase()).copied()).collect();
        Self { devices, parent, taken: vec![false; devices.len()], units: Vec::new() }
    }

    /// The hubs above a device, nearest first, without the one in the PC.
    fn above(&self, device: usize) -> impl Iterator<Item = usize> + '_ {
        // USB allows five hubs in a row. The limit is for data that goes in circles.
        std::iter::successors(self.parent[device], |&hub| self.parent[hub]).take(8)
    }

    fn free(&self) -> impl Iterator<Item = usize> + '_ {
        (0..self.devices.len()).filter(|&i| !self.taken[i])
    }

    fn find(&mut self, product: &'static Product) {
        for mark in product.marks {
            // Taking one takes others with it, so look again after each. A device
            // with a serial number comes first: that makes the better key.
            let next = |search: &Self| {
                let proven = search.free().filter_map(|i| Some((i, search.proof(mark, product, i)?)));
                proven.min_by_key(|&(i, _)| ids::serial(&search.devices[i].instance).is_none())
            };
            while let Some((first, inside)) = next(self) {
                self.take(product, first, inside);
            }
        }
    }

    /// If the device proves that the product is there: one that is in its housing
    /// for sure, mostly itself.
    fn proof(&self, mark: &Mark, product: &Product, device: usize) -> Option<usize> {
        let it = &self.devices[device];
        let itself = |proven: bool| proven.then_some(device);
        match *mark {
            Mark::Is(id) => itself(it.id == id),
            Mark::BehindHubOf(id, maker) => {
                // A hub that is taken belongs to a headset that was found before.
                itself(it.id == id && self.above(device).any(|hub| !self.taken[hub] && self.devices[hub].id.vid == maker))
            }
            // The other device is in nothing else, so it's the one that knows where the housing is.
            Mark::With(id, other) => {
                let is_with = |i: usize| self.devices[i].id == other && self.holds(&self.housing(product, i), device);
                self.free().find(|&i| it.id == id && is_with(i))
            }
            Mark::Named(maker, word) => {
                itself(it.id.vid == maker && !it.hub && it.name.as_deref().is_some_and(|name| products::contains(name, word)))
            }
        }
    }

    /// The housing of a product, seen from a device that is in it.
    fn housing(&self, product: &Product, device: usize) -> Housing {
        // The outermost hub of the headset's maker. If there is none, a product
        // of several devices must have some hub, so the nearest is inside.
        let own = self.above(device).filter(|&hub| product.hubs.contains(&self.devices[hub].id.vid)).last();
        let hub = own.or_else(|| self.above(device).next().filter(|_| product.has_parts()));
        let container = |i: usize| self.devices[i].container.filter(|_| product.container);
        // The two halves of a USB 3 hub hang on different hubs of the PC. The container id brings them together.
        let halves = hub.and_then(container);
        let is_half = |i: usize| self.devices[i].hub && halves.is_some() && container(i) == halves;
        let hubs = (0..self.devices.len()).filter(|&i| Some(i) == hub || is_half(i)).collect();
        Housing { hubs, container: container(device) }
    }

    fn holds(&self, housing: &Housing, device: usize) -> bool {
        let behind = housing.hubs.contains(&device) || self.above(device).any(|hub| housing.hubs.contains(&hub));
        behind || self.shares_container(housing, device)
    }

    fn shares_container(&self, housing: &Housing, device: usize) -> bool {
        housing.container.is_some() && self.devices[device].container == housing.container
    }

    /// `first` identifies the product, and `inside` is in its housing for sure.
    fn take(&mut self, product: &'static Product, first: usize, inside: usize) {
        // A headset whose hubs aren't known can come in pieces. What identifies it is in every
        // one, so if this is a piece, it belongs to the headset that doesn't have it yet.
        let id = self.devices[first].id;
        let lacks_it = |unit: &Unit| unit.product.is_some_and(|it| it.name == product.name) && !self.include(&unit.members, id);
        let known = self.units.iter().position(|unit| product.has_parts() && lacks_it(unit));
        let mut members = known.map_or_else(Vec::new, |unit| self.units[unit].members.clone());
        members.push(first);

        let housing = self.housing(product, inside);
        for i in self.free().filter(|&i| i != first) {
            let it = &self.devices[i];
            let expected = product.has(it.id) || it.hub && product.hubs.contains(&it.id.vid);
            let belongs = self.shares_container(&housing, i) || expected && self.holds(&housing, i);
            // There is only one of these in a headset. Another is a tracker in its spare socket.
            let one_too_many = product.needs == Some(it.id) && self.include(&members, it.id);
            if belongs && !one_too_many {
                members.push(i);
            }
        }
        match known {
            Some(unit) => self.units[unit].members = self.claimed(members),
            None => self.add(Some(product), product.kind, members),
        }
    }

    /// Whether one of these devices has this number.
    fn include(&self, devices: &[usize], id: UsbId) -> bool {
        devices.iter().any(|&i| self.devices[i].id == id)
    }

    /// A headset whose hubs aren't known can end up without its tracking part,
    /// which then looks like a tracker. It gets the nearest of these.
    ///
    /// That can still be a tracker that is charging. Then the two have changed
    /// places, which only shows in the tracker's serial number: to USB they are
    /// the same thing. Calling a headset incomplete that isn't would be worse.
    fn complete(&mut self) {
        for unit in 0..self.units.len() {
            let Some(part) = self.units[unit].product.and_then(|product| product.needs) else { continue };
            let members = &self.units[unit].members;
            if self.include(members, part) {
                continue;
            }
            let shared_hubs = |i: usize| self.above(i).filter(|&hub| self.above(members[0]).any(|other| other == hub)).count();
            // Several devices on one cable are behind a hub, so one in the PC's own socket isn't in a headset.
            let candidates = self.free().filter(|&i| self.devices[i].id == part && self.parent[i].is_some());
            let nearest = candidates.max_by_key(|&i| (shared_hubs(i), Reverse(&self.devices[i].instance)));
            if let Some(nearest) = nearest {
                self.taken[nearest] = true;
                // After the device that identified it, whose serial number stays the product's.
                self.units[unit].members.insert(1, nearest);
            }
        }
    }

    /// Devices that aren't in the table but that a driver is for.
    fn find_claimed(&mut self, drivers: &[KnownDriver]) {
        type Presence = fn(&KnownDriver) -> &[String];
        let kinds: [(HardwareKind, Presence); 2] =
            [(HardwareKind::Headset, |driver| &driver.hmd_presence), (HardwareKind::Other, |driver| &driver.other_presence)];
        for (kind, presence) in kinds {
            for wanted in [Fit::Exact, Fit::Vendor] {
                let next = |search: &Self| search.free().find(|&i| search.claim(i, drivers, presence) == Some(wanted));
                while let Some(first) = next(self) {
                    // Whatever else the driver claims in the same place is the same product.
                    let it = &self.devices[first];
                    let same = |i: usize| {
                        let other = &self.devices[i];
                        let place = it.container.is_some() && other.container == it.container || it.parent.is_some() && other.parent == it.parent;
                        place && other.id.vid == it.id.vid && self.claim(i, drivers, presence).is_some()
                    };
                    let mut members: Vec<usize> = self.free().filter(|&i| i != first && same(i)).collect();
                    members.insert(0, first);
                    self.add(None, kind, members);
                }
            }
        }
    }

    /// How surely a driver is for a device of which nothing else is known.
    fn claim(&self, device: usize, drivers: &[KnownDriver], presence: fn(&KnownDriver) -> &[String]) -> Option<Fit> {
        let it = &self.devices[device];
        if it.hub || products::is_only_a_part(it.id) {
            return None;
        }
        let best = drivers.iter().filter_map(|driver| fit(presence(driver), it.id)).max();
        best.filter(|&fit| fit == Fit::Exact || !SHARED_VENDORS.contains(&it.id.vid))
    }

    /// Take these devices out of the search, and put them in the order for [`Unit::members`].
    fn claimed(&mut self, mut members: Vec<usize>) -> Vec<usize> {
        for &member in &members {
            self.taken[member] = true;
        }
        members[1..].sort_by_key(|&i| (self.devices[i].hub, self.devices[i].id));
        members
    }

    fn add(&mut self, product: Option<&'static Product>, kind: HardwareKind, members: Vec<usize>) {
        let members = self.claimed(members);
        let first = &self.devices[members[0]];
        let unit = match product {
            Some(product) => Unit {
                product: Some(product),
                slug: product.slug.to_owned(),
                name: product.title(first.name.as_deref()),
                vendor: product.vendor.to_owned(),
                kind,
                members,
            },
            None => Unit {
                product: None,
                slug: format!("usb-{:04x}-{:04x}", first.id.vid, first.id.pid),
                name: members.iter().find_map(|&i| self.devices[i].name.clone()).unwrap_or_else(|| format!("unknown device {}", first.id)),
                vendor: products::maker_name(first.id.vid).to_owned(),
                kind,
                members,
            },
        };
        self.units.push(unit);
    }
}

#[cfg(test)]
mod tests;
