//! Pair Controller: pairs controllers and trackers with the radio dongles of
//! SteamVR's `lighthouse` driver, as SteamVR's window does.  The runtime asks
//! the driver while it runs (`openvrx_ipc::tools`); nothing is stopped.

use egui::{Align, Layout, RichText, Ui};
use openvrx_brand::theme::{font, palette, Tone};
use openvrx_brand::widgets::{self, Btn};
use openvrx_brand::icons;
use openvrx_ipc::tools::{PairingStatus, ToolRequest, ToolResponse};

use super::device_tools::{unexpected, Ask};
use crate::backend::Backend;
use crate::pages::{self, PageCtx};

/// How often the dongles are asked for while the window is open.
const EVERY: f64 = 1.0;
/// How long a dongle waits for a device, as in SteamVR.
const SECONDS: u32 = 10;

/// The window's state.
#[derive(Default)]
pub struct Pairing {
    status: Option<PairingStatus>,
    error: Option<String>,
    looking: Ask,
    starting: Ask,
    /// When pairing was started, for the time left.
    started_at: Option<f64>,
    asked_at: Option<f64>,
}

impl Pairing {
    /// The window with dongles in it, for pictures.
    #[cfg(all(test, windows))]
    pub fn showing(status: PairingStatus) -> Self {
        Self { status: Some(status), looking: Ask::unanswered(), ..Self::default() }
    }

    /// Whether a dongle waits for a device, as far as this window knows: it
    /// asks only while it is open, and no dongle waits for longer than this.
    pub fn is_under_way(&self, now: f64) -> bool {
        let lately = |at: Option<f64>| at.is_some_and(|at| now - at < f64::from(SECONDS));
        lately(self.started_at) || (self.status.as_ref().is_some_and(|status| status.pairing) && lately(self.asked_at))
    }

    /// The window right after a click on "Pair".
    #[cfg(test)]
    pub fn started(now: f64) -> Self {
        Self { started_at: Some(now), ..Self::default() }
    }

    fn poll(&mut self, backend: &Backend, connected: bool, now: f64) {
        for answer in [self.looking.answer(), self.starting.answer()].into_iter().flatten() {
            match answer {
                Ok(Some(ToolResponse::Pairing { status })) => {
                    self.error = None;
                    if !status.pairing {
                        self.started_at = None;
                    }
                    self.status = Some(status);
                }
                Ok(other) => self.error = Some(unexpected(&other)),
                Err(error) => {
                    self.error = Some(error);
                    self.started_at = None;
                }
            }
        }
        let due = self.asked_at.is_none_or(|at| now - at >= EVERY);
        if connected && due && !self.looking.busy() {
            self.looking.send(backend, ToolRequest::Pairing, now);
            self.asked_at = Some(now);
        }
    }
}

/// Steps for putting devices in pairing mode.  Their makers' manuals say so.
const STEPS: [(&str, &str); 3] = [
    ("Vive controllers", "Hold the menu and system buttons until the light blinks blue."),
    ("Vive trackers", "Hold the power button until the light blinks blue."),
    ("Index controllers", "Hold the system and B buttons until the light blinks blue."),
];

