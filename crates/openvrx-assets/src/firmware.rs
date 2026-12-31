//! Firmware updates the way SteamVR's "Update device" does them, with the
//! updater and firmware files of the user's SteamVR.  Nothing of it is part
//! of OpenVRX.
//!
//! SteamVR's drivers come with firmware manifests
//! (`drivers/<driver>/resources/firmware/manifest.vrfirmware`): for each
//! hardware revision of a device (`Prop_HardwareRevision_Uint64`, as
//! `"0x84020006"`), the newest version of each of its parts, the file it is
//! in, and the arguments of SteamVR's updater for it, for example
//!
//! ```text
//! "VRCVersion" : "1541806442",
//! "VRCBin"     : "tools/lighthouse/firmware/watchman_v3/watchmanv3_app_….fw",
//! "VRCArgs"    : "--target=application",
//! ```
//!
//! SteamVR's firmware window compares that with the version the device
//! reports and, for an older one, runs
//! `tools\lighthouse\bin\win32\lighthouse_watchman_update.exe -s <serial>
//! <args> <file>`, as its log (`Steam\logs\firmware_update.txt`) shows for a
//! Vive Tracker 2.0.  [`plan`] does the same.
//!
//! Devices whose manifest entry has no arguments, or short ones such as
//! `-Mw3` (the first Vive wands, trackers 1.0 and headsets, early Index
//! controllers), are updated by SteamVR with other options of the updater
//! and bootloader steps that are not known here; OpenVRX says so instead of
//! guessing.  The parts compared are those devices report a version of
//! ([`Part`]); the Index headset's camera and the dongles are left to SteamVR.

use std::path::{Path, PathBuf};

use crate::json;

/// SteamVR's updater, below SteamVR's folder.
#[cfg(windows)]
pub const UPDATER: &str = r"tools\lighthouse\bin\win32\lighthouse_watchman_update.exe";
/// SteamVR's updater, below SteamVR's folder.
#[cfg(not(windows))]
pub const UPDATER: &str = "tools/lighthouse/bin/linux64/lighthouse_watchman_update";

/// A part of a device that has firmware of its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Part {
    /// The main program of a headset's tracking board.
    Watchman,
    /// The FPGA of the tracking board.
    WatchmanFpga,
    /// The radio.
    Radio,
    /// The main program of a controller or tracker.
    Vrc,
}

impl Part {
    /// In the order SteamVR's firmware window lists its kinds of update.
    pub const ALL: [Part; 4] = [Part::Watchman, Part::WatchmanFpga, Part::Radio, Part::Vrc];

    /// How the manifest names it.
    pub fn key(self) -> &'static str {
        match self {
            Part::Watchman => "Watchman",
            Part::WatchmanFpga => "WatchmanFPGA",
            Part::Radio => "Radio",
            Part::Vrc => "VRC",
        }
    }

    /// In words for the user.
    pub fn label(self) -> &'static str {
        match self {
            Part::Watchman => "Tracking board",
            Part::WatchmanFpga => "Tracking board FPGA",
            Part::Radio => "Radio",
            Part::Vrc => "Main firmware",
        }
    }

    /// The property the device reports this part's version in
    /// (`Prop_FirmwareVersion_Uint64`, `Prop_FPGAVersion_Uint64`,
    /// `Prop_RadioVersion_Uint64`, `Prop_VRCVersion_Uint64`).
    pub fn property(self) -> u32 {
        match self {
            Part::Watchman => 1018,
            Part::WatchmanFpga => 1019,
            Part::Radio => 1021,
            Part::Vrc => 1020,
        }
    }
}

/// What a device says about its firmware, from its properties.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DeviceFirmware {
    /// Its serial number.
    pub serial: String,
    /// `Prop_Firmware_ProgrammingTarget_String`, which SteamVR passes to the
    /// updater when there is one.
    pub programming_target: Option<String>,
    /// `Prop_HardwareRevision_Uint64`.
    pub hardware_revision: Option<u64>,
    /// The versions it reports, by part.
    pub versions: Vec<(Part, u64)>,
}

