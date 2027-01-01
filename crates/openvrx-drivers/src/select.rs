//! Which of the installed drivers run, and in which order they start.
//!
//! The driver of the connected headset runs, the drivers of other connected
//! VR hardware, and those that always want to.  Many more may be installed:
//! for headsets that aren't there, or for streaming programs that nobody can
//! see from outside whether they are in use.  Those run when the user turns
//! them on, with one exception: when no headset is connected, Steam Link's
//! driver (`vrlink`) runs, as it does in SteamVR, so that a headset that
//! streams through Steam Link can connect.  So does the driver whose headset
//! was used last, if it doesn't say what hardware it needs.
//!
//! Only one headset can be used at a time: the first one that a driver
//! offers.  When several are connected, the driver of the one that OpenVRX
//! can show something on starts before those of the others.  Apart from that
//! drivers start in SteamVR's order, which some depend on: one that changes
//! what other drivers say has to be there before them.

use std::cmp::Reverse;
use std::fmt;
use std::path::PathBuf;

use openvrx_core::hardware::{DriverMatch, HardwareItem, HardwareKind, PanelState, UsbId};

use crate::find::{DriverSource, InstalledDriver};
use crate::system;

/// What the choice depends on besides the drivers themselves.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Situation {
    /// Everything that is plugged in: the items of hardware detection's
    /// [`HardwareReport`](openvrx_core::hardware::HardwareReport).
    pub hardware: Vec<HardwareItem>,
    /// Names of drivers the user turned on.
    pub turned_on: Vec<String>,
    /// Names of drivers the user turned off.
    pub turned_off: Vec<String>,
}

/// Why a driver runs or doesn't.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Reason {
    /// Runs: the user turned it on.
    TurnedOn,
    /// Runs: this headset is connected.  When several are, the one whose
    /// driver starts first is used.
    Headset(String),
    /// Runs: this hardware is connected, which isn't a headset.
    Hardware(String),
    /// Runs: it wants to whatever is connected.
    Always,
    /// It has no code.
    ResourceOnly,
    /// The user turned it off.
    TurnedOff,
    /// It crashed while it was starting, twice in a row.
    Crashed,
    /// OpenVRX ended while it was starting, several times in a row, and nobody
    /// knows why.
    NeverStarted,
    /// Its library isn't where it should be.
    LibraryMissing(PathBuf),
    /// SteamVR is using the hardware.
    SteamVrRuns,
    /// It's turned off in SteamVR's settings.
    TurnedOffInSteamVr,
    /// SteamVR blocked it after a crash.
    BlockedBySteamVr,
    /// Its headset is connected, but this other driver runs that one, or
    /// another headset that is used instead.
    OtherDriver(String),
    /// Nothing it's for is connected.
    NothingConnected,
    /// It doesn't say what it's for, or that it's for anything.
    OnRequest,
    /// Runs: no headset is connected, and its headset streams over the
    /// network (Steam Link), so it waits for one to connect.
    Streaming,
    /// Runs: no headset is connected, and its headset was the one used last.
    UsedLast,
}

impl fmt::Display for Reason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TurnedOn => f.write_str("it is turned on"),
            Self::Headset(name) => write!(f, "its headset is connected: {name}"),
            Self::Hardware(name) => write!(f, "its hardware is connected: {name}"),
            Self::Always => f.write_str("it runs with every headset"),
            Self::ResourceOnly => f.write_str("it only has icons and models for other drivers"),
            Self::TurnedOff => f.write_str("it is turned off"),
            Self::Crashed => f.write_str("it crashed twice while starting"),
            Self::NeverStarted => f.write_str("OpenVRX closed several times while it was starting"),
            Self::LibraryMissing(path) => write!(f, "its file {} is missing; the program it belongs to has to be installed again", path.display()),
            Self::SteamVrRuns => f.write_str("SteamVR is running and uses the same hardware; close SteamVR first"),
            Self::TurnedOffInSteamVr => f.write_str("it is turned off in SteamVR's settings"),
            Self::BlockedBySteamVr => f.write_str("SteamVR blocked it after a crash; turn it on to use it anyway"),
            Self::OtherDriver(name) => write!(f, "the driver `{name}` runs the headset"),
            Self::NothingConnected => f.write_str("nothing it is for is connected"),
            Self::OnRequest => f.write_str("it doesn't say what hardware it needs; turn it on to use it"),
            Self::Streaming => f.write_str("no headset is connected, so it waits for a headset that streams through Steam Link"),
            Self::UsedLast => f.write_str("no headset is connected, and its headset was the one used last"),
        }
    }
}

/// Whether a driver runs, and why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DriverChoice {
    /// The driver.
    pub name: String,
    /// Whether it should run.
    pub run: bool,
    /// Why.  Its text is written for the user.
    pub reason: Reason,
}