pub fn show(ui: &mut Ui, ctx: &mut PageCtx<'_>) {
    let p = palette();
    ui.ctx().request_repaint_after(std::time::Duration::from_millis(500));
    egui::Frame::new().inner_margin(egui::Margin::same(16)).show(ui, |ui| {
        if pages::runtime_required(ui, ctx, "the dongles") {
            return;
        }
        let (backend, now) = (ctx.backend, ctx.now);
        let pairing = &mut ctx.state.tools.pairing;
        pairing.poll(backend, true, now);
        ui.label(RichText::new("Pair a controller or tracker with one of the headset's dongles").font(font::semibold(15.0)).color(p.text_strong));
        ui.add_space(4.0);
        ui.label(RichText::new("First put the device in pairing mode:").color(p.text_dim));
        for (what, how) in STEPS {
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new(what).strong().color(p.text));
                ui.label(RichText::new(how).color(p.text_dim));
            });
        }
        ui.add_space(10.0);
        if let Some(error) = &pairing.error {
            widgets::callout(ui, icons::WARNING_CIRCLE, Tone::Bad, error);
            ui.add_space(6.0);
        }
        let Some(status) = pairing.status.clone() else {
            ui.horizontal(|ui| {
                widgets::spinner(ui, 16.0);
                ui.label(RichText::new("Asking the lighthouse driver…").color(p.text_dim));
            });
            return;
        };
        if !status.available {
            widgets::empty_state(
                ui,
                icons::LINK_BREAK,
                "The lighthouse driver isn't running",
                "Only SteamVR's lighthouse driver pairs controllers and trackers with dongles. Turn it on in Settings, Drivers, and plug in its headset or a dongle.",
            );
            return;
        }
        if let Some(problem) = &status.problem {
            widgets::callout(ui, icons::WARNING_CIRCLE, Tone::Bad, problem);
            ui.add_space(6.0);
        }
        if let Some(result) = &status.result {
            let tone = if result.succeeded() { Tone::Ok } else { Tone::Warn };
            let icon = if result.succeeded() { icons::CHECK_CIRCLE } else { icons::INFO };
            widgets::callout(ui, icon, tone, &result.words());
            ui.add_space(6.0);
        }
        if status.dongles.is_empty() {
            widgets::empty_state(ui, icons::USB, "No dongles yet", "The driver hasn't named any dongles. They are in the headset and in separate USB dongles.");
            return;
        }
        let waiting = status.pairing || pairing.starting.busy();
        for dongle in &status.dongles {
            widgets::card(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(icons::USB).font(font::icon(20.0)).color(p.text_dim));
                    ui.vertical(|ui| {
                        ui.label(RichText::new(format!("Dongle {}", dongle.serial)).strong().color(p.text_strong));
                        let paired = if dongle.connected_serial.is_empty() {
                            "Not paired".to_owned()
                        } else {
                            format!("Paired with {}", dongle.connected_serial)
                        };
                        let mut line = paired;
                        if !dongle.expected_controller_type.is_empty() {
                            line.push_str(&format!(" · for {}", dongle.expected_controller_type));
                        }
                        if !dongle.firmware_version.is_empty() {
                            line.push_str(&format!(" · firmware {}", dongle.firmware_version));
                        }
                        ui.label(RichText::new(line).color(p.text_dim));
                    });
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if dongle.is_pairing {
                            let left = pairing.started_at.map(|at| (SECONDS as f64 - (now - at)).max(0.0).ceil());
                            let text = match left {
                                Some(left) => format!("Waiting for a device… {left:.0} s"),
                                None => "Waiting for a device…".to_owned(),
                            };
                            ui.label(RichText::new(text).color(p.text));
                            widgets::spinner(ui, 16.0);
                        } else {
                            let pair = ui.add_enabled(!waiting, Btn::primary("Pair").icon(icons::LINK));
                            if pair.on_disabled_hover_text("Another dongle is pairing.").clicked() {
                                let request = ToolRequest::StartPairing { dongle: dongle.serial.clone(), seconds: SECONDS };
                                pairing.starting.send(backend, request, now);
                                pairing.started_at = Some(now);
                            }
                        }
                    });
                });
            });
            ui.add_space(6.0);
        }
        ui.label(
            RichText::new("Pairing a dongle replaces the device it was paired with. Each dongle waits 10 seconds.").small().color(p.text_faint),
        );
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pairing_is_over_when_the_driver_says_so_or_after_its_time() {
        let started = Pairing::started(100.0);
        assert!(started.is_under_way(105.0) && !started.is_under_way(110.0), "the window may have been closed since");
        let said = |pairing| Pairing { status: Some(PairingStatus { pairing, ..PairingStatus::default() }), asked_at: Some(112.0), ..Pairing::default() };
        assert!(said(true).is_under_way(113.0) && !said(true).is_under_way(122.0));
        assert!(!said(false).is_under_way(113.0) && !Pairing::default().is_under_way(0.0));
    }
}
