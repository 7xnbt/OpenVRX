//! The headset tracker: a lighthouse device that is fixed to a headset which
//! tracks itself.  The drivers' host lines up the rooms by it
//! ([`openvrx_drivers::BridgeStatus`]); here is what programs ask for, and
//! where the calibration is kept: in the settings, section `headset_tracker`.

use std::time::{SystemTime, UNIX_EPOCH};

use openvrx_config::{HeadsetTrackerCalibration, HeadsetTrackerConfig, RuntimeConfig};
use openvrx_drivers::{BridgeCalibration, BridgeSettings, BridgeState};
use openvrx_ipc::tools;
use openvrx_sessions::lock;
use openvrx_core::device::DeviceClass;
use openvrx_tracking::bridge::{Known, Lost, Mounting, Movement, Rigid};

use crate::daemon::Daemon;

/// What a calibration that can't be saved is reported under.
const TOPIC: &str = "headset tracker";

/// The settings as the drivers' host takes them.
pub fn for_host(config: &HeadsetTrackerConfig) -> BridgeSettings {
    let calibration = config.calibration.as_ref().map(|made| BridgeCalibration {
        known: Known {
            mounting: Mounting {
                mount: Rigid::new(glam::DQuat::from_array(made.rotation), glam::DVec3::from_array(made.position)),
                delay: made.delay,
            },
            unsure_mm: made.unsure_mm,
            unsure_degrees: made.unsure_degrees,
        },
        headset_system: made.headset_system.clone(),
        error_mm: made.error_mm,
        error_degrees: made.error_degrees,
    });
    BridgeSettings { enabled: config.enabled, device: config.device.clone(), calibration }
}

/// A calibration as it is kept.
fn to_keep(settings: BridgeSettings, made_at: u64) -> HeadsetTrackerConfig {
    let calibration = settings.calibration.map(|made| HeadsetTrackerCalibration {
        delay: made.known.mounting.delay,
        unsure_mm: made.known.unsure_mm,
        unsure_degrees: made.known.unsure_degrees,
        headset_system: made.headset_system,
        position: made.known.mounting.mount.translation.to_array(),
        rotation: made.known.mounting.mount.rotation.to_array(),
        error_mm: made.error_mm,
        error_degrees: made.error_degrees,
        made_at,
    });
    HeadsetTrackerConfig { enabled: settings.enabled, device: settings.device, calibration }
}

/// Seconds since 1970.
fn today() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs()
}

/// Change the section and nothing else.  It starts from what is in use: the
/// host calibrates by itself, and that may not be saved yet, or couldn't be.
fn change(daemon: &Daemon, edit: impl FnOnce(&mut HeadsetTrackerConfig)) -> Result<(), String> {
    let _nobody_else = lock(&daemon.headset_tracker);
    let saved = daemon.settings.current();
    let mut config = RuntimeConfig::clone(&saved);
    let used = daemon.devices.host.bridge_status().settings;
    if used != for_host(&config.headset_tracker) {
        config.headset_tracker = to_keep(used, today());
    }
    let before = config.headset_tracker.clone();
    edit(&mut config.headset_tracker);
    // The host has the rest from itself.  Given back to it, what it found out
    // meanwhile would be lost.
    let wanted = (config.headset_tracker != before).then(|| for_host(&config.headset_tracker));
    let done = if config == *saved { Ok(()) } else { daemon.apply_settings(config) };
    // Also when it can't be saved: it must always be possible to turn it off.
    if let Some(wanted) = wanted {
        daemon.devices.host.set_bridge(wanted);
    }
    if done.is_ok() {
        daemon.set_problem(TOPIC, None);
    }
    done
}

/// Use settings a program sent.  It read them a while ago, and a calibration
/// may have ended since, so this section stays as it is.
pub fn apply_sent(daemon: &Daemon, mut config: RuntimeConfig) -> Result<(), String> {
    let _nobody_else = lock(&daemon.headset_tracker);
    config.headset_tracker = daemon.settings.current().headset_tracker.clone();
    daemon.apply_settings(config)
}

/// Keep what a calibration found, unless it was turned off or forgotten
/// since: only what is in use now is kept.
pub fn keep(daemon: &Daemon) {
    let kept = change(daemon, |_| {});
    let problem = kept.err().map(|error| format!("The headset tracker's calibration can't be saved and is lost at the next start: {error}"));
    daemon.set_problem(TOPIC, problem);
}

