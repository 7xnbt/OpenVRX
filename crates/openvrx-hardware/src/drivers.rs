//! Which installed driver runs which device.
//!
//! A SteamVR driver lists the devices it's for in its manifest, as
//! `hmd_presence` and `other_presence`, by vendor and product number:
//! `28DE.2000`, or `2833.*` for everything of one vendor. `*.*` only means
//! "ask me always" and says nothing about a device.

use std::path::PathBuf;

use openvrx_core::hardware::{DriverMatch, UsbId};

use crate::words;

/// A driver that is installed, from its `driver.vrdrivermanifest`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KnownDriver {
    /// Its name, e.g. `lighthouse`.
    pub name: String,
    /// Its folder, the one with the manifest in it.
    pub path: PathBuf,
    /// The headsets it's for: `hmd_presence`.
    pub hmd_presence: Vec<String>,
    /// Other devices it's for: `other_presence`.
    pub other_presence: Vec<String>,
}

/// Where a driver's library is in its folder, and how the file's name ends.
pub(crate) const LIBRARY: (&str, &str) = if cfg!(windows) { ("win64", "dll") } else { ("linux64", "so") };

impl KnownDriver {
    /// Whether there is something to load.
    fn has_library(&self) -> bool {
        let (folder, ending) = LIBRARY;
        self.path.join("bin").join(folder).join(format!("driver_{}.{ending}", self.name)).is_file()
    }
}

/// What is installed.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Drivers {
    /// The drivers that can be loaded.
    pub usable: Vec<KnownDriver>,
    /// The names of those whose library is gone. A program that is removed or
    /// damaged can leave its driver registered like that.
    pub broken: Vec<String>,
}

impl Drivers {
    /// Sort out what can't be used, and say so in the log.
    pub fn new(installed: Vec<KnownDriver>) -> Self {
        let mut drivers = Self::default();
        for driver in installed {
            let mut patterns = driver.hmd_presence.iter().chain(&driver.other_presence);
            if driver.has_library() {
                for pattern in patterns.filter(|pattern| read(pattern).is_none()) {
                    tracing::warn!(driver = %driver.name, pattern, "can't read which device this is for");
                }
                drivers.usable.push(driver);
            } else if patterns.next().is_some() {
                let path = driver.path.display();
                tracing::info!(driver = %driver.name, %path, "is registered, but its library isn't there: counts as missing");
                drivers.broken.push(driver.name);
            }
            // Without a pattern it's one of SteamVR's folders with nothing but pictures and
            // models in it. They are never drivers, so there is nothing to wonder about.
        }
        drivers
    }

    /// The driver for a product made of these devices, the most telling first.
    /// `known` is the driver that is known to run it.
    pub fn choose(&self, devices: &[UsbId], known: Option<&str>) -> DriverMatch {
        let claimed = |wanted: Fit| {
            let suits = |driver: &KnownDriver, id| fit(&driver.hmd_presence, id).max(fit(&driver.other_presence, id)) == Some(wanted);
            devices.iter().find_map(|&id| self.usable.iter().find(|driver| suits(driver, id)))
        };
        // Some drivers only say `*.*`, so the one that is known to run the product
        // is also looked for by name, before one that takes everything of a maker.
        let is = |name: &str| known.is_some_and(|known| known.eq_ignore_ascii_case(name));
        let by_name = || self.usable.iter().find(|driver| is(&driver.name));
        if let Some(driver) = claimed(Fit::Exact).or_else(by_name).or_else(|| claimed(Fit::Vendor)) {
            return DriverMatch::Installed { name: driver.name.clone(), path: driver.path.display().to_string() };
        }
        let Some(name) = known else { return DriverMatch::Unknown };
        let get = if self.broken.iter().any(|broken| is(broken)) { words::repair(name) } else { words::get(name).to_owned() };
        DriverMatch::Missing { name: name.to_owned(), get }
    }
}

/// How well a device fits a pattern.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Fit {
    /// The pattern is for everything of this vendor.
    Vendor,
    /// The pattern is for this device.
    Exact,
}

/// The numbers in a pattern. `None` stands for `*`.
fn read(pattern: &str) -> Option<(Option<u16>, Option<u16>)> {
    let number = |text: &str| if text == "*" { Some(None) } else { u16::from_str_radix(text, 16).ok().map(Some) };
    let (vid, pid) = pattern.trim().split_once('.')?;
    Some((number(vid)?, number(pid)?))
}