/// What the host knows about a driver that isn't in its folder.
#[derive(Debug, Clone, Default)]
pub(crate) struct Facts {
    /// `enable` in the settings.
    pub enabled: bool,
    /// The user set `enable` to something else than the default.
    pub enabled_by_user: bool,
    /// `blocked_by_safe_mode` in the settings.
    pub blocked: bool,
    /// `loadPriority` in the settings; higher ones come first.
    pub priority: i32,
    /// Why it isn't started any more after its last starts, if so.
    pub left_out: Option<Reason>,
    /// Its library exists.
    pub library: bool,
    /// It's running here already.
    pub running: bool,
}

/// What counts for all drivers.
#[derive(Debug, Clone, Default)]
pub(crate) struct Rules {
    /// SteamVR is running.
    pub steamvr_runs: bool,
    /// SteamVR's `activateMultipleDrivers`: besides the driver of the headset
    /// that is used, those of others run too, for their controllers.
    pub several: bool,
    /// SteamVR's `forcedDriver`: the driver whose headset is used if it can
    /// be.  Empty when none is preferred.
    pub forced: String,
    /// `LastKnown/ActualHMDDriver`: the driver whose headset was used last.
    /// Empty when that isn't known.
    pub used_last: String,
}

/// Decide about every driver.  Those that run come first, in the order in
/// which they should be started.
///
/// A driver that runs already goes on when SteamVR comes up: whoever has the
/// hardware keeps it.
pub(crate) fn choose(drivers: &[(&InstalledDriver, Facts)], situation: &Situation, rules: &Rules) -> Vec<DriverChoice> {
    let survey = Survey::new(drivers, situation, rules);
    let mut choices: Vec<(u8, DriverChoice)> = Vec::new();
    for (at, candidate) in survey.candidates.iter().enumerate() {
        let reason = match survey.decide(at) {
            Ok(_) if rules.steamvr_runs && !candidate.running && needs_hardware(candidate.driver) => Err(Reason::SteamVrRuns),
            reason => reason,
        };
        // What runs before the driver of the headset, that one, what runs
        // after it, and what doesn't run.
        let group = match survey.first {
            _ if reason.is_err() => 3,
            Some(first) if at == first => 1,
            Some(first) if at > first || !candidate.headsets.is_empty() => 2,
            _ => 0,
        };
        let (run, reason) = match reason {
            Ok(reason) => (true, reason),
            Err(reason) => (false, reason),
        };
        choices.push((group, DriverChoice { name: candidate.driver.name.clone(), run, reason }));
    }
    // Stable, so within a group it stays SteamVR's order.
    choices.sort_by_key(|(group, _)| *group);
    choices.into_iter().map(|(_, choice)| choice).collect()
}

/// A driver, and what is connected for it.
struct Candidate<'a> {
    driver: &'a InstalledDriver,
    /// Why it can't run, whatever is connected.
    refused: Option<Reason>,
    /// The user wants it.
    turned_on: bool,
    /// It's running here already.
    running: bool,
    /// It's the one that `Rules::forced` names.
    forced: bool,
    /// Its headset was used last.
    used_last: bool,
    /// The headsets it's for, by their place in the list of hardware.
    headsets: Vec<usize>,
    /// The first of the other hardware it's for.
    other: Option<&'a HardwareItem>,
}

impl<'a> Candidate<'a> {
    fn new(driver: &'a InstalledDriver, facts: &Facts, situation: &'a Situation, rules: &Rules) -> Self {
        let forced = driver.name.eq_ignore_ascii_case(&rules.forced);
        // Nobody can see whether a driver is needed that doesn't say what
        // it's for, so turning it on in SteamVR's settings or preferring it
        // is as good as turning it on here.  For one that names its hardware,
        // SteamVR's `enable` only allows it: it runs when its hardware is
        // there.  Started without, Meta's driver opens Meta's app, which then
        // looks for a Quest that isn't connected.
        let wanted = !says_what_for(driver) && (facts.enabled_by_user || (forced && facts.enabled));
        let turned_on = listed(&situation.turned_on, driver) || (wanted && !facts.blocked);
        let refused = if driver.manifest.resource_only {
            Some(Reason::ResourceOnly)
        } else if listed(&situation.turned_off, driver) {
            Some(Reason::TurnedOff)
        } else if facts.left_out.is_some() {
            facts.left_out.clone()
        } else if !facts.library {
            Some(Reason::LibraryMissing(driver.library()))
        } else if turned_on {
            None
        } else if !facts.enabled {
            Some(Reason::TurnedOffInSteamVr)
        } else if facts.blocked {
            Some(Reason::BlockedBySteamVr)
        } else {
            None
        };
        let its_own = || situation.hardware.iter().enumerate().filter(|(_, item)| is_for(driver, item));
        Self {
            driver,
            refused,
            turned_on,
            running: facts.running,
            forced,
            used_last: !rules.used_last.is_empty() && driver.name.eq_ignore_ascii_case(&rules.used_last),
            headsets: its_own().filter(|(_, item)| item.kind == HardwareKind::Headset).map(|(place, _)| place).collect(),
            other: its_own().map(|(_, item)| item).find(|item| item.kind != HardwareKind::Headset),
        }
    }
}

