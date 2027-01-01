//! SteamVR's drivers, which run inside OpenVRX, and how OpenVRX stands in
//! for SteamVR: the app's Drivers page and the settings of its Startup page
//! that belong to the runtime.

use egui::Ui;
use openvrx_config::RuntimeConfig;
use openvrx_ipc::protocol::NativeDriverSummary;

use super::{configure, group, note, Rows};
use crate::state::{Action, State};

/// What a driver may do: run when its hardware is there, never, or always.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Choice {
    Auto,
    Off,
    On,
}

impl Choice {
    const ALL: [Choice; 3] = [Choice::Auto, Choice::Off, Choice::On];

    fn of(config: &RuntimeConfig, name: &str) -> Self {
        let drivers = &config.drivers;
        if drivers.disabled.iter().any(|n| n == name) {
            Choice::Off
        } else if drivers.enabled.iter().any(|n| n == name) {
            Choice::On
        } else {
            Choice::Auto
        }
    }

    /// Put a driver on the list that says so, and off the other one.
    fn apply(self, config: &mut RuntimeConfig, name: &str) {
        let drivers = &mut config.drivers;
        drivers.enabled.retain(|n| n != name);
        drivers.disabled.retain(|n| n != name);
        match self {
            Choice::Auto => {}
            Choice::Off => drivers.disabled.push(name.to_owned()),
            Choice::On => drivers.enabled.push(name.to_owned()),
        }
    }
}

/// How the runtime begins the reason for a driver that it doesn't run.
const NOT_RUNNING: &str = "it isn't running";

/// The word for a driver that should run and doesn't.
const FAILED: &str = "Failed";

/// How a driver is doing, in a few words, as the app on the PC says it.
fn condition(driver: &NativeDriverSummary, config: &RuntimeConfig, simulated: bool) -> String {
    let text = driver.error.as_deref().unwrap_or_default();
    // The runtime has a text for every driver it doesn't run, not only for
    // those that failed.
    let about_to_start = text.starts_with(NOT_RUNNING) || text.starts_with("it is waiting");
    let reason = text.strip_prefix(NOT_RUNNING).map_or(text, |rest| rest.trim_start_matches(':').trim_start());
    let word = if driver.loaded {
        "Running"
    } else if !config.drivers.allow_native_drivers || Choice::of(config, &driver.name) == Choice::Off {
        "Off"
    } else if simulated || !driver.selected {
        "Not running"
    } else if !text.is_empty() && !about_to_start {
        FAILED
    } else {
        "Starting"
    };
    if reason.is_empty() || driver.loaded {
        word.to_owned()
    } else {
        format!("{word}: {reason}")
    }
}

pub(super) fn steamvr(ui: &mut Ui, state: &State, act: &mut Vec<Action>) {
    let config = &state.config;
    group(ui, "SteamVR games", |ui, rows| {
        switch!(ui, rows, state, act, "compat-act", "Act as SteamVR", "Games made for SteamVR use OpenVRX", compat.act_as_steamvr);
        // Without the switch above this leaves games without VR.
        let alone = config.compat.keep_steamvr_from_starting && !config.compat.act_as_steamvr;
        let detail = if alone { "Games have no VR unless OpenVRX acts as SteamVR" } else { "" };
        switch!(ui, rows, state, act, "compat-keep", "Keep SteamVR from starting", detail, compat.keep_steamvr_from_starting);
        switch!(ui, rows, state, act, "compat-start", "Games start VR", "", compat.start_runtime_for_programs);
        switch!(ui, rows, state, act, "compat-warn", "Warn when SteamVR is running", "", compat.warn_about_steamvr);
    });
    note(ui, IMPORT);
    group(ui, "SteamVR drivers", |ui, rows| {
        let detail = "Most headsets need them";
        switch!(ui, rows, state, act, "drivers-native", "Use SteamVR's drivers", detail, drivers.allow_native_drivers);
        if config.drivers.allow_native_drivers {
            drivers(ui, rows, state, act);
        }
        rows.fold(ui, "steamvr", "More", "", false, |ui, rows| {
            let options = [None, Some(false), Some(true)];
            let selected = options.iter().position(|o| *o == config.drivers.several);
            let detail = "To mix devices of different makers";
            if let Some(index) = rows.choice(ui, "drivers-several", "Several drivers at once", detail, &["Like SteamVR", "Off", "On"], selected) {
                act.push(configure("drivers-several", options[index], |c, v| c.drivers.several = v));
            }
            switch!(ui, rows, state, act, "drivers-tell", "Warn when a headset's driver is off", "", drivers.tell_when_off);
        });
    });
}