impl DeviceFirmware {
    fn version(&self, part: Part) -> Option<u64> {
        self.versions.iter().find(|(p, _)| *p == part).map(|(_, v)| *v)
    }
}

/// One run of the updater.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Step {
    pub part: Part,
    /// The version the device has.
    pub existing: u64,
    /// The version the manifest has.
    pub required: u64,
    /// The program, and what it is given.
    pub program: PathBuf,
    pub arguments: Vec<String>,
}

impl Step {
    /// The whole command, as SteamVR's log writes it.
    pub fn command_line(&self) -> String {
        std::iter::once(self.program.display().to_string()).chain(self.arguments.iter().cloned()).collect::<Vec<_>>().join(" ")
    }
}

/// What can be done for a device.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Plan {
    /// The manifest's name for the device.
    pub name: Option<String>,
    /// The updates it needs, in order.  Empty when it is up to date or can't
    /// be updated here.
    pub steps: Vec<Step>,
    /// Why some or all of it can't be done here.
    pub problem: Option<String>,
    /// The manifest says this device is updated by hand, and where it says
    /// how.
    pub manual_url: Option<String>,
}

/// SteamVR's firmware manifests, read from a SteamVR folder.
#[derive(Debug, Clone, Default)]
pub struct Manifests {
    root: PathBuf,
    /// Each manifest with the driver it came with.
    entries: Vec<(String, serde_json::Value)>,
    /// What couldn't be read.
    pub problems: Vec<String>,
}

impl Manifests {
    /// Read the manifests of every driver below `root`, a SteamVR folder.
    pub fn read(root: &Path) -> Self {
        let mut manifests = Self { root: root.to_path_buf(), ..Self::default() };
        let Ok(drivers) = std::fs::read_dir(root.join("drivers")) else {
            manifests.problems.push(format!("{} has no drivers", root.display()));
            return manifests;
        };
        let mut drivers: Vec<_> = drivers.flatten().map(|entry| entry.file_name().to_string_lossy().into_owned()).collect();
        drivers.sort();
        for driver in drivers {
            let file = root.join("drivers").join(&driver).join("resources").join("firmware").join("manifest.vrfirmware");
            if !file.is_file() {
                continue;
            }
            match json::read(&file) {
                Ok(value) => manifests.entries.push((driver, value)),
                Err(error) => manifests.problems.push(format!("{}: {error}", file.display())),
            }
        }
        manifests
    }

    /// From texts, for tests: driver name and manifest.
    pub fn from_texts(root: &Path, texts: &[(&str, &str)]) -> Self {
        let mut manifests = Self { root: root.to_path_buf(), ..Self::default() };
        for (driver, text) in texts {
            match serde_json::from_str(&json::clean(text)) {
                Ok(value) => manifests.entries.push(((*driver).to_owned(), value)),
                Err(error) => manifests.problems.push(format!("{driver}: {error}")),
            }
        }
        manifests
    }

    /// The entry for a hardware revision, following aliases, with the
    /// driver whose manifest has it.
    fn entry(&self, revision: u64) -> Option<(&str, &serde_json::Map<String, serde_json::Value>)> {
        let mut wanted = revision;
        // Aliases lead to other entries; a circle has to end.
        for _ in 0..8 {
            let found = self.entries.iter().find_map(|(driver, manifest)| {
                let object = manifest.as_object()?;
                object.iter().find(|(key, _)| parse_number(key) == Some(wanted)).and_then(|(_, v)| v.as_object()).map(|entry| (driver.as_str(), entry))
            })?;
            match found.1.get("Alias").and_then(|alias| alias.as_str()).and_then(parse_number) {
                Some(next) => wanted = next,
                None => return Some(found),
            }
        }
        None
    }