/// Begin a calibration.  That turns it on.
pub fn calibrate(daemon: &Daemon, serial: &str) -> Result<tools::HeadsetTrackerStatus, String> {
    daemon.devices.host.calibrate_bridge(serial).map_err(|refusal| refusal.to_string())?;
    keep(daemon);
    Ok(status(daemon))
}

/// Give up a calibration that runs.
pub fn cancel(daemon: &Daemon) -> tools::HeadsetTrackerStatus {
    daemon.devices.host.cancel_bridge_calibration();
    keep(daemon);
    status(daemon)
}

/// Turn it off and forget the calibration.
pub fn forget(daemon: &Daemon) -> Result<tools::HeadsetTrackerStatus, String> {
    daemon.devices.host.cancel_bridge_calibration();
    change(daemon, |config| {
        config.enabled = false;
        config.calibration = None;
    })?;
    Ok(status(daemon))
}

/// Turn it on or off, with this device if one is named.  What another one was
/// fixed like is no help.
pub fn turn(daemon: &Daemon, on: bool, serial: Option<String>) -> Result<tools::HeadsetTrackerStatus, String> {
    if let Some(refusal) = daemon.devices.host.bridge_refusal().filter(|_| on) {
        return Err(refusal.to_string());
    }
    change(daemon, |config| {
        config.enabled = on;
        if serial.is_some() && serial != config.device {
            (config.device, config.calibration) = (serial, None);
        }
    })?;
    Ok(status(daemon))
}

/// How it goes.
pub fn status(daemon: &Daemon) -> tools::HeadsetTrackerStatus {
    let host = daemon.devices.host.bridge_status();
    // The host doesn't know when; a new one is kept a moment after it ended.
    let kept = &daemon.settings.current().headset_tracker;
    let is_kept = for_host(kept).calibration == host.settings.calibration;
    let made_at = kept.calibration.as_ref().filter(|_| is_kept).map_or_else(today, |made| made.made_at);
    let mut devices: Vec<tools::HeadsetTrackerDevice> = host
        .devices
        .into_iter()
        .map(|device| tools::HeadsetTrackerDevice { serial: device.serial, name: device.name, class: device.class, connected: device.connected })
        .collect();
    // The one that is used may not have been on since the start.  Without it
    // the pages would offer another one in its place.
    if let Some(serial) = host.settings.device.clone().filter(|serial| host.state != BridgeState::NotNeeded && !devices.iter().any(|d| d.serial == *serial)) {
        devices.push(tools::HeadsetTrackerDevice { serial, name: "Tracker".into(), class: DeviceClass::GenericTracker, connected: false });
    }
    // One that was made with another headset is no use to this one.
    let calibration = host.settings.calibration.filter(|_| host.is_for_this_headset);
    tools::HeadsetTrackerStatus {
        state: state(host.state),
        enabled: host.settings.enabled,
        device: host.settings.device,
        devices,
        calibration: calibration.map(|made| tools::HeadsetTrackerCalibration {
            headset_system: made.headset_system,
            error_mm: made.error_mm,
            error_degrees: made.error_degrees,
            made_at,
        }),
        disagreement: host.disagreement.map(|off| tools::HeadsetTrackerDisagreement { mm: off.millimetres, degrees: off.degrees }),
        refusal: daemon.devices.host.bridge_refusal().map(|refusal| refusal.to_string()),
        problem: host.problem,
    }
}

