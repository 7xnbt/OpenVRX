//! What is known to be plugged in, and what a new look changes about it.

use std::io;

use openvrx_core::display::EdidId;
use openvrx_core::hardware::{HardwareItem, HardwareKind, HardwareReport, PanelState, UsbId};

use crate::drivers::Drivers;
use crate::identify::{self, Unit};
use crate::ids;
use crate::panel::{self, Display, Reach, Wish};
use crate::products::Picture;
use crate::scan::{Device, DriverDisplay, Problem, Source};
use crate::words::{self, SYSTEM};

/// What changed since the last time.
#[derive(Debug, Clone, PartialEq)]
pub struct HardwareChange {
    /// Everything that is plugged in now.
    pub report: HardwareReport,
    /// What wasn't there before.
    pub appeared: Vec<HardwareItem>,
    /// What is gone, as it was last seen.
    pub vanished: Vec<HardwareItem>,
}

/// A product as it was last seen.
#[derive(Debug)]
struct Known {
    key: String,
    slug: String,
    /// Its devices that have a serial number.
    devices: Vec<String>,
}

/// Everything the watcher knows.
#[derive(Debug, Default)]
pub(crate) struct State {
    drivers: Drivers,
    devices: Vec<Device>,
    /// The displays, Windows' and the hidden ones, as of the last time that
    /// Windows told.
    displays: Vec<Display>,
    /// The headsets they were looked for, by their identifying device.
    looked_for: Vec<String>,
    /// What Windows said at the last look. `None` when it didn't answer.
    from_windows: Option<Vec<Display>>,
    /// What the graphics drivers said. `None` when they weren't asked, because
    /// Windows knew the display of every headset, or didn't answer itself.
    from_drivers: Option<Vec<DriverDisplay>>,
    known: Vec<Known>,
    /// The last look left out a headset that isn't complete.
    waiting: bool,
    /// What went to the log already.
    notes: Vec<String>,
    report: HardwareReport,
}

/// A product, and what has been found out about it.
struct Found {
    unit: Unit,
    key: String,
    panel: PanelState,
    /// The identity of its display.
    display: Option<EdidId>,
}

/// How to look.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct How {
    /// At the displays too, even when there are the same headsets as before.
    pub displays: bool,
    /// Leave out a headset that has just been plugged in and isn't complete:
    /// the rest of it is probably on its way, and what would be said about it
    /// now would be wrong a second later.
    pub patient: bool,
}

impl State {
    pub fn new(drivers: Drivers) -> Self {
        Self { drivers, ..Self::default() }
    }

    /// Everything that is plugged in. Generation 0 before the first look.
    pub fn report(&self) -> &HardwareReport {
        &self.report
    }

    /// Whether there are other displays now than at the last look. Only asks
    /// for what matters: nothing while there is no headset with a display.
    pub fn displays_have_changed(&self, source: &mut impl Source) -> bool {
        if self.looked_for.is_empty() {
            return false;
        }
        // While Windows doesn't answer there is nothing new to see.
        let windows = source.displays().is_ok_and(|now| self.from_windows.as_ref() != Some(&now));
        windows || self.from_drivers.as_ref().is_some_and(|before| source.driver_displays(false) != *before)
    }

    /// Whether a headset was left out that should be looked for again.
    pub fn is_waiting(&self) -> bool {
        self.waiting
    }

    /// Look at the devices, and at the displays too if that's asked for or there
    /// are other headsets than before. `None` when nothing changed. An error
    /// leaves everything as it was.
    pub fn look(&mut self, source: &mut impl Source, how: How) -> io::Result<Option<HardwareChange>> {
        self.devices = source.devices()?;
        Ok(self.judge(source, how))
    }

    /// Go by these drivers from now on.
    pub fn use_drivers(&mut self, source: &mut impl Source, drivers: Drivers) -> Option<HardwareChange> {
        self.drivers = drivers;
        // What was left out stays left out until it has been looked for again.
        self.judge(source, How { displays: false, patient: self.waiting })
    }

