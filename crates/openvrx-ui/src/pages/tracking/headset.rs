//! The tracker on the headset: a lighthouse device that is fixed to a headset
//! which tracks itself, by which the runtime lines up the base stations' room
//! with the headset's.  The runtime does the work (`openvrx_ipc::tools`),
//! calibration included; here it is turned on and the device is chosen.

use std::time::Duration;

use egui::{vec2, RichText, Ui};
use openvrx_brand::icons;
use openvrx_brand::theme::{font, palette, Tone};
use openvrx_brand::widgets::{self, Btn};
use openvrx_ipc::headset_tracker::{PURPOSE, WHAT_TO_CONNECT};
use openvrx_ipc::tools::{HeadMovement, HeadsetTrackerDevice, HeadsetTrackerState, HeadsetTrackerStatus, ToolRequest, ToolResponse};

use super::PageCtx;
use crate::backend::Backend;
use crate::windows::device_tools::{unexpected, Ask};

/// The card's title, which the search finds.
pub const TITLE: &str = "Tracker on your headset";
/// How often the runtime is asked while the page is shown.
const EVERY: f64 = 0.25;

/// How long it is said why the runtime didn't do something, in seconds.
const REFUSAL_SHOWN: f64 = 10.0;

/// The state of the card.
#[derive(Default)]
pub struct HeadsetTracker {
    status: Option<HeadsetTrackerStatus>,
    /// Why the runtime can't tell.
    error: Option<String>,
    /// Why it didn't do what the user wanted last.
    refused: Option<String>,
    refused_at: f64,
    looking: Ask,
    acting: Ask,
    asked_at: Option<f64>,
    /// Serial number of the device the user picked from the list.
    chosen: Option<String>,
}

impl HeadsetTracker {
    /// The card in a state that stays, for tests and pictures.
    #[cfg(all(test, windows))]
    pub fn showing(status: HeadsetTrackerStatus) -> Self {
        Self { status: Some(status), looking: Ask::unanswered(), ..Self::default() }
    }

    /// Take answers, and ask again when it is time.
    pub fn poll(&mut self, backend: &Backend, connected: bool, now: f64) {
        if !connected {
            // The next runtime has a state of its own.
            *self = Self { chosen: self.chosen.take(), ..Self::default() };
            return;
        }
        // The reason may be gone by then.
        if now - self.refused_at > REFUSAL_SHOWN {
            self.refused = None;
        }
        if let Some(answer) = self.looking.answer() {
            match read(answer) {
                Ok(status) => (self.status, self.error) = (Some(status), None),
                Err(error) => self.error = Some(error),
            }
        }
        if let Some(answer) = self.acting.answer() {
            match read(answer) {
                Ok(status) => self.status = Some(status),
                Err(error) => (self.refused, self.refused_at) = (Some(error), now),
            }
        }
        let due = self.asked_at.is_none_or(|at| now - at >= EVERY);
        if due && !self.looking.busy() && !self.acting.busy() {
            self.looking.send(backend, ToolRequest::HeadsetTracker, now);
            self.asked_at = Some(now);
        }
    }

    /// Have the runtime do something.
    fn act(&mut self, backend: &Backend, request: ToolRequest, now: f64) {
        self.refused = None;
        // An answer that is still on its way is about the time before.
        self.looking = Ask::default();
        self.acting.send(backend, request, now);
    }
}

/// The state in an answer of the runtime.
fn read(answer: crate::windows::device_tools::Answer) -> Result<HeadsetTrackerStatus, String> {
    match answer? {
        Some(ToolResponse::HeadsetTracker { status }) => Ok(status),
        other => Err(unexpected(&other)),
    }
}