/// Everything the decision about a driver depends on.
struct Survey<'a> {
    hardware: &'a [HardwareItem],
    several: bool,
    /// In SteamVR's order.
    candidates: Vec<Candidate<'a>>,
    /// For each piece of hardware that is a headset the place of the
    /// candidate that runs it.
    runners: Vec<Option<usize>>,
    /// The place of the candidate whose headset is used.
    first: Option<usize>,
}

impl<'a> Survey<'a> {
    fn new(drivers: &[(&'a InstalledDriver, Facts)], situation: &'a Situation, rules: &Rules) -> Self {
        let mut order: Vec<&(&'a InstalledDriver, Facts)> = drivers.iter().collect();
        order.sort_by(|(a, of_a), (b, of_b)| steamvrs_place(a, of_a).cmp(&steamvrs_place(b, of_b)));
        let candidates: Vec<_> = order.into_iter().map(|(driver, facts)| Candidate::new(driver, facts, situation, rules)).collect();
        let hardware = &situation.hardware[..];
        let runners: Vec<_> = hardware.iter().enumerate().map(|(place, item)| runner(&candidates, place, item)).collect();
        let first = first_headsets_driver(&candidates, &runners, hardware);
        Self { hardware, several: rules.several, candidates, runners, first }
    }

    /// Why the driver at this place runs, or else why not.
    fn decide(&self, at: usize) -> Result<Reason, Reason> {
        let candidate = &self.candidates[at];
        if let Some(reason) = &candidate.refused {
            return Err(reason.clone());
        }
        if candidate.turned_on {
            return Ok(Reason::TurnedOn);
        }
        let its_headset = candidate.headsets.iter().copied().find(|headset| self.runners[*headset] == Some(at));
        if let Some(headset) = its_headset.filter(|_| self.several || self.first == Some(at)) {
            return Ok(Reason::Headset(self.hardware[headset].name.clone()));
        }
        if let Some(item) = candidate.other {
            return Ok(Reason::Hardware(item.name.clone()));
        }
        if candidate.driver.manifest.always_activate {
            return Ok(Reason::Always);
        }
        // Nobody can see whether a headset that streams is there.  Without
        // any other its driver waits for it, as in SteamVR, which starts
        // every driver that isn't turned off.
        let no_headset = !self.hardware.iter().any(|item| item.kind == HardwareKind::Headset);
        if no_headset && !says_what_for(candidate.driver) {
            if is_steam_link(candidate.driver) {
                return Ok(Reason::Streaming);
            }
            if candidate.used_last {
                return Ok(Reason::UsedLast);
            }
        }
        if let Some(headset) = candidate.headsets.first() {
            let other = if its_headset.is_some() { self.first } else { self.runners[*headset] };
            if let Some(other) = other {
                return Err(Reason::OtherDriver(self.candidates[other].driver.name.clone()));
            }
        }
        Err(if says_what_for(candidate.driver) { Reason::NothingConnected } else { Reason::OnRequest })
    }
}

/// SteamVR starts the drivers first that send others' pictures somewhere
/// else, then goes by priority, then by name.
fn steamvrs_place<'a>(driver: &'a InstalledDriver, facts: &Facts) -> (Reverse<bool>, Reverse<i32>, &'a str) {
    (Reverse(driver.manifest.redirects_display), Reverse(facts.priority), &driver.name)
}

/// The driver that runs a headset: the one the user wants, else the one that
/// hardware detection names, else the first in SteamVR's order.
fn runner(candidates: &[Candidate], place: usize, item: &HardwareItem) -> Option<usize> {
    let able = candidates.iter().enumerate().filter(|(_, candidate)| candidate.refused.is_none() && candidate.headsets.contains(&place));
    let best = able.min_by_key(|(at, candidate)| (!candidate.forced, !candidate.turned_on, !is_named(candidate.driver, item), *at));
    best.map(|(at, _)| at)
}

/// The driver of the headset that is used.
fn first_headsets_driver(candidates: &[Candidate], runners: &[Option<usize>], hardware: &[HardwareItem]) -> Option<usize> {
    let wanted = |it: &Candidate| it.forced && it.refused.is_none() && (it.turned_on || !it.headsets.is_empty());
    candidates.iter().position(wanted).or_else(|| {
        let with_driver = hardware.iter().zip(runners).filter_map(|(item, runner)| Some((reach(&item.panel), (*runner)?)));
        with_driver.min().map(|(_, runner)| runner)
    })
}

/// How far a headset is from showing something, for comparison.
fn reach(panel: &PanelState) -> u8 {
    match panel {
        PanelState::Desktop { .. } | PanelState::Reserved { .. } => 0,
        // It's there, but the graphics driver keeps it to itself.
        PanelState::DirectMode { .. } => 1,
        // A headset that gets its pictures over the network or its own
        // software (a Quest, a PICO).  Its cable alone doesn't say that it's
        // in use: it's often only charging.  A headset whose panel is on the
        // graphics card is, so that one goes first.
        PanelState::NotNeeded => 2,
        PanelState::Missing => 3,
    }
}

/// Whether SteamVR is running.  It loads drivers too, and most hardware can
/// only be used by one program at a time.
pub fn steamvr_runs() -> bool {
    system::program_runs(system::STEAMVR_SERVER).unwrap_or_else(|error| {
        tracing::warn!(%error, "it can't be told whether SteamVR is running; it counts as not running");
        false
    })
}

/// Whether a driver can't run beside SteamVR.  SteamVR loads every driver
/// it knows, and most of them use something only one program can have.  A
/// driver of OpenVRX's own is only in the way when it says that it's for
/// some hardware.
pub(crate) fn needs_hardware(driver: &InstalledDriver) -> bool {
    match driver.source {
        // It only pretends that there is a headset.
        DriverSource::SteamVr if driver.name == "null" => false,
        DriverSource::SteamVr | DriverSource::External => true,
        DriverSource::Own => says_what_for(driver),
    }
}

/// Whether this is SteamVR's driver for headsets that stream through Steam
/// Link.  Its manifest names no hardware: the headsets connect over the
/// network.
fn is_steam_link(driver: &InstalledDriver) -> bool {
    driver.source == DriverSource::SteamVr && driver.name.eq_ignore_ascii_case("vrlink")
}

/// Whether a driver's manifest names the hardware it's for.
fn says_what_for(driver: &InstalledDriver) -> bool {
    driver.manifest.hmd_presence.iter().chain(&driver.manifest.other_presence).any(|pattern| is_specific(pattern))
}

fn listed(names: &[String], driver: &InstalledDriver) -> bool {
    names.iter().any(|name| name.eq_ignore_ascii_case(&driver.name))
}

/// Whether hardware detection says that this driver runs something.  It can
/// tell for some drivers whose manifest only has `*.*`.
fn is_named(driver: &InstalledDriver, item: &HardwareItem) -> bool {
    matches!(&item.driver, DriverMatch::Installed { name, .. } if name.eq_ignore_ascii_case(&driver.name))
}

/// Whether a driver runs something, according to hardware detection or to
/// its own manifest.
fn is_for(driver: &InstalledDriver, item: &HardwareItem) -> bool {
    let mut patterns = driver.manifest.hmd_presence.iter().chain(&driver.manifest.other_presence).filter(|pattern| is_specific(pattern));
    is_named(driver, item) || patterns.any(|pattern| item.usb.iter().any(|id| matches(pattern, *id)))
}

/// Whether a pattern such as `28DE.2000`, `2833.*` or `*.*` fits.
fn matches(pattern: &str, id: UsbId) -> bool {
    let fits = |part: &str, number: u16| part == "*" || u16::from_str_radix(part, 16) == Ok(number);
    pattern.trim().split_once('.').is_some_and(|(vendor, product)| fits(vendor, id.vid) && fits(product, id.pid))
}

/// Whether a pattern at least names a vendor.  `*.*` says nothing.
fn is_specific(pattern: &str) -> bool {
    !pattern.trim().starts_with('*')
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::find::DriverManifest;

    const VIVE: UsbId = UsbId { vid: 0x28DE, pid: 0x2000 };
    const RECEIVER: UsbId = UsbId { vid: 0x28DE, pid: 0x2101 };
    const RIFT: UsbId = UsbId { vid: 0x2833, pid: 0x0031 };
    const VR2: UsbId = UsbId { vid: 0x054C, pid: 0x0CDE };
    const QUEST: UsbId = UsbId { vid: 0x2833, pid: 0x5019 };
    const INDEX: UsbId = UsbId { vid: 0x28DE, pid: 0x2300 };

    fn driver(name: &str, source: DriverSource, always: bool, presence: &[&str]) -> InstalledDriver {
        let manifest = DriverManifest {
            always_activate: always,
            hmd_presence: presence.iter().map(|p| p.to_string()).collect(),
            ..DriverManifest::default()
        };
        InstalledDriver { name: name.into(), root: PathBuf::from(name), manifest, source }
    }

    /// Roughly what is installed on a PC with SteamVR and some extras.
    fn installed() -> Vec<InstalledDriver> {
        let mut htc = driver("htc", DriverSource::SteamVr, false, &[]);
        htc.manifest.resource_only = true;
        vec![
            driver("gamepad", DriverSource::SteamVr, true, &[]),
            htc,
            driver("lighthouse", DriverSource::SteamVr, false, &["28DE.2000", "28DE.2101", "28DE.2300", "C251.*"]),
            driver("null", DriverSource::SteamVr, false, &["*.*"]),
            driver("oculus", DriverSource::SteamVr, false, &["2833.*"]),
            driver("oculus_legacy", DriverSource::SteamVr, false, &["2833.*"]),
            driver("vrlink", DriverSource::SteamVr, false, &[]),
            driver("playstation_vr2", DriverSource::External, false, &["*.*"]),
            driver("Eye Distance", DriverSource::External, true, &[]),
        ]
    }

    const FINE: Facts =
        Facts { enabled: true, enabled_by_user: false, blocked: false, priority: 0, left_out: None, library: true, running: false };

    fn facts(driver: &InstalledDriver) -> Facts {
        let priority = match driver.name.as_str() {
            "Eye Distance" => 1000,
            "gamepad" => -50,
            _ => 0,
        };
        Facts { enabled: driver.name != "null", priority, ..FINE }
    }

    /// A headset that is an ordinary monitor, or a receiver, for which no
    /// driver is known.
    fn item(name: &str, id: UsbId) -> HardwareItem {
        let headset = id != RECEIVER;
        HardwareItem {
            key: name.to_lowercase(),
            name: name.into(),
            vendor: String::new(),
            kind: if headset { HardwareKind::Headset } else { HardwareKind::Receiver },
            serial: None,
            usb: vec![id],
            panel: if headset { PanelState::Reserved { target: 1 } } else { PanelState::NotNeeded },
            display: None,
            driver: DriverMatch::Unknown,
            blocked: None,
        }
    }

    fn named(driver: &str, item: HardwareItem) -> HardwareItem {
        HardwareItem { driver: DriverMatch::Installed { name: driver.into(), path: String::new() }, ..item }
    }

    fn with(hardware: &[HardwareItem]) -> Situation {
        Situation { hardware: hardware.to_vec(), ..Situation::default() }
    }

    fn running(choices: &[DriverChoice]) -> Vec<&str> {
        choices.iter().filter(|c| c.run).map(|c| c.name.as_str()).collect()
    }

    fn reason<'a>(choices: &'a [DriverChoice], name: &str) -> &'a Reason {
        &choices.iter().find(|c| c.name == name).unwrap().reason
    }