/// How well a device fits the best of some patterns.
pub(crate) fn fit(patterns: &[String], id: UsbId) -> Option<Fit> {
    let one = |pattern: &String| match read(pattern)? {
        (Some(vid), Some(pid)) if vid == id.vid && pid == id.pid => Some(Fit::Exact),
        (Some(vid), None) if vid == id.vid => Some(Fit::Vendor),
        _ => None,
    };
    patterns.iter().filter_map(one).max()
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A driver that exists only on paper.
    pub fn driver(name: &str, hmd_presence: &[&str]) -> KnownDriver {
        KnownDriver {
            name: name.into(),
            path: PathBuf::from("drivers").join(name),
            hmd_presence: hmd_presence.iter().map(ToString::to_string).collect(),
            other_presence: Vec::new(),
        }
    }

    /// What is chosen among drivers that can all be loaded.
    fn choose(devices: &[UsbId], known: Option<&str>, usable: &[KnownDriver]) -> DriverMatch {
        Drivers { usable: usable.to_vec(), broken: Vec::new() }.choose(devices, known)
    }

    fn name(found: &DriverMatch) -> &str {
        match found {
            DriverMatch::Installed { name, .. } => name,
            DriverMatch::Missing { .. } => "missing",
            DriverMatch::Unknown => "unknown",
        }
    }

    const VIVE: UsbId = UsbId { vid: 0x28de, pid: 0x2000 };
    const QUEST: UsbId = UsbId { vid: 0x2833, pid: 0x5013 };
    const VR2: UsbId = UsbId { vid: 0x054c, pid: 0x0cde };

    #[test]
    fn patterns_are_numbers_or_stars() {
        let fits = |pattern: &str, id| fit(&[pattern.to_owned()], id);
        assert_eq!(fits("28DE.2000", VIVE), Some(Fit::Exact));
        assert_eq!(fits("28de.2000", VIVE), Some(Fit::Exact));
        assert_eq!(fits("28DE.2101", VIVE), None);
        assert_eq!(fits("2833.*", QUEST), Some(Fit::Vendor));
        assert_eq!(fits("2833.*", VIVE), None);
        assert_eq!(fits("*.*", VIVE), None, "that says nothing about the device");
        for odd in ["", ".", "28DE", "28DE.", "28DE.20*", "28DE.2000.1", "VID_28DE", "28DE20001.*"] {
            assert_eq!(fits(odd, VIVE), None, "{odd}");
            assert!(read(odd).is_none(), "{odd}");
        }
    }

    #[test]
    fn a_driver_for_the_device_beats_one_for_the_vendor() {
        let drivers = [driver("everything_by_valve", &["28DE.*"]), driver("lighthouse", &["28DE.2000", "28DE.2101"])];
        assert_eq!(name(&choose(&[VIVE], None, &drivers)), "lighthouse");
        assert_eq!(name(&choose(&[VIVE], Some("lighthouse"), &drivers[..1])), "everything_by_valve");
    }

    #[test]
    fn among_equals_the_first_installed_driver_is_taken() {
        let drivers = [driver("one", &["28DE.2000"]), driver("two", &["28DE.2000"])];
        assert_eq!(name(&choose(&[VIVE], None, &drivers)), "one");
    }

    #[test]
    fn the_device_that_identifies_the_product_decides() {
        let radio = UsbId { vid: 0x28de, pid: 0x2101 };
        let drivers = [driver("only_for_trackers", &["28DE.2101"]), driver("lighthouse", &["28DE.2000"])];
        assert_eq!(name(&choose(&[VIVE, radio], Some("lighthouse"), &drivers)), "lighthouse");
    }

    #[test]
    fn a_driver_that_claims_everything_is_found_by_its_name() {
        let drivers = [driver("null", &["*.*"]), driver("playstation_vr2", &["*.*"])];
        assert_eq!(name(&choose(&[VR2], Some("playstation_vr2"), &drivers)), "playstation_vr2");
        assert_eq!(name(&choose(&[VIVE], None, &drivers)), "unknown");
    }

    #[test]
    fn a_missing_driver_comes_with_a_way_to_get_it() {
        let DriverMatch::Missing { name, get } = choose(&[VR2], Some("playstation_vr2"), &[]) else { panic!("not missing") };
        assert_eq!(name, "playstation_vr2");
        assert!(get.contains(if cfg!(windows) { "Steam" } else { "Linux" }), "{get}");
    }

    #[test]
    fn devices_that_are_not_headsets_count_too() {
        let gloves = UsbId { vid: 0x1234, pid: 0x0001 };
        let mut only = driver("gloves", &[]);
        only.other_presence = vec!["1234.0001".into()];
        assert_eq!(name(&choose(&[gloves], None, &[only])), "gloves");
    }

    #[test]
    fn a_driver_without_its_library_is_broken() {
        let folder = std::env::temp_dir().join(format!("openvrx-hardware-{}-library", std::process::id()));
        let library = folder.join("bin").join(LIBRARY.0);
        std::fs::create_dir_all(&library).unwrap();
        let mut left_over = driver("left_over", &["2833.*"]);
        left_over.path = folder.clone();
        assert_eq!(Drivers::new(vec![left_over.clone()]), Drivers { usable: vec![], broken: vec!["left_over".into()] });
        std::fs::write(library.join(format!("driver_left_over.{}", LIBRARY.1)), b"").unwrap();
        assert_eq!(Drivers::new(vec![left_over.clone()]), Drivers { usable: vec![left_over], broken: vec![] });
        std::fs::remove_dir_all(&folder).unwrap();
        assert_eq!(Drivers::new(vec![driver("only_pictures", &[])]), Drivers::default(), "that was never a driver");
    }

    #[test]
    fn a_broken_driver_has_to_be_installed_again() {
        let drivers = Drivers { usable: vec![driver("null", &["*.*"])], broken: vec!["pico".into()] };
        let pico = UsbId { vid: 0x2d40, pid: 0x00b7 };
        let DriverMatch::Missing { name, get } = drivers.choose(&[pico], Some("pico")) else { panic!("not missing") };
        assert_eq!(name, "pico");
        #[cfg(windows)]
        assert!(get.contains("PICO Connect") && get.contains("again"), "{get}");
        #[cfg(not(windows))]
        assert!(get.contains("only made for Windows"), "{get}");
    }
}