    /// A path of the manifest: `{driver}/…` is below that driver's
    /// `resources`, anything else below SteamVR's folder.
    fn resolve(&self, path: &str) -> PathBuf {
        let path = if cfg!(windows) { path.replace('/', "\\") } else { path.replace('\\', "/") };
        if let Some(rest) = path.strip_prefix('{') {
            if let Some((driver, rest)) = rest.split_once('}') {
                return self.root.join("drivers").join(driver).join("resources").join(rest.trim_start_matches(['\\', '/']));
            }
        }
        self.root.join(path)
    }

    /// What a device needs, and how SteamVR's updater does it.
    pub fn plan(&self, device: &DeviceFirmware) -> Plan {
        let Some(revision) = device.hardware_revision.filter(|r| *r != 0) else {
            return Plan { problem: Some("its driver doesn't say which hardware revision it is".into()), ..Plan::default() };
        };
        let Some((_, entry)) = self.entry(revision) else {
            return Plan { problem: Some(format!("SteamVR's firmware lists have nothing for hardware revision 0x{revision:08x}")), ..Plan::default() };
        };
        let text = |key: String| entry.get(&key).and_then(|v| v.as_str()).map(str::to_owned);
        let mut plan = Plan { name: text("Name".into()), ..Plan::default() };
        if entry.get("IsManual").and_then(|v| v.as_bool()) == Some(true) {
            plan.manual_url = text("ManualURL".into());
            plan.problem = Some("SteamVR updates this device by hand only".into());
            return plan;
        }
        let target = device.programming_target.clone().filter(|t| !t.is_empty()).unwrap_or_else(|| device.serial.clone());
        let mut unknown = Vec::new();
        for part in Part::ALL {
            let Some(required) = text(format!("{}Version", part.key())).as_deref().and_then(parse_number) else { continue };
            let Some(existing) = device.version(part) else {
                unknown.push(part.label());
                continue;
            };
            if existing >= required {
                continue;
            }
            // Only `--target=…` is known to be complete: older devices take
            // short options with bootloader steps around them.
            let arguments = text(format!("{}Args", part.key())).filter(|arguments| arguments.trim_start().starts_with("--target="));
            let (Some(file), Some(arguments)) = (text(format!("{}Bin", part.key())), arguments) else {
                plan.problem = Some(format!(
                    "{} needs an update that OpenVRX can't run; SteamVR's firmware window uses other options of its updater for this device",
                    part.label()
                ));
                plan.steps.clear();
                return plan;
            };
            let mut command = vec!["-s".to_owned(), target.clone()];
            command.extend(arguments.split_whitespace().map(str::to_owned));
            command.push(self.resolve(&file).display().to_string());
            plan.steps.push(Step { part, existing, required, program: self.root.join(UPDATER), arguments: command });
        }
        if plan.steps.is_empty() && !unknown.is_empty() {
            plan.problem = Some(format!("its driver doesn't report the version of: {}", unknown.join(", ").to_lowercase()));
        }
        plan
    }

    /// Files a plan needs that aren't there.
    pub fn missing(plan: &Plan) -> Vec<PathBuf> {
        let mut missing = Vec::new();
        for step in &plan.steps {
            if !step.program.is_file() && !missing.contains(&step.program) {
                missing.push(step.program.clone());
            }
            if let Some(file) = step.arguments.last().map(PathBuf::from).filter(|file| !file.is_file()) {
                missing.push(file);
            }
        }
        missing
    }
}

/// A number as manifests write them: decimal, or hexadecimal after `0x`.
pub fn parse_number(text: &str) -> Option<u64> {
    let text = text.trim();
    match text.strip_prefix("0x").or_else(|| text.strip_prefix("0X")) {
        Some(hex) => u64::from_str_radix(hex, 16).ok(),
        None => text.parse().ok(),
    }
}