/// How good or bad a state is.
fn tone(state: &HeadsetTrackerState) -> Tone {
    match state {
        HeadsetTrackerState::Working => Tone::Ok,
        HeadsetTrackerState::Calibrating { waiting_for: None, .. } | HeadsetTrackerState::LiningUp { waiting_for: None } => Tone::Accent,
        HeadsetTrackerState::NeedsDevice
        | HeadsetTrackerState::Calibrating { waiting_for: Some(_), .. }
        | HeadsetTrackerState::LiningUp { waiting_for: Some(_) }
        | HeadsetTrackerState::Holding { .. } => Tone::Warn,
        HeadsetTrackerState::Off | HeadsetTrackerState::NotNeeded | HeadsetTrackerState::OtherDriver { .. } => Tone::Neutral,
    }
}

pub fn card(ui: &mut Ui, ctx: &mut PageCtx<'_>) {
    ui.ctx().request_repaint_after(Duration::from_secs_f64(EVERY));
    let tracker = &mut ctx.state.tracking.headset;
    let mut wanted = None;
    widgets::card(ui, |ui| {
        widgets::card_header(ui, icons::VIRTUAL_REALITY, TITLE, Some(PURPOSE), |ui| {
            if let Some(status) = &tracker.status {
                widgets::status_pill(ui, status.title(), tone(&status.state), false);
            }
        });
        ui.add_space(4.0);
        for problem in [&tracker.error, &tracker.refused].into_iter().flatten() {
            widgets::callout(ui, icons::WARNING_CIRCLE, Tone::Bad, problem);
        }
        let Some(status) = &tracker.status else {
            if tracker.error.is_none() {
                ui.horizontal(|ui| {
                    widgets::spinner(ui, 16.0);
                    ui.label(RichText::new("Asking the runtime…").color(palette().text_dim));
                });
            }
            return;
        };
        ui.add_enabled_ui(!tracker.acting.busy(), |ui| {
            wanted = match &status.state {
                HeadsetTrackerState::Calibrating { progress, missing, .. } => calibrating(ui, status, *progress, missing),
                _ => at_rest(ui, status, &mut tracker.chosen),
            };
        });
    });
    if let Some(request) = wanted {
        tracker.act(ctx.backend, request, ctx.now);
    }
}

/// What to do during a calibration, and how far it is.
fn calibrating(ui: &mut Ui, status: &HeadsetTrackerStatus, progress: f32, missing: &[HeadMovement]) -> Option<ToolRequest> {
    let p = palette();
    ui.add(egui::Label::new(RichText::new(status.words()).color(p.text)).wrap());
    widgets::meter(ui, progress, p.accent, vec2(ui.available_width(), 6.0));
    for movement in HeadMovement::ALL {
        let done = !missing.contains(&movement);
        let (icon, color, ink) = if done { (icons::CHECK_CIRCLE, p.ok, p.text_dim) } else { (icons::CIRCLE_DASHED, p.text_dim, p.text) };
        ui.horizontal(|ui| {
            widgets::line_icon(ui, icon, 18.0, color);
            ui.label(RichText::new(movement.words()).color(ink));
        });
    }
    if let Some(problem) = &status.problem {
        widgets::callout(ui, icons::WARNING, Tone::Warn, problem);
    }
    ui.add_space(4.0);
    ui.add(Btn::secondary("Cancel")).clicked().then_some(ToolRequest::CancelHeadsetTrackerCalibration)
}