    fn decide(situation: &Situation, rules: &Rules) -> Vec<DriverChoice> {
        let drivers = installed();
        let with_facts: Vec<_> = drivers.iter().map(|d| (d, facts(d))).collect();
        let choices = choose(&with_facts, situation, rules);
        assert_eq!(choices.len(), drivers.len(), "every driver gets an answer");
        choices
    }

    fn several() -> Rules {
        Rules { several: true, ..Rules::default() }
    }

    #[test]
    fn patterns_fit_vendor_and_product() {
        assert!(matches("28DE.2000", VIVE) && matches("28de.2000", VIVE) && matches("28DE.*", VIVE) && matches("*.*", VIVE));
        for wrong in ["28DE.2001", "2833.*", "28DE", "", ".", "28DE.", "x.y"] {
            assert!(!matches(wrong, VIVE), "{wrong}");
        }
    }

    #[test]
    fn the_connected_headsets_driver_runs() {
        let choices = decide(&with(&[item("HTC Vive", VIVE)]), &Rules::default());
        assert_eq!(running(&choices), ["Eye Distance", "lighthouse", "gamepad"], "in SteamVR's order");
        assert_eq!(reason(&choices, "lighthouse"), &Reason::Headset("HTC Vive".into()));
        assert_eq!(reason(&choices, "gamepad"), &Reason::Always);
        assert_eq!(reason(&choices, "htc"), &Reason::ResourceOnly);
        assert_eq!(reason(&choices, "null"), &Reason::TurnedOffInSteamVr);
        assert_eq!(reason(&choices, "oculus"), &Reason::NothingConnected);
        assert_eq!(reason(&choices, "vrlink"), &Reason::OnRequest);
        assert_eq!(reason(&choices, "playstation_vr2"), &Reason::OnRequest);
    }

