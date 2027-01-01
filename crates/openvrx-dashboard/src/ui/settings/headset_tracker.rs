//! The tracker on the headset, as on the app's Tracking page: a lighthouse
//! device that is fixed to a headset which tracks itself.  It is calibrated
//! with the headset on, so this is the better place for it.

use egui::{Id, Ui};
use openvrx_ipc::headset_tracker::{PURPOSE, WHAT_TO_CONNECT};
use openvrx_ipc::tools::{HeadMovement, HeadsetTrackerDevice, HeadsetTrackerState, HeadsetTrackerStatus, ToolRequest};

use super::{group, Rows, Weight};
use crate::state::{Action, State};

/// Its name on the page.
const TITLE: &str = "Tracker on your headset";

pub(super) fn headset_tracker(ui: &mut Ui, state: &State, act: &mut Vec<Action>) {
    let status = match &state.headset_tracker {
        None => return group(ui, TITLE, |ui, rows| rows.read(ui, "", "One moment…", None)),
        Some(Err(problem)) => return group(ui, TITLE, |ui, rows| rows.read(ui, "This can't be shown", problem, None)),
        Some(Ok(status)) => status,
    };
    if let HeadsetTrackerState::Calibrating { progress, missing, .. } = &status.state {
        group(ui, TITLE, |ui, rows| calibrating(ui, rows, status, *progress, missing, act));
        return;
    }
    let chosen = Id::new("headset tracker chosen");
    if status.enabled && status.device.is_some() {
        // It must not come back when this is turned off.
        ui.data_mut(|d| d.remove::<String>(chosen));
    }
    let chose = ui.data(|d| d.get_temp::<String>(chosen));
    let device = status.choice(chose.as_deref()).filter(|_| status.can_calibrate());
    group(ui, TITLE, |ui, rows| at_rest(ui, rows, status, device, act));
    let Some(device) = device else { return };
    group(ui, "Device on your headset", |ui, rows| {
        for (index, listed) in status.devices.iter().enumerate() {
            let HeadsetTrackerDevice { serial, name, connected, .. } = listed;
            let detail = if *connected { serial.clone() } else { format!("{serial} · Switched off") };
            if rows.pick(ui, &format!("headset-tracker-device:{index}"), name, &detail, listed == device) {
                ui.data_mut(|d| d.insert_temp(chosen, serial.clone()));
                // While it is on, another device is used at once.
                if status.enabled && status.device.as_ref() != Some(serial) {
                    act.push(Action::HeadsetTracker(ToolRequest::UseHeadsetTracker { on: true, serial: Some(serial.clone()) }));
                }
            }
        }
    });
}

/// What to do during a calibration, and how far it is.
fn calibrating(ui: &mut Ui, rows: &mut Rows, status: &HeadsetTrackerStatus, progress: f32, missing: &[HeadMovement], act: &mut Vec<Action>) {
    rows.read(ui, status.title(), &status.words(), Some(progress));
    for movement in HeadMovement::ALL {
        rows.task(ui, movement.words(), !missing.contains(&movement));
    }
    if let Some(problem) = &status.problem {
        rows.read(ui, "It doesn't fit so far", problem, None);
    }
    let detail = if status.calibration.is_some() { "The calibration before this one stays" } else { "Turns it off" };
    if rows.button(ui, "headset-tracker-cancel", "Stop the calibration", detail, Weight::Plain, "Cancel", true) {
        act.push(Action::HeadsetTracker(ToolRequest::CancelHeadsetTrackerCalibration));
    }
}

/// How it is, and what can be changed about it.  `device` is the one to
/// calibrate, when that is possible.
fn at_rest(ui: &mut Ui, rows: &mut Rows, status: &HeadsetTrackerStatus, device: Option<&HeadsetTrackerDevice>, act: &mut Vec<Action>) {
    if status.calibration.is_none() && !status.enabled {
        rows.read(ui, "", PURPOSE, None);
    }
    rows.read(ui, status.title(), &status.words(), None);
    if let Some(problem) = &status.problem {
        rows.read(ui, "It doesn't fit at the moment", problem, None);
    }
    let is_said = matches!(status.state, HeadsetTrackerState::OtherDriver { .. });
    if let Some(refusal) = status.refusal.as_ref().filter(|_| !is_said) {
        rows.read(ui, "It can't be used now", refusal, None);
    }
    // It can always be turned off.
    if status.enabled || device.is_some() {
        let detail = match device {
            Some(device) if !status.enabled => match status.calibrated_with_other(&device.serial) {
                _ if !device.connected => format!("With {}, which is switched off", device.serial),
                Some(_) => format!("With {}, which calibrates itself anew", device.serial),
                // The line above says how it goes.
                None => String::new(),
            },
            _ => String::new(),
        };
        if let Some(on) = rows.toggle(ui, "headset-tracker-on", "Use it", &detail, status.enabled) {
            let serial = device.filter(|_| on).map(|device| device.serial.clone());
            act.push(Action::HeadsetTracker(ToolRequest::UseHeadsetTracker { on, serial }));
        }
    }
    match device {
        // The first time it begins by itself, as soon as it is on.
        Some(device) if status.calibration.is_some() => calibrate(ui, rows, device, act),
        Some(_) => {}
        None if status.can_calibrate() => rows.read(ui, "No device to choose", WHAT_TO_CONNECT, None),
        None => {}
    }
    if status.calibration.is_none() && status.disagreement.is_none() {
        return;
    }
    rows.fold(ui, "headset-tracker", "More", "", false, |ui, rows| {
        if let Some(off) = &status.disagreement {
            rows.value(ui, "Difference now", &off.words());
        }
        if let Some(made) = &status.calibration {
            rows.value(ui, "Calibration", &made.words());
            let detail = "Turns it off too";
            if rows.button(ui, "headset-tracker-forget", "Forget the calibration", detail, Weight::Plain, "Forget", true) {
                act.push(Action::HeadsetTracker(ToolRequest::ForgetHeadsetTrackerCalibration));
            }
        }
    });
}

/// The button that begins a calibration.
fn calibrate(ui: &mut Ui, rows: &mut Rows, device: &HeadsetTrackerDevice, act: &mut Vec<Action>) {
    let serial = &device.serial;
    let detail = if device.connected { "Only if the device slipped".to_owned() } else { format!("Switch on {serial} first") };
    if rows.button(ui, "headset-tracker-calibrate", "Start over", &detail, Weight::Plain, "Calibrate again", device.connected) {
        act.push(Action::HeadsetTracker(ToolRequest::CalibrateHeadsetTracker { serial: serial.clone() }));
    }
}