fn state(state: BridgeState) -> tools::HeadsetTrackerState {
    use tools::HeadsetTrackerState as To;
    let part = |lost: Lost| match lost {
        Lost::Headset => tools::TrackedPart::Headset,
        Lost::Device => tools::TrackedPart::Device,
    };
    let movement = |movement: Movement| match movement {
        Movement::Turn => tools::HeadMovement::Turn,
        Movement::LookUpAndDown => tools::HeadMovement::LookUpAndDown,
        Movement::Tilt => tools::HeadMovement::Tilt,
    };
    match state {
        BridgeState::Off => To::Off,
        BridgeState::NeedsDevice => To::NeedsDevice,
        BridgeState::Calibrating { progress, missing, waiting_for } => {
            To::Calibrating { progress, missing: missing.into_iter().map(movement).collect(), waiting_for: waiting_for.map(part) }
        }
        BridgeState::LiningUp { waiting_for } => To::LiningUp { waiting_for: waiting_for.map(part) },
        BridgeState::Working => To::Working,
        BridgeState::Holding { lost } => To::Holding { lost: part(lost) },
        BridgeState::NotNeeded => To::NotNeeded,
        BridgeState::OtherDriver { driver } => To::OtherDriver { driver },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn calibrated() -> BridgeSettings {
        let mount = Rigid::new(glam::DQuat::from_rotation_y(2.9), glam::DVec3::new(0.01, 0.06, 0.12));
        // Milliseconds of this one and back is another number.
        let known = Known { mounting: Mounting { mount, delay: 0.000_049 }, unsure_mm: 1.2, unsure_degrees: 0.2 };
        let made = BridgeCalibration { known, headset_system: "insight".into(), error_mm: 1.7, error_degrees: 0.21 };
        BridgeSettings { enabled: true, device: Some("LHR-00000001".into()), calibration: Some(made) }
    }

    #[test]
    fn what_is_kept_gives_the_host_the_same_calibration_back() {
        let config = RuntimeConfig { headset_tracker: to_keep(calibrated(), 5), ..RuntimeConfig::default() };
        // Also through the file: anything else would start it over.
        let read = openvrx_config::parse(&toml::to_string_pretty(&config).unwrap()).unwrap();
        assert_eq!(read.headset_tracker.calibration.as_ref().unwrap().made_at, 5);
        assert_eq!(for_host(&read.headset_tracker), calibrated());
    }

    #[test]
    fn a_calibration_that_ended_is_in_the_settings_file_unless_it_was_forgotten() {
        let home = std::env::temp_dir().join(format!("openvrxd-headset-tracker-{}", std::process::id()));
        std::env::set_var("OPENVRX_HOME", &home);
        std::env::set_var(openvrx_ipc::protocol::INSTANCE_VARIABLE, format!("headset-tracker-{}", std::process::id()));
        let made_up = Some(openvrx_sim::HardwareProfile::ALL[0]);
        let options = crate::options::Options { config_path: home.join("openvrx.toml"), simulation: made_up, no_compositor: true, dry_run: false };
        let daemon = Daemon::new(&options).unwrap();
        let ended = || openvrx_drivers::HostEvent::BridgeCalibrated { settings: calibrated() };
        daemon.devices.host.set_bridge(calibrated());
        crate::devices::handle(&daemon, ended());
        let kept = openvrx_config::load(&options.config_path).unwrap().headset_tracker;
        assert!(kept.enabled && kept.calibration.as_ref().is_some_and(|made| made.made_at > 1_700_000_000));
        assert_eq!(for_host(&kept), calibrated());
        assert_eq!(daemon.devices.host.bridge_status().settings, calibrated(), "and in use");
        assert!(daemon.problems().is_empty(), "{:?}", daemon.problems());

        // Forgotten before the runtime has heard that it ended.
        forget(&daemon).unwrap();
        daemon.devices.host.set_bridge(calibrated());
        forget(&daemon).unwrap();
        crate::devices::handle(&daemon, ended());
        assert_eq!(daemon.settings.current().headset_tracker.calibration, None);
        assert!(!daemon.devices.host.bridge_status().settings.enabled);

        // What can't be saved can still be turned off.
        daemon.devices.host.set_bridge(calibrated());
        std::fs::remove_file(&options.config_path).unwrap();
        std::fs::create_dir_all(options.config_path.join("in the way")).unwrap();
        crate::devices::handle(&daemon, ended());
        assert_eq!(daemon.problems().len(), 1, "{:?}", daemon.problems());
        assert!(daemon.devices.host.bridge_status().settings.enabled);
        // That can't be saved either, but it is off.
        let _ = turn(&daemon, false, None);
        assert!(!daemon.devices.host.bridge_status().settings.enabled);

        // Once it is saved, nobody is told that it isn't.
        std::fs::remove_dir_all(&options.config_path).unwrap();
        daemon.devices.host.set_bridge(calibrated());
        turn(&daemon, false, None).unwrap();
        assert!(daemon.problems().is_empty(), "{:?}", daemon.problems());
        assert!(openvrx_config::load(&options.config_path).unwrap().headset_tracker.calibration.is_some());
        daemon.end();
        std::fs::remove_dir_all(home).unwrap();
    }
}