    #[test]
    fn hardware_detection_knows_what_a_driver_doesnt_say() {
        let choices = decide(&with(&[named("PlayStation_VR2", item("PlayStation VR2", VR2))]), &Rules::default());
        assert_eq!(running(&choices), ["Eye Distance", "playstation_vr2", "gamepad"]);
        assert_eq!(reason(&choices, "playstation_vr2"), &Reason::Headset("PlayStation VR2".into()));
    }

    #[test]
    fn one_headset_gets_one_driver() {
        let choices = decide(&with(&[item("Oculus Rift", RIFT)]), &several());
        assert_eq!(running(&choices), ["Eye Distance", "oculus", "gamepad"]);
        assert_eq!(reason(&choices, "oculus_legacy"), &Reason::OtherDriver("oculus".into()));
        let old = with(&[named("oculus_legacy", item("Oculus Rift DK2", RIFT))]);
        let choices = decide(&old, &several());
        assert_eq!(running(&choices), ["Eye Distance", "oculus_legacy", "gamepad"]);
        let wanted = Situation { turned_on: vec!["oculus".into()], ..old.clone() };
        assert_eq!(running(&decide(&wanted, &several())), ["Eye Distance", "oculus", "gamepad"]);
        let without = Situation { turned_off: vec!["oculus_legacy".into()], ..old };
        assert_eq!(running(&decide(&without, &several())), ["Eye Distance", "oculus", "gamepad"], "the next best");
    }

