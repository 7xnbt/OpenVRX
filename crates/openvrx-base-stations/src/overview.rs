//! The base stations as the settings list them: each one once, whether it
//! was heard over Bluetooth, is seen by the headset, or both.
//!
//! The headset's driver calls a base station by its serial (`LHB-12345678`).
//! A base station 2.0 advertises the same name over Bluetooth; a base station
//! 1.0 advertises `HTC BS …` ending in the last four digits of that serial.

use crate::protocol::{Model, StationId};
use crate::Known;

/// A base station the headset's driver reports.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tracked {
    /// Its serial (`LHB-12345678`).
    pub serial: String,
    /// Its model, in the driver's words (`HTC V2-XD/XE`, `Valve SR Imp`).
    pub model: String,
    /// The headset sees it now.
    pub connected: bool,
}

/// One line of the list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StationView {
    /// The name it advertises, or its serial when it was never heard.
    pub name: String,
    /// 1.0 or 2.0, when known.
    pub model: Option<Model>,
    /// Its model in the headset driver's words, when the driver reports it.
    pub driver_model: Option<String>,
    /// Its Bluetooth address, when it was heard.
    pub address: Option<u64>,
    /// Its serial in the headset's driver, when the driver reports it.
    pub serial: Option<String>,
    /// For base stations 1.0: their ID is known, without which they can't be
    /// told anything.  Always true for 2.0.
    pub id_known: bool,
    /// The headset sees it now.
    pub tracked: bool,
    /// Heard during the last search for base stations.
    pub heard_now: bool,
}

impl StationView {
    /// It can be woken and put to sleep over Bluetooth.
    pub fn can_power(&self) -> bool {
        self.address.is_some() && self.id_known
    }

    /// It has standby, and can be put on another channel and made to blink.
    pub fn is_v2_in_reach(&self) -> bool {
        self.address.is_some() && self.model == Some(Model::V2)
    }
}

/// Whether the driver's `serial` belongs to the base station that advertises
/// `name`.
fn same(name: &str, model: Model, serial: &str) -> bool {
    match model {
        Model::V2 => name.trim().eq_ignore_ascii_case(serial.trim()),
        Model::V1 => StationId::from_serial(serial).is_some_and(|id| id.fits_name(name)),
    }
}

/// Put together what is known: base stations heard over Bluetooth first, in
/// the order they were first heard, then those only the headset sees.
/// `heard_now` has the addresses heard during the last search.
pub fn overview(known: &Known, heard_now: &[u64], tracked: &[Tracked]) -> Vec<StationView> {
    let mut used = vec![false; tracked.len()];
    let mut list = Vec::new();
    for station in &known.stations {
        // A name that fits two of the driver's base stations isn't guessed.
        let fitting: Vec<usize> = (0..tracked.len()).filter(|&i| same(&station.name, station.model, &tracked[i].serial)).collect();
        let found = (fitting.len() == 1).then(|| fitting[0]);
        if let Some(i) = found {
            used[i] = true;
        }
        let tracked = found.map(|i| &tracked[i]);
        list.push(StationView {
            name: station.name.clone(),
            model: Some(station.model),
            driver_model: tracked.map(|t| t.model.clone()).filter(|m| !m.is_empty()),
            address: Some(station.address),
            serial: tracked.map(|t| t.serial.clone()),
            id_known: station.model == Model::V2 || known.id_for(&station.name).is_some(),
            tracked: tracked.is_some_and(|t| t.connected),
            heard_now: heard_now.contains(&station.address),
        });
    }
    for (_, station) in tracked.iter().enumerate().filter(|(i, _)| !used[*i]) {
        list.push(StationView {
            name: station.serial.clone(),
            model: None,
            driver_model: Some(station.model.clone()).filter(|m| !m.is_empty()),
            address: None,
            serial: Some(station.serial.clone()),
            id_known: StationId::from_serial(&station.serial).is_some(),
            tracked: station.connected,
            heard_now: false,
        });
    }
    list
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Station;

    fn tracked(serial: &str, connected: bool) -> Tracked {
        Tracked { serial: serial.into(), model: "HTC V2-XD/XE".into(), connected }
    }

    #[test]
    fn heard_and_seen_base_stations_are_one_line_each() {
        let known = Known {
            stations: vec![
                Station { name: "HTC BS 5678".into(), address: 1, model: Model::V1 },
                Station { name: "LHB-C0FFEE01".into(), address: 2, model: Model::V2 },
                Station { name: "HTC BS 9ABC".into(), address: 3, model: Model::V1 },
            ],
            ids: vec!["12345678".into()],
        };
        let seen = [tracked("LHB-12345678", true), tracked("lhb-c0ffee01", false), tracked("LHB-0000AAAA", true)];
        let list = overview(&known, &[1, 3], &seen);
        assert_eq!(list.len(), 4);

        assert_eq!(list[0].name, "HTC BS 5678");
        assert_eq!(list[0].serial.as_deref(), Some("LHB-12345678"));
        assert!(list[0].tracked && list[0].heard_now && list[0].id_known && list[0].can_power());
        assert!(!list[0].is_v2_in_reach(), "1.0 has no standby, channel or blinking over Bluetooth");

        assert_eq!(list[1].serial.as_deref(), Some("lhb-c0ffee01"));
        assert!(!list[1].tracked && !list[1].heard_now && list[1].is_v2_in_reach() && list[1].can_power());

        assert_eq!(list[2].serial, None);
        assert!(!list[2].id_known && !list[2].can_power(), "its ID was never reported");

        assert_eq!(list[3].name, "LHB-0000AAAA");
        assert_eq!((list[3].address, list[3].model), (None, None));
        assert!(list[3].tracked && !list[3].can_power());
        assert_eq!(list[3].driver_model.as_deref(), Some("HTC V2-XD/XE"));
    }

    #[test]
    fn a_name_that_fits_two_serials_is_not_matched() {
        let known = Known { stations: vec![Station { name: "HTC BS 5678".into(), address: 1, model: Model::V1 }], ids: Vec::new() };
        let seen = [tracked("LHB-11115678", true), tracked("LHB-22225678", true)];
        let list = overview(&known, &[], &seen);
        assert_eq!(list.len(), 3);
        assert_eq!(list[0].serial, None);
        assert_eq!(list[1].name, "LHB-11115678");
        assert_eq!(list[2].name, "LHB-22225678");
    }

    #[test]
    fn nothing_known_is_an_empty_list() {
        assert!(overview(&Known::default(), &[], &[]).is_empty());
    }
}