/// Where what somebody has in SteamVR already is taken over.
const IMPORT: &str = "SteamVR's boundary and bindings are imported on the PC, in the OpenVRX app";

/// Each driver the runtime found, and whether it may run.
fn drivers(ui: &mut Ui, rows: &mut Rows, state: &State, act: &mut Vec<Action>) {
    let config = &state.config;
    let Some(info) = &state.runtime else {
        rows.value(ui, "Drivers", "One moment…");
        return;
    };
    if info.native_drivers.is_empty() {
        rows.value(ui, "Drivers", "None were found");
        return;
    }
    let simulated = info.providers.iter().any(|p| p.simulation);
    let mut found: Vec<(&NativeDriverSummary, String)> = info.native_drivers.iter().map(|d| (d, condition(d, config, simulated))).collect();
    found.sort_by_key(|(d, _)| (!d.loaded, d.error.is_none(), !d.selected, d.name.to_lowercase()));
    let failed = |words: &str| words.starts_with(FAILED);
    // What doesn't work is said without anybody having to look for it.
    for (driver, words) in found.iter().filter(|(_, words)| failed(words)) {
        one_driver(ui, rows, driver, words, config, act);
    }
    let running = info.native_drivers.iter().filter(|d| d.loaded).count();
    let now = if simulated { "Simulated hardware".to_owned() } else { format!("{running} running") };
    rows.fold(ui, "drivers", "Each driver", &now, false, |ui, rows| {
        rows.read(ui, "", "Auto runs a driver when its hardware is there", None);
        for (driver, words) in found.iter().filter(|(_, words)| !failed(words)) {
            one_driver(ui, rows, driver, words, config, act);
        }
    });
}

fn one_driver(ui: &mut Ui, rows: &mut Rows, driver: &NativeDriverSummary, words: &str, config: &RuntimeConfig, act: &mut Vec<Action>) {
    let selected = Choice::ALL.iter().position(|c| *c == Choice::of(config, &driver.name));
    let name = format!("driver:{}", driver.name);
    if let Some(index) = rows.choice(ui, &name, &driver.name, words, &["Auto", "Off", "On"], selected) {
        act.push(configure(&name, (Choice::ALL[index], driver.name.clone()), |c, (choice, name)| choice.apply(c, &name)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_driver_is_on_one_list_at_most() {
        let mut config = RuntimeConfig::default();
        Choice::On.apply(&mut config, "lighthouse");
        Choice::On.apply(&mut config, "lighthouse");
        assert_eq!((config.drivers.enabled.len(), config.drivers.disabled.len()), (1, 0));
        assert_eq!(Choice::of(&config, "lighthouse"), Choice::On);
        Choice::Off.apply(&mut config, "lighthouse");
        assert_eq!((config.drivers.enabled.len(), config.drivers.disabled.len()), (0, 1));
        Choice::Auto.apply(&mut config, "lighthouse");
        assert_eq!(Choice::of(&config, "lighthouse"), Choice::Auto);
        assert!(config.drivers.enabled.is_empty() && config.drivers.disabled.is_empty());
    }

    #[test]
    fn drivers_say_how_they_are() {
        let driver = |loaded, selected, error: Option<&str>| NativeDriverSummary {
            name: "lighthouse".into(),
            loaded,
            selected,
            error: error.map(Into::into),
            ..NativeDriverSummary::default()
        };
        let config = RuntimeConfig::default();
        assert_eq!(condition(&driver(true, true, None), &config, false), "Running");
        assert_eq!(condition(&driver(false, true, Some("crashed")), &config, false), "Failed: crashed");
        let waiting = driver(false, true, Some("it isn't running: nothing it is for is connected"));
        assert_eq!(condition(&waiting, &config, false), "Starting: nothing it is for is connected");
        assert_eq!(condition(&driver(false, false, None), &config, true), "Not running");
        let mut off = config.clone();
        Choice::Off.apply(&mut off, "lighthouse");
        assert_eq!(condition(&driver(false, true, None), &off, false), "Off");
    }
}