    #[test]
    fn controllers_of_another_make_work_beside_the_headset() {
        let choices = decide(&with(&[item("Oculus Rift", RIFT), item("Receiver", RECEIVER)]), &Rules::default());
        assert_eq!(running(&choices), ["Eye Distance", "lighthouse", "oculus", "gamepad"]);
        assert_eq!(reason(&choices, "lighthouse"), &Reason::Hardware("Receiver".into()));
    }

    #[test]
    fn the_headset_that_can_show_something_is_used() {
        let rift = item("Oculus Rift", RIFT);
        let vive = |panel| HardwareItem { panel, ..item("HTC Vive", VIVE) };
        let nvidia = PanelState::DirectMode { vendor: "NVIDIA".into() };
        // Without a difference it's the first in SteamVR's order.
        let choices = decide(&with(&[rift.clone(), item("HTC Vive", VIVE)]), &Rules::default());
        assert_eq!(running(&choices), ["Eye Distance", "lighthouse", "gamepad"]);
        assert_eq!(reason(&choices, "oculus"), &Reason::OtherDriver("lighthouse".into()));
        for panel in [nvidia.clone(), PanelState::Missing] {
            let choices = decide(&with(&[rift.clone(), vive(panel)]), &Rules::default());
            assert_eq!(running(&choices), ["Eye Distance", "oculus", "gamepad"]);
            assert_eq!(reason(&choices, "lighthouse"), &Reason::OtherDriver("oculus".into()));
        }
        let hidden = HardwareItem { panel: nvidia, ..rift };
        assert_eq!(running(&decide(&with(&[vive(PanelState::Missing), hidden]), &Rules::default()))[1], "oculus");
    }

    #[test]
    fn a_wired_headset_goes_before_one_that_streams() {
        let quest = HardwareItem { panel: PanelState::NotNeeded, ..item("Meta Quest 3S", QUEST) };
        let index = HardwareItem { panel: PanelState::DirectMode { vendor: "NVIDIA".into() }, ..item("Valve Index", INDEX) };
        let choices = decide(&with(&[quest.clone(), index]), &Rules::default());
        assert_eq!(running(&choices), ["Eye Distance", "lighthouse", "gamepad"]);
        assert_eq!(reason(&choices, "oculus"), &Reason::OtherDriver("lighthouse".into()));
        // Alone it's used, and before a wired headset whose panel isn't found.
        assert_eq!(running(&decide(&with(&[quest.clone()]), &Rules::default())), ["Eye Distance", "oculus", "gamepad"]);
        let lost = HardwareItem { panel: PanelState::Missing, ..item("Valve Index", INDEX) };
        assert_eq!(running(&decide(&with(&[lost, quest]), &Rules::default())), ["Eye Distance", "oculus", "gamepad"]);
    }

    #[test]
    fn enabling_in_steamvr_doesnt_start_a_driver_whose_hardware_isnt_there() {
        let index = HardwareItem { panel: PanelState::DirectMode { vendor: "NVIDIA".into() }, ..item("Valve Index", INDEX) };
        let drivers = installed();
        let enabled = |driver: &InstalledDriver| match driver.name.as_str() {
            "oculus" | "vrlink" => Facts { enabled_by_user: true, ..facts(driver) },
            _ => facts(driver),
        };
        let with_facts: Vec<_> = drivers.iter().map(|d| (d, enabled(d))).collect();
        let choices = choose(&with_facts, &with(&[index]), &Rules::default());
        assert_eq!(reason(&choices, "oculus"), &Reason::NothingConnected, "it says what it's for, and that isn't there");
        assert_eq!(reason(&choices, "vrlink"), &Reason::TurnedOn, "nobody can see whether its headset is there");
        assert_eq!(reason(&choices, "lighthouse"), &Reason::Headset("Valve Index".into()), "beside it");
    }