/// The SteamVR folder to update from: OpenVRX's own copy when it has the
/// updater, else SteamVR's.
pub fn root() -> Option<PathBuf> {
    let has_updater = |root: &PathBuf| root.join(UPDATER).is_file();
    crate::own_steamvr::usable().filter(has_updater).or_else(|| crate::steamvr::real_steamvr_folder(None).filter(has_updater))
}

/// What a line of the updater's output means for the user.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Progress {
    /// It got to a new stage; in words.
    Stage(String),
    /// It says it is done.
    Success,
    /// It says something went wrong.
    Error(String),
}

/// Understand a line the updater printed, from what it prints in SteamVR's
/// log.  `None` for lines that say nothing new.
pub fn understand(line: &str) -> Option<Progress> {
    let line = line.trim().trim_matches('.');
    if line.is_empty() {
        return None;
    }
    if let Some(error) = line.strip_prefix("Error:") {
        return Some(Progress::Error(error.trim().to_owned()));
    }
    if line.starts_with("Successfully updated firmware") {
        return Some(Progress::Success);
    }
    if line.contains("Found0 matching devices") || line.contains("Found 0 matching devices") {
        return Some(Progress::Error("the device wasn't found".into()));
    }
    let stages = [
        ("Searching for devices", "Looking for the device"),
        ("Updating device:", "Found it"),
        ("Starting update", "Starting the update"),
        ("Sending data", "Sending the firmware"),
        ("Sending reset command", "Restarting the device"),
        ("Waiting for firmware to apply update", "Waiting for the device to apply the update"),
    ];
    if let Some((_, words)) = stages.iter().find(|(start, _)| line.contains(start)) {
        return Some(Progress::Stage((*words).to_owned()));
    }
    None
}