    fn judge(&mut self, source: &mut impl Source, how: How) -> Option<HardwareChange> {
        let units = identify::units(&self.devices, &self.drivers.usable);
        let mut notes = Vec::new();
        let panels = self.panels(&units, source, how.displays, &mut notes);
        let keys = self.keys(&units);
        let mut found: Vec<Found> = (units.into_iter().zip(keys).zip(panels)).map(|((unit, key), (panel, display))| Found { unit, key, panel, display }).collect();
        let all = found.len();
        if how.patient {
            found.retain(|new| self.known.iter().any(|known| known.key == new.key) || !self.is_incomplete(new));
        }
        self.waiting = found.len() < all;
        self.known = found.iter().map(|found| self.remember(found)).collect();
        self.note_problems(&found, &mut notes);

        let mut items: Vec<HardwareItem> = found.into_iter().map(|found| self.item(found)).collect();
        items.sort_by(|a, b| (order(a.kind), &a.name, &a.key).cmp(&(order(b.kind), &b.name, &b.key)));

        for note in notes.iter().filter(|note| !self.notes.contains(note)) {
            tracing::warn!("{note}");
        }
        self.notes = notes;
        self.publish(items)
    }

    fn item(&self, Found { unit, key, panel, display }: Found) -> HardwareItem {
        let usb = unit.usb(&self.devices);
        let known_driver = unit.product.and_then(|product| product.driver);
        HardwareItem {
            key,
            kind: unit.kind,
            serial: unit.serial(&self.devices).map(str::to_owned),
            driver: self.drivers.choose(&usb, known_driver),
            blocked: self.blocked(&unit),
            usb,
            panel,
            display,
            name: unit.name,
            vendor: unit.vendor,
        }
    }

    /// What keeps the driver from a product, and what to do about it. Only goes
    /// by the devices that the driver can't do without, so far as they are known;
    /// the others are in the log.
    fn blocked(&self, unit: &Unit) -> Option<String> {
        let needed = unit.product.and_then(|product| product.needs);
        let mut telling = unit.members.iter().enumerate().filter(|&(place, &i)| place == 0 || Some(self.devices[i].id) == needed);
        telling.find_map(|(_, &i)| words::blocked(&unit.name, &self.devices[i]))
    }

    /// Whether a headset lacks something that can still arrive: its display,
    /// the part that its driver can't do without, or the right to use it, which
    /// Linux gives a moment after the device is there.
    fn is_incomplete(&self, found: &Found) -> bool {
        let lacks = |part: UsbId| !found.unit.members.iter().any(|&i| self.devices[i].id == part);
        let lacks_part = found.unit.product.and_then(|product| product.needs).is_some_and(lacks);
        found.panel == PanelState::Missing || lacks_part || self.blocked(&found.unit).is_some()
    }

    /// The state of every product's display.
    fn panels(&mut self, units: &[Unit], source: &mut impl Source, again: bool, notes: &mut Vec<String>) -> Vec<(PanelState, Option<EdidId>)> {
        let mut states = vec![(PanelState::NotNeeded, None); units.len()];
        let headsets: Vec<usize> = (0..units.len()).filter(|&i| has_display(&units[i])).collect();
        let wishes: Vec<Wish> = headsets.iter().map(|&i| self.wish(&units[i])).collect();
        let looked_for: Vec<String> = headsets.iter().map(|&i| self.devices[units[i].members[0]].instance.clone()).collect();

        if headsets.is_empty() {
            (self.displays, self.from_windows, self.from_drivers) = (Vec::new(), None, None);
        } else if again || looked_for != self.looked_for {
            match source.displays() {
                Ok(visible) => {
                    let all_found = !panel::assign(&wishes, &visible).found.contains(&None);
                    self.from_drivers = (!all_found).then(|| source.driver_displays(true));
                    let hidden = panel::hidden(self.from_drivers.as_deref().unwrap_or_default(), &visible);
                    self.displays = [visible.clone(), hidden].concat();
                    self.from_windows = Some(visible);
                }
                Err(error) => {
                    // What was known still counts. Taking this for an empty list would make
                    // every display look as if the graphics driver hid it. As soon as Windows
                    // answers again, whatever it says is a change and leads to a look.
                    (self.from_windows, self.from_drivers) = (None, None);
                    notes.push(format!("{SYSTEM} can't list the displays: {error}"));
                }
            }
        }
        self.looked_for = looked_for;

        let assignment = panel::assign(&wishes, &self.displays);
        notes.extend(assignment.doubts);
        for (&unit, found) in headsets.iter().zip(assignment.found) {
            states[unit] = match found.map(|display| &self.displays[display]) {
                Some(display) => {
                    match &display.reach {
                        Reach::Off => notes.push(format!("the display of the {} is connected, but {SYSTEM} doesn't use it", units[unit].name)),
                        Reach::Copy { monitor } => notes.push(format!("the display of the {} only repeats {monitor}", units[unit].name)),
                        _ => {}
                    }
                    (display.state(), display.id)
                }
                None => (PanelState::Missing, None),
            };
        }
        states
    }