    #[test]
    fn a_second_headsets_driver_starts_later_if_at_all() {
        let vive = HardwareItem { panel: PanelState::Missing, ..item("HTC Vive", VIVE) };
        let both = with(&[vive, item("Oculus Rift", RIFT)]);
        let choices = decide(&both, &several());
        assert_eq!(running(&choices), ["Eye Distance", "oculus", "lighthouse", "gamepad"]);
        assert_eq!(reason(&choices, "lighthouse"), &Reason::Headset("HTC Vive".into()));
        let with_receiver = Situation { hardware: [both.hardware, vec![item("Receiver", RECEIVER)]].concat(), ..Situation::default() };
        let choices = decide(&with_receiver, &Rules::default());
        assert_eq!(running(&choices), ["Eye Distance", "oculus", "lighthouse", "gamepad"]);
        assert_eq!(reason(&choices, "lighthouse"), &Reason::Hardware("Receiver".into()), "its controllers are wanted");
    }

    #[test]
    fn steamvrs_forced_driver_gets_its_headset_used() {
        let forced = |name: &str| Rules { forced: name.into(), ..Rules::default() };
        let both = with(&[item("HTC Vive", VIVE), item("Oculus Rift", RIFT)]);
        assert_eq!(running(&decide(&both, &forced("oculus"))), ["Eye Distance", "oculus", "gamepad"]);
        assert_eq!(running(&decide(&both, &forced("oculus_legacy"))), ["Eye Distance", "oculus_legacy", "gamepad"]);
        assert_eq!(running(&decide(&both, &forced("null"))), ["Eye Distance", "lighthouse", "gamepad"], "that one is turned off");
        let vive = with(&[item("HTC Vive", VIVE)]);
        assert_eq!(running(&decide(&vive, &forced("oculus"))), ["Eye Distance", "lighthouse", "gamepad"], "its headset isn't there");
        let choices = decide(&vive, &forced("vrlink"));
        assert_eq!(running(&choices), ["Eye Distance", "vrlink", "gamepad"], "whether its headset is there can't be seen");
        assert_eq!(reason(&choices, "lighthouse"), &Reason::OtherDriver("vrlink".into()));
        let pretend = Situation { turned_on: vec!["null".into()], ..both };
        let choices = decide(&pretend, &forced("null"));
        assert_eq!(running(&choices), ["Eye Distance", "null", "gamepad"]);
        assert_eq!(reason(&choices, "lighthouse"), &Reason::OtherDriver("null".into()));
    }

    #[test]
    fn steam_link_waits_for_its_headset_when_no_other_is_connected() {
        let choices = decide(&Situation::default(), &Rules::default());
        assert_eq!(running(&choices), ["Eye Distance", "vrlink", "gamepad"]);
        assert_eq!(reason(&choices, "vrlink"), &Reason::Streaming);
        assert_eq!(reason(&choices, "playstation_vr2"), &Reason::OnRequest, "only Steam Link's driver waits");
        // Controllers alone don't make a headset.
        let receiver = with(&[item("Receiver", RECEIVER)]);
        assert_eq!(running(&decide(&receiver, &Rules::default())), ["Eye Distance", "lighthouse", "vrlink", "gamepad"]);
        // With a headset it runs only on request, and not beside SteamVR.
        let vive = with(&[item("HTC Vive", VIVE)]);
        assert_eq!(reason(&decide(&vive, &several()), "vrlink"), &Reason::OnRequest);
        let beside = Rules { steamvr_runs: true, ..Rules::default() };
        assert_eq!(reason(&decide(&Situation::default(), &beside), "vrlink"), &Reason::SteamVrRuns);
        let off = Situation { turned_off: vec!["vrlink".into()], ..Situation::default() };
        assert_eq!(reason(&decide(&off, &Rules::default()), "vrlink"), &Reason::TurnedOff);
    }

    #[test]
    fn the_driver_of_the_headset_used_last_runs_when_no_other_is_connected() {
        let last = |name: &str| Rules { used_last: name.into(), ..Rules::default() };
        let choices = decide(&Situation::default(), &last("PlayStation_VR2"));
        assert_eq!(running(&choices), ["Eye Distance", "playstation_vr2", "vrlink", "gamepad"]);
        assert_eq!(reason(&choices, "playstation_vr2"), &Reason::UsedLast);
        assert_eq!(reason(&choices, "oculus"), &Reason::NothingConnected, "one that says what it's for waits for that");
        let choices = decide(&with(&[item("HTC Vive", VIVE)]), &last("playstation_vr2"));
        assert_eq!(running(&choices), ["Eye Distance", "lighthouse", "gamepad"], "the connected headset is used");
        assert_eq!(running(&decide(&Situation::default(), &last("oculus"))), ["Eye Distance", "vrlink", "gamepad"]);
    }