/// How it is, and what can be changed about it.
fn at_rest(ui: &mut Ui, status: &HeadsetTrackerStatus, chosen: &mut Option<String>) -> Option<ToolRequest> {
    let mut wanted = None;
    ui.add(egui::Label::new(RichText::new(status.words()).color(palette().text)).wrap());
    if let Some(problem) = &status.problem {
        widgets::callout(ui, icons::WARNING, Tone::Warn, problem);
    }
    let is_said = matches!(status.state, HeadsetTrackerState::OtherDriver { .. });
    if let Some(refusal) = status.refusal.as_ref().filter(|_| !is_said) {
        widgets::callout(ui, icons::INFO, Tone::Info, refusal);
    }
    if status.enabled && status.device.is_some() {
        // It must not come back when this is turned off.
        *chosen = None;
    }
    let device = if status.can_calibrate() { choose(ui, status, chosen, &mut wanted) } else { None };
    // It can always be turned off.
    if status.enabled || device.is_some() {
        let mut on = status.enabled;
        widgets::setting_row(ui, "Use it", "Off, your devices are where their driver has them.", |ui| widgets::toggle(ui, &mut on));
        if on != status.enabled {
            wanted = Some(ToolRequest::UseHeadsetTracker { on, serial: device.filter(|_| on).map(|device| device.serial.clone()) });
        }
    }
    if let Some(off) = &status.disagreement {
        let help = "How far the headset and the device on it are from where the calibration has them. When the device slips, this grows until it is calibrated again.";
        widgets::setting_row(ui, "Difference now", help, |ui| ui.label(off.words()));
    }
    if let Some(made) = &status.calibration {
        widgets::setting_row(ui, "Calibration", "How well the two fit together. It gets better while you move.", |ui| ui.label(made.words()));
    }
    if status.calibration.is_none() {
        return wanted;
    }
    // The first time it begins by itself, as soon as it is on.
    ui.horizontal_wrapped(|ui| {
        if let Some(device) = device {
            let start = ui.add_enabled(device.connected, Btn::secondary("Calibrate again").icon(icons::PLAY));
            if start.on_disabled_hover_text("Switch the device on first.").clicked() {
                wanted = Some(ToolRequest::CalibrateHeadsetTracker { serial: device.serial.clone() });
            }
        }
        let forget = ui.add(Btn::ghost("Forget").icon(icons::TRASH));
        if forget.on_hover_text("Forget the calibration. This turns it off too.").clicked() {
            wanted = Some(ToolRequest::ForgetHeadsetTrackerCalibration);
        }
    });
    wanted
}

/// The device as the list has it.
fn label(device: &HeadsetTrackerDevice) -> String {
    let off = if device.connected { "" } else { " · switched off" };
    format!("{} · {}{off}", device.name, device.serial)
}

/// The list to choose the device from, and what to know about it.  Returns the
/// device that is chosen, if there is any.  While this is on, another one is
/// `wanted` at once.
fn choose<'a>(ui: &mut Ui, status: &'a HeadsetTrackerStatus, chosen: &mut Option<String>, wanted: &mut Option<ToolRequest>) -> Option<&'a HeadsetTrackerDevice> {
    let Some(device) = status.choice(chosen.as_deref()) else {
        widgets::callout(ui, icons::INFO, Tone::Info, WHAT_TO_CONNECT);
        return None;
    };
    widgets::setting_row(ui, "Device on your headset", "It has to be fixed so that it can't move.", |ui| {
        egui::ComboBox::from_id_salt("headset-tracker-device").selected_text(label(device)).width(font::grown(320.0)).truncate().show_ui(ui, |ui| {
            for listed in &status.devices {
                if ui.selectable_label(listed.serial == device.serial, label(listed)).clicked() {
                    *chosen = Some(listed.serial.clone());
                    if status.enabled && status.device.as_ref() != Some(&listed.serial) {
                        *wanted = Some(ToolRequest::UseHeadsetTracker { on: true, serial: chosen.clone() });
                    }
                }
            }
        });
    });
    let note = match status.calibrated_with_other(&device.serial) {
        _ if !device.connected => Some(format!("{} is switched off. Switch it on where the base stations see it.", device.serial)),
        Some(other) => Some(format!("It is calibrated with {other}. With {} it calibrates itself anew.", device.serial)),
        None => None,
    };
    if let Some(note) = note {
        ui.add(egui::Label::new(RichText::new(note).font(font::regular(12.5)).color(palette().text_dim)).wrap());
    }
    Some(device)
}

#[cfg(test)]
mod tests;