    fn wish<'a>(&self, unit: &'a Unit) -> Wish<'a> {
        // A container id that other units may have too says nothing.
        let telling = unit.product.is_none_or(|product| product.container);
        let containers = unit.members.iter().filter(|_| telling).filter_map(|&i| self.devices[i].container).collect();
        Wish { name: &unit.name, product: unit.product, containers }
    }

    /// The key of every product. One with a device that was there before keeps
    /// its key: a headset can arrive in pieces, and the piece that has the
    /// best serial number may come last.
    fn keys(&self, units: &[Unit]) -> Vec<String> {
        let mut keys: Vec<Option<String>> = vec![None; units.len()];
        let is_taken = |keys: &[Option<String>], key: &str| keys.iter().flatten().any(|taken| taken == key);
        for (i, unit) in units.iter().enumerate() {
            let before = self.known.iter().find(|known| {
                let same = unit.members.iter().any(|&member| known.devices.contains(&self.devices[member].instance));
                same && known.slug == unit.slug && !is_taken(&keys, &known.key)
            });
            keys[i] = before.map(|known| known.key.clone());
        }
        // Newcomers come second, so that none takes the key of something that was there before.
        for (i, unit) in units.iter().enumerate() {
            if keys[i].is_none() {
                let mut key = unit.key(&self.devices);
                // Windows tells devices with the same numbers and serial apart, but two
                // kinds of receiver could still share a serial number.
                while is_taken(&keys, &key) {
                    key.push('+');
                }
                keys[i] = Some(key);
            }
        }
        keys.into_iter().flatten().collect()
    }

    fn remember(&self, Found { unit, key, .. }: &Found) -> Known {
        let instances = unit.members.iter().map(|&i| &self.devices[i].instance);
        let devices = instances.filter(|instance| ids::serial(instance).is_some()).cloned().collect();
        Known { key: key.clone(), slug: unit.slug.clone(), devices }
    }

    fn note_problems(&self, found: &[Found], notes: &mut Vec<String>) {
        for Found { unit, .. } in found {
            for device in unit.members.iter().map(|&i| &self.devices[i]) {
                let what = format!("{} in the {}", device.id, unit.name);
                notes.extend(device.problem.as_ref().map(|problem| match problem {
                    Problem::Code(code) => format!("Windows has a problem with {what}: code {code} in the Device Manager"),
                    Problem::Closed(node) => format!("this user may not use {what}: {node} is closed to them"),
                    Problem::NoNode(node) => format!("{what} can't be used: {node} isn't there"),
                    Problem::NotAllowed => format!("{what} can't be used: the administrator hasn't allowed it"),
                }));
            }
        }
    }

    fn publish(&mut self, items: Vec<HardwareItem>) -> Option<HardwareChange> {
        let first = self.report.generation == 0;
        if !first && items == self.report.items {
            return None;
        }
        let report = HardwareReport { items, generation: self.report.generation + 1 };
        let before = std::mem::replace(&mut self.report, report.clone());
        let missing_in = |items: &[HardwareItem], item: &HardwareItem| !items.iter().any(|other| other.key == item.key);
        Some(HardwareChange {
            appeared: report.items.iter().filter(|item| missing_in(&before.items, item)).cloned().collect(),
            vanished: before.items.into_iter().filter(|item| missing_in(&report.items, item)).collect(),
            report,
        })
    }
}

/// Whether there is a display to look for.
fn has_display(unit: &Unit) -> bool {
    unit.kind == HardwareKind::Headset && unit.product.is_none_or(|product| product.picture != Picture::NoDisplay)
}

/// The order in which kinds of hardware are listed.
fn order(kind: HardwareKind) -> u8 {
    match kind {
        HardwareKind::Headset => 0,
        HardwareKind::Controller => 1,
        HardwareKind::Tracker => 2,
        HardwareKind::Receiver => 3,
        HardwareKind::Other => 4,
    }
}

#[cfg(test)]
mod tests;