    #[test]
    fn the_user_decides_in_the_end() {
        let situation = Situation {
            hardware: vec![item("HTC Vive", VIVE)],
            turned_on: vec!["VRLink".into(), "null".into()],
            turned_off: vec!["gamepad".into(), "lighthouse".into(), "eye distance".into()],
        };
        let choices = decide(&situation, &Rules::default());
        assert_eq!(running(&choices), ["null", "vrlink"]);
        assert_eq!(reason(&choices, "lighthouse"), &Reason::TurnedOff);
    }

    #[test]
    fn steamvr_keeps_what_it_uses() {
        let situation = Situation { turned_on: vec!["null".into()], ..with(&[item("HTC Vive", VIVE)]) };
        let beside = Rules { steamvr_runs: true, ..Rules::default() };
        let choices = decide(&situation, &beside);
        assert_eq!(running(&choices), ["null"]);
        assert_eq!(reason(&choices, "lighthouse"), &Reason::SteamVrRuns);
        assert_eq!(reason(&choices, "oculus"), &Reason::NothingConnected, "that one wouldn't run anyway");
        let lighthouse = driver("lighthouse", DriverSource::SteamVr, false, &["28DE.*"]);
        let choices = choose(&[(&lighthouse, Facts { running: true, ..FINE })], &situation, &beside);
        assert_eq!(choices[0].reason, Reason::Headset("HTC Vive".into()), "SteamVR came later and gets nothing");
        let own = driver("mine", DriverSource::Own, true, &[]);
        assert!(choose(&[(&own, FINE)], &situation, &beside)[0].run);
        let own = driver("mine", DriverSource::Own, true, &["1234.*"]);
        assert!(!choose(&[(&own, FINE)], &situation, &beside)[0].run);
    }

    #[test]
    fn settings_crashes_and_missing_files_are_respected() {
        let always = driver("mine", DriverSource::External, true, &[]);
        let decide = |facts: Facts, on: &[&str]| {
            let situation = Situation { turned_on: on.iter().map(|s| s.to_string()).collect(), ..Situation::default() };
            let choice = choose(&[(&always, facts)], &situation, &Rules::default()).remove(0);
            (choice.run, choice.reason)
        };
        assert_eq!(decide(Facts { enabled: false, ..FINE }, &[]), (false, Reason::TurnedOffInSteamVr));
        assert_eq!(decide(Facts { enabled: false, ..FINE }, &["mine"]), (true, Reason::TurnedOn));
        assert_eq!(decide(Facts { blocked: true, ..FINE }, &[]), (false, Reason::BlockedBySteamVr));
        assert_eq!(decide(Facts { blocked: true, ..FINE }, &["mine"]), (true, Reason::TurnedOn));
        assert_eq!(decide(Facts { enabled_by_user: true, ..FINE }, &[]), (true, Reason::TurnedOn));
        assert_eq!(decide(Facts { enabled_by_user: true, blocked: true, ..FINE }, &[]), (false, Reason::BlockedBySteamVr));
        assert_eq!(decide(Facts { left_out: Some(Reason::Crashed), ..FINE }, &["mine"]), (false, Reason::Crashed));
        assert_eq!(decide(Facts { library: false, ..FINE }, &["mine"]), (false, Reason::LibraryMissing(always.library())));
        // What the user turned off isn't offered for another try.
        let off = Situation { turned_off: vec!["mine".into()], ..Situation::default() };
        let left_out = Facts { left_out: Some(Reason::Crashed), ..FINE };
        assert_eq!(choose(&[(&always, left_out)], &off, &Rules::default()).remove(0).reason, Reason::TurnedOff);
    }

    #[test]
    fn drivers_start_in_steamvrs_order() {
        let mut redirecting = driver("wireless", DriverSource::SteamVr, true, &[]);
        redirecting.manifest.redirects_display = true;
        let names = ["b", "c", "a", "B"].map(|name| driver(name, DriverSource::External, true, &[]));
        let mut drivers: Vec<_> = names.iter().map(|d| (d, Facts { priority: if d.name == "c" { 1 } else { 0 }, ..FINE })).collect();
        drivers.push((&redirecting, Facts { priority: -5, ..FINE }));
        // As SteamVR's own log shows: capitals come before small letters.
        assert_eq!(running(&choose(&drivers, &Situation::default(), &Rules::default())), ["wireless", "c", "B", "a", "b"]);
    }
}
