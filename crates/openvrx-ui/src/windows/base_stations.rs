//! Base Stations: each base station once, whether the headset sees it or it
//! was heard over Bluetooth, with what can be done to it over Bluetooth:
//! wake, sleep, standby, blink and channel (the last three only base
//! stations 2.0 have).  The runtime does it (`openvrx_ipc::tools`).
//!
//! The Bluetooth settings page shows the same list, shorter.

use std::collections::HashMap;

use egui::{Align, Layout, RichText, Ui};
use openvrx_brand::icons;
use openvrx_brand::theme::{font, palette, Tone};
use openvrx_brand::widgets::{self, Btn};
use openvrx_ipc::tools::{BaseStationsStatus, StationPower, ToolRequest, ToolResponse};

use super::device_tools::{unexpected, Ask};
use crate::backend::Backend;
use crate::pages::{self, PageCtx};

/// How often the list is asked for while it is shown.
const EVERY: f64 = 3.0;

/// What is being done to a base station.
struct Doing {
    address: u64,
    what: String,
}

/// The base stations, for the window and the Bluetooth page.
#[derive(Default)]
pub struct Stations {
    status: Option<BaseStationsStatus>,
    error: Option<String>,
    /// The list, a search or forgetting.
    looking: Ask,
    /// What is done to one base station.
    acting: Ask,
    doing: Option<Doing>,
    /// How the last thing done to each went.
    outcomes: HashMap<u64, Result<String, String>>,
    /// The channels read or chosen, by address.
    channels: HashMap<u64, u8>,
    asked_at: Option<f64>,
}

impl Stations {
    /// The window with base stations in it, for pictures.
    #[cfg(all(test, windows))]
    pub fn showing(status: BaseStationsStatus) -> Self {
        Self { status: Some(status), looking: Ask::unanswered(), ..Self::default() }
    }

    /// Take answers, and ask for the list again when it is time.
    pub fn poll(&mut self, backend: &Backend, connected: bool, now: f64) {
        if let Some(answer) = self.looking.answer() {
            // After a search, the list comes with it.
            self.asked_at.get_or_insert(now);
            match answer {
                Ok(Some(ToolResponse::BaseStations { status })) => {
                    self.error = None;
                    self.status = Some(status);
                }
                Ok(other) => self.error = Some(unexpected(&other)),
                Err(error) => self.error = Some(error),
            }
        }
        if let Some(answer) = self.acting.answer() {
            if let Some(doing) = self.doing.take() {
                let outcome = match answer {
                    Ok(None) => Ok(format!("{}: done.", doing.what)),
                    Ok(Some(ToolResponse::BaseStationPower { power })) => Ok(format!("Told to {}.", power_word(power))),
                    Ok(Some(ToolResponse::BaseStationChannel { channel })) => {
                        self.channels.insert(doing.address, channel);
                        Ok(format!("On channel {channel}."))
                    }
                    Ok(other) => Err(unexpected(&other)),
                    Err(error) => Err(format!("{}: {error}.", doing.what)),
                };
                self.outcomes.insert(doing.address, outcome);
            }
        }
        let due = self.asked_at.is_none_or(|at| now - at >= EVERY);
        if connected && due && !self.looking.busy() {
            self.looking.send(backend, ToolRequest::BaseStations, now);
            self.asked_at = Some(now);
        }
    }

    /// Why the PC's Bluetooth can't reach base stations, once known.
    pub fn bluetooth(&self) -> Option<Option<&str>> {
        self.status.as_ref().map(|status| status.bluetooth_problem.as_deref())
    }

    /// Listening is going on.
    pub fn searching(&self) -> bool {
        self.looking.busy() && self.asked_at.is_none()
    }

    /// Listen for base stations for a few seconds.
    pub fn search(&mut self, backend: &Backend, now: f64) {
        self.looking.send(backend, ToolRequest::ListenForBaseStations, now);
        // Marks the search; the list is asked for again after it.
        self.asked_at = None;
    }

    fn act(&mut self, backend: &Backend, now: f64, address: u64, what: &str, request: ToolRequest) {
        self.outcomes.remove(&address);
        self.acting.send(backend, request, now);
        self.doing = Some(Doing { address, what: what.to_owned() });
    }

    /// The search button, and what went wrong.
    pub fn header(&mut self, ui: &mut Ui, backend: &Backend, now: f64) {
        let searching = self.searching();
        let label = if searching { "Listening…" } else { "Search" };
        let search = ui.add_enabled(!searching, Btn::secondary(label).icon(icons::MAGNIFYING_GLASS));
        if search.on_hover_text("Listen for base stations over Bluetooth for a few seconds").clicked() {
            self.search(backend, now);
        }
    }