/// What an exit code of the updater means.  Only the codes seen in SteamVR's
/// log have words; the others are given as numbers.
pub fn exit_meaning(code: i32) -> String {
    match code {
        0 => "it worked".into(),
        12 => "the device wasn't found; it has to be plugged in by USB".into(),
        22 => "the firmware was sent, but the device didn't come back afterwards".into(),
        other => format!("the updater ended with code {other}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Like the manifests SteamVR comes with, shortened.
    const LIGHTHOUSE: &str = r#"{
        "jsonid" : "vrfirmware",
        "0x84020006" : {
            "Name" : "hTC Tracker 2.0.0",
            "CanIdentify" : true,
            "IsManual": false,
            "RadioArgs" : "--target=nrf52",
            "RadioBin" : "tools/lighthouse/firmware/watchman_v3/radio.fw",
            "RadioVersion" : "1518811657",
            "VRCArgs" : "--target=application",
            "VRCBin" : "tools/lighthouse/firmware/watchman_v3/app.fw",
            "VRCVersion" : "1541806442",
            "WatchmanFPGAArgs" : "--target=ice40",
            "WatchmanFPGABin" : "tools/lighthouse/firmware/watchman_v3/fpga.fw",
            "WatchmanFPGAVersion" : "531",
        },
        "0x84020106" : { "Alias" : "0x84020006" },
        "0x84010004" : {
            "Name" : "hTC Tracker 1.0.0",
            "VRCVersion" : "1498808359",
            "VRCBin": "{htc}/firmware/vr_neo_tracker/tracker.bin",
            "IsManual": false
        },
        "0x11050004" : { "Name" : "Knuckles EV1.3", "VRCVersion" : "9", "VRCBin" : "{indexcontroller}/k.bin", "VRCArgs" : "-Mw3" },
        "0x01020000" : { "Name" : "HMD 2.0.0", "WatchmanVersion" : "1441055390", "IsManual": true, "ManualURL": "https://example.invalid/howto" },
        "version" : "3"
    }"#;
    const INDEX: &str = r#"{ "0x110f0009": { "Name": "Index Controller", "VRCArgs": "--target=application", "VRCBin": "{indexcontroller}/firmware/app.fw", "VRCVersion": "1693638519" } }"#;

    fn manifests() -> Manifests {
        Manifests::from_texts(Path::new(if cfg!(windows) { r"C:\SteamVR" } else { "/SteamVR" }), &[("lighthouse", LIGHTHOUSE), ("indexcontroller", INDEX)])
    }

    fn tracker(versions: Vec<(Part, u64)>) -> DeviceFirmware {
        DeviceFirmware { serial: "LHR-00000001".into(), programming_target: None, hardware_revision: Some(0x8402_0106), versions }
    }

    #[test]
    fn an_old_tracker_gets_the_command_steamvr_runs() {
        let plan = manifests().plan(&tracker(vec![(Part::Vrc, 1_526_689_969), (Part::Radio, 1_518_811_657), (Part::WatchmanFpga, 531)]));
        assert_eq!(plan.name.as_deref(), Some("hTC Tracker 2.0.0"), "followed the alias");
        assert_eq!(plan.problem, None);
        assert_eq!(plan.steps.len(), 1, "radio and FPGA are up to date");
        let step = &plan.steps[0];
        assert_eq!((step.part, step.existing, step.required), (Part::Vrc, 1_526_689_969, 1_541_806_442));
        #[cfg(target_os = "linux")]
        assert_eq!(
            step.command_line(),
            "/SteamVR/tools/lighthouse/bin/linux64/lighthouse_watchman_update -s LHR-00000001 --target=application /SteamVR/tools/lighthouse/firmware/watchman_v3/app.fw"
        );
        #[cfg(windows)]
        assert_eq!(
            step.command_line(),
            r"C:\SteamVR\tools\lighthouse\bin\win32\lighthouse_watchman_update.exe -s LHR-00000001 --target=application C:\SteamVR\tools\lighthouse\firmware\watchman_v3\app.fw"
        );
    }

    #[test]
    fn parts_are_updated_in_steamvrs_order_and_the_programming_target_is_used() {
        let mut device = tracker(vec![(Part::Vrc, 1), (Part::Radio, 1), (Part::WatchmanFpga, 1)]);
        device.programming_target = Some("LHR-PROGRAM".into());
        let plan = manifests().plan(&device);
        let parts: Vec<Part> = plan.steps.iter().map(|s| s.part).collect();
        assert_eq!(parts, vec![Part::WatchmanFpga, Part::Radio, Part::Vrc]);
        assert!(plan.steps.iter().all(|s| s.arguments[..2] == ["-s".to_owned(), "LHR-PROGRAM".to_owned()]));
        assert_eq!(plan.steps[0].arguments[2], "--target=ice40");
    }

    #[test]
    fn driver_folders_in_paths_are_their_resources() {
        let device = DeviceFirmware { serial: "LHR-2".into(), hardware_revision: Some(0x110f_0009), versions: vec![(Part::Vrc, 5)], ..Default::default() };
        let plan = manifests().plan(&device);
        let file = if cfg!(windows) { r"C:\SteamVR\drivers\indexcontroller\resources\firmware\app.fw" } else { "/SteamVR/drivers/indexcontroller/resources/firmware/app.fw" };
        assert_eq!(plan.steps[0].arguments.last().unwrap(), file);
    }

    #[test]
    fn what_is_not_known_is_said_and_not_guessed() {
        let old_tracker = DeviceFirmware { serial: "LHR-3".into(), hardware_revision: Some(0x8401_0004), versions: vec![(Part::Vrc, 5)], ..Default::default() };
        let plan = manifests().plan(&old_tracker);
        assert!(plan.steps.is_empty());
        assert!(plan.problem.unwrap().contains("can't run"));

        let short = DeviceFirmware { serial: "LHR-5".into(), hardware_revision: Some(0x1105_0004), versions: vec![(Part::Vrc, 5)], ..Default::default() };
        let plan = manifests().plan(&short);
        assert!(plan.steps.is_empty(), "short options need bootloader steps that aren't known");
        assert!(plan.problem.unwrap().contains("can't run"));

        let manual = DeviceFirmware { serial: "LHR-4".into(), hardware_revision: Some(0x0102_0000), ..Default::default() };
        let plan = manifests().plan(&manual);
        assert_eq!(plan.manual_url.as_deref(), Some("https://example.invalid/howto"));
        assert!(plan.steps.is_empty());

        let unknown = DeviceFirmware { serial: "X".into(), hardware_revision: Some(0x1234), ..Default::default() };
        assert!(manifests().plan(&unknown).problem.unwrap().contains("0x00001234"));
        assert!(manifests().plan(&DeviceFirmware::default()).problem.is_some());

        let silent = tracker(Vec::new());
        let plan = manifests().plan(&silent);
        assert!(plan.steps.is_empty());
        assert!(plan.problem.unwrap().contains("radio"));
    }

    #[test]
    fn an_up_to_date_device_needs_nothing() {
        let plan = manifests().plan(&tracker(vec![(Part::Vrc, 1_541_806_442), (Part::Radio, 1_518_811_657), (Part::WatchmanFpga, 531)]));
        assert_eq!(plan, Plan { name: Some("hTC Tracker 2.0.0".into()), ..Plan::default() });
    }

    #[test]
    fn missing_files_are_listed() {
        let plan = manifests().plan(&tracker(vec![(Part::Vrc, 1)]));
        let missing = Manifests::missing(&plan);
        assert_eq!(missing.len(), 2, "{missing:?}");
    }

    #[test]
    fn the_updaters_output_from_steamvrs_log_is_understood() {
        let log = "Searching for devices with  SN LHR-1 and any HWID\nFound1 matching device\nSerial: LHR-1, PID: 2300\nUpdating device: 1 of 1\n\
                   Attempting to update WATCHMAN v3 (target: 2) via application\nStarting update...\nSending data...\n..\nSending reset command\n\
                   Successfully updated firmware.\nWaiting for firmware to apply update...\nError: update completed but device did not reconnect";
        let seen: Vec<Progress> = log.lines().filter_map(understand).collect();
        assert_eq!(
            seen,
            vec![
                Progress::Stage("Looking for the device".into()),
                Progress::Stage("Found it".into()),
                Progress::Stage("Starting the update".into()),
                Progress::Stage("Sending the firmware".into()),
                Progress::Stage("Restarting the device".into()),
                Progress::Success,
                Progress::Stage("Waiting for the device to apply the update".into()),
                Progress::Error("update completed but device did not reconnect".into()),
            ]
        );
        assert_eq!(understand("Searching...Searching...Found0 matching devices"), Some(Progress::Error("the device wasn't found".into())));
        assert!(exit_meaning(12).contains("USB"));
        assert_eq!(exit_meaning(5), "the updater ended with code 5");
        assert_eq!(parse_number("0x84020006"), Some(0x8402_0006));
        assert_eq!(parse_number(" 531 "), Some(531));
        assert_eq!(parse_number("x"), None);
    }

    #[test]
    fn steamvrs_own_manifests_are_read_when_steamvr_is_there() {
        // Only on a PC with SteamVR; reads, never runs anything.
        let Some(root) = crate::steamvr::real_steamvr_folder(None) else { return };
        let manifests = Manifests::read(&root);
        assert!(manifests.problems.is_empty(), "{:?}", manifests.problems);
        let device = DeviceFirmware { serial: "LHR-TEST".into(), hardware_revision: Some(0x8402_0006), versions: vec![(Part::Vrc, 1)], ..Default::default() };
        let plan = manifests.plan(&device);
        if manifests.entry(0x8402_0006).is_some() {
            assert_eq!(plan.steps.len(), 1, "{plan:?}");
            assert!(plan.steps[0].arguments.contains(&"--target=application".to_owned()));
        }
    }
}