    /// Each base station, with what can be done to it when `actions`.
    pub fn list(&mut self, ui: &mut Ui, backend: &Backend, now: f64, actions: bool) {
        let p = palette();
        if let Some(error) = &self.error {
            widgets::callout(ui, icons::WARNING_CIRCLE, Tone::Bad, error);
            ui.add_space(6.0);
        }
        let Some(status) = self.status.clone() else {
            ui.horizontal(|ui| {
                widgets::spinner(ui, 16.0);
                ui.label(RichText::new("Asking the runtime…").color(p.text_dim));
            });
            return;
        };
        if actions {
            if let Some(problem) = &status.bluetooth_problem {
                widgets::callout(ui, icons::BLUETOOTH_X, Tone::Warn, &format!("Base stations can't be reached over Bluetooth: {problem}."));
                ui.add_space(6.0);
            }
        }
        if status.stations.is_empty() {
            let body = "The headset sees none yet, and none was heard over Bluetooth. Search to listen for them.";
            widgets::empty_state(ui, icons::LIGHTHOUSE, "No base stations", body);
            return;
        }
        let busy = self.acting.busy();
        let reachable = status.bluetooth_problem.is_none();
        for row in &status.stations {
            widgets::card(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(icons::LIGHTHOUSE).font(font::icon(22.0)).color(p.text_dim));
                    ui.vertical(|ui| {
                        let model = row.model.as_deref().map(|model| format!("Base station {model}")).unwrap_or_else(|| "Base station".into());
                        ui.label(RichText::new(model).strong().color(p.text_strong));
                        let mut names = vec![row.name.clone()];
                        if let Some(serial) = row.serial.as_ref().filter(|serial| **serial != row.name) {
                            names.push(serial.clone());
                        }
                        if let Some(model) = &row.driver_model {
                            names.push(model.clone());
                        }
                        ui.label(RichText::new(names.join(" · ")).color(p.text_dim));
                    });
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if row.heard_now {
                            widgets::pill(ui, "Heard", Tone::Accent);
                        }
                        if row.tracked {
                            widgets::pill(ui, "Seen by the headset", Tone::Ok);
                        } else if row.serial.is_some() {
                            widgets::pill(ui, "Not seen now", Tone::Neutral);
                        }
                    });
                });
                if let Some(note) = &row.note {
                    ui.label(RichText::new(note).color(p.text_dim));
                }
                let Some(address) = row.address.filter(|_| actions) else { return };
                ui.add_space(4.0);
                ui.horizontal_wrapped(|ui| {
                    let doing_this = self.doing.as_ref().is_some_and(|doing| doing.address == address);
                    let can = reachable && !busy;
                    let why = if !reachable { "Bluetooth isn't ready." } else { "Something else is being done." };
                    if row.can_power {
                        let mut powers = vec![(StationPower::On, "Wake", icons::SUN), (StationPower::Sleep, "Sleep", icons::MOON)];
                        if row.is_v2 {
                            powers.push((StationPower::Standby, "Standby", icons::PAUSE));
                        }
                        for (power, label, icon) in powers {
                            if ui.add_enabled(can, Btn::secondary(label).icon(icon).small()).on_disabled_hover_text(why).clicked() {
                                self.act(backend, now, address, label, ToolRequest::BaseStationPower { address, power });
                            }
                        }
                    }
                    if row.is_v2 {
                        let blink = ui.add_enabled(can, Btn::secondary("Blink").icon(icons::LIGHTBULB).small());
                        if blink.on_hover_text("Its light blinks, so you can tell which one it is").clicked() {
                            self.act(backend, now, address, "Blink", ToolRequest::IdentifyBaseStation { address });
                        }
                        let known = self.channels.get(&address).copied();
                        let mut chosen = known.unwrap_or(0);
                        let shown = if chosen == 0 { "Channel".to_owned() } else { format!("Channel {chosen}") };
                        ui.add_enabled_ui(can, |ui| {
                            // As high as the small buttons beside it.
                            ui.spacing_mut().interact_size.y = font::grown(28.0);
                            ui.spacing_mut().button_padding.y = 2.0;
                            egui::ComboBox::from_id_salt(("base-station-channel", address)).selected_text(shown).width(110.0).show_ui(ui, |ui| {
                                for channel in 1..=16u8 {
                                    ui.selectable_value(&mut chosen, channel, format!("Channel {channel}"));
                                }
                            });
                        });
                        if chosen != 0 && Some(chosen) != known {
                            let what = format!("Channel {chosen}");
                            self.act(backend, now, address, &what, ToolRequest::SetBaseStationChannel { address, channel: chosen });
                        }
                        if known.is_none() && ui.add_enabled(can, Btn::ghost("Read channel").small()).clicked() {
                            self.act(backend, now, address, "Read channel", ToolRequest::BaseStationChannel { address });
                        }
                    }
                    let forget = ui.add_enabled(!self.looking.busy(), Btn::ghost("Forget").icon(icons::TRASH).small());
                    if forget.on_hover_text("Stop waking it and putting it to rest, until it is heard again").clicked() {
                        self.outcomes.remove(&address);
                        self.channels.remove(&address);
                        self.looking.send(backend, ToolRequest::ForgetBaseStation { address }, now);
                    }
                    if doing_this {
                        widgets::spinner(ui, 14.0);
                    }
                });
                match self.outcomes.get(&address) {
                    Some(Ok(text)) => {
                        ui.label(RichText::new(text).color(p.text_dim));
                    }
                    Some(Err(text)) => {
                        ui.label(RichText::new(text).color(p.bad));
                    }
                    None => {}
                }
            });
            ui.add_space(6.0);
        }
        if actions && status.stations.iter().any(|row| row.is_v2) {
            let text = "Two base stations 2.0 on the same channel disturb each other: give each its own.";
            ui.label(RichText::new(text).small().color(p.text_faint));
        }
    }
}

fn power_word(power: StationPower) -> &'static str {
    match power {
        StationPower::On => "wake",
        StationPower::Sleep => "sleep",
        StationPower::Standby => "stand by",
    }
}

pub fn show(ui: &mut Ui, ctx: &mut PageCtx<'_>) {
    ui.ctx().request_repaint_after(std::time::Duration::from_millis(500));
    egui::Frame::new().inner_margin(egui::Margin::same(16)).show(ui, |ui| {
        if pages::runtime_required(ui, ctx, "the base stations") {
            return;
        }
        let (backend, now) = (ctx.backend, ctx.now);
        let stations = &mut ctx.state.tools.stations;
        stations.poll(backend, true, now);
        ui.horizontal(|ui| {
            ui.label(RichText::new("Base stations the headset sees and those heard over Bluetooth").color(palette().text_dim));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| stations.header(ui, backend, now));
        });
        ui.add_space(8.0);
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| stations.list(ui, backend, now, true));
    });
}
