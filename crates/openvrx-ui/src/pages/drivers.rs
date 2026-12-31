//! Drivers: SteamVR's drivers and the runtime's own device providers.

use egui::{Align, Layout, RichText, Ui};
use openvrx_brand::icons;
use openvrx_brand::theme::{font, palette, Tone};
use openvrx_brand::widgets::{self, Btn};
use openvrx_config::RuntimeConfig;
use openvrx_ipc::{NativeDriverSummary, ProviderSummary, RuntimeInfo};

use super::{runtime_required, PageCtx};
use crate::app::AppAction;

/// What the page remembers between frames.
#[derive(Default)]
pub struct State {
    /// The dialog in which a driver is chosen, while it is open.
    picker: Option<std::sync::mpsc::Receiver<Option<std::path::PathBuf>>>,
}

/// Add the driver chosen in the dialog, once it is closed.
fn take_chosen(state: &mut State, config: &mut RuntimeConfig) {
    let Some(picker) = &state.picker else { return };
    let chosen = match picker.try_recv() {
        Ok(chosen) => chosen,
        Err(std::sync::mpsc::TryRecvError::Empty) => return,
        Err(std::sync::mpsc::TryRecvError::Disconnected) => None,
    };
    state.picker = None;
    let Some(folder) = chosen.as_deref().and_then(std::path::Path::parent).map(std::path::Path::to_path_buf) else { return };
    if !config.drivers.folders.contains(&folder) {
        config.drivers.folders.push(folder);
    }
}

pub fn show(ui: &mut Ui, ctx: &mut PageCtx<'_>) {
    if runtime_required(ui, ctx, "drivers") {
        return;
    }
    let model = ctx.model;
    let (Some(info), Some(mut config)) = (&model.info, ctx.config()) else {
        widgets::card(ui, |ui| {
            let why = model.config_error.as_deref().unwrap_or("Waiting for the runtime…");
            widgets::empty_state(ui, icons::PUZZLE_PIECE, "Nothing is known about drivers yet", why);
        });
        return;
    };
    let before = config.clone();
    take_chosen(&mut ctx.state.drivers, &mut config);
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 14.0;
        for problem in &info.problems {
            widgets::callout(ui, icons::WARNING, Tone::Warn, problem);
        }
        native_card(ui, ctx, info, &mut config);
        providers_card(ui, &info.providers);
    });
    if config != before {
        ctx.set_config(config);
    }
}

/// The state of a driver that was turned off and on again, but can't start
/// twice in one run of the runtime.
const RESTART_NEEDED: &str = "Restart needed";

/// How a driver is doing, in a word.
fn state_of(driver: &NativeDriverSummary, config: &RuntimeConfig, simulated: bool) -> (&'static str, Tone) {
    if driver.loaded {
        ("Running", Tone::Ok)
    } else if !config.drivers.allow_native_drivers || config.drivers.disabled.contains(&driver.name) {
        ("Off", Tone::Neutral)
    } else if driver.needs_restart {
        (RESTART_NEEDED, Tone::Warn)
    } else if simulated || !driver.selected {
        ("Not running", Tone::Neutral)
    } else if driver.error.as_deref().is_some_and(|text| !is_about_to_start(text)) {
        ("Failed", Tone::Bad)
    } else {
        ("Starting", Tone::Info)
    }
}

/// How the runtime begins the reason for a driver that it doesn't run.
const NOT_RUNNING: &str = "it isn't running";

/// Whether this is what the runtime says about a driver that it will start:
/// it has a text for every driver that isn't loaded, not only for failures.
fn is_about_to_start(text: &str) -> bool {
    text.starts_with(NOT_RUNNING) || text.starts_with("it is waiting")
}

/// Why it isn't running, without saying again that it isn't.
fn reason_of(driver: &NativeDriverSummary) -> Option<&str> {
    let text = driver.error.as_deref()?;
    let reason = text.strip_prefix(NOT_RUNNING).map_or(text, |rest| rest.trim_start_matches(':').trim_start());
    (!reason.is_empty()).then_some(reason)
}

/// Whether it runs, or would if its hardware were there.
fn is_on(driver: &NativeDriverSummary, config: &RuntimeConfig) -> bool {
    !config.drivers.disabled.contains(&driver.name) && (driver.selected || driver.loaded || config.drivers.enabled.contains(&driver.name))
}

/// Turn a driver on, also when its hardware isn't found, or off for good.
fn switch(config: &mut RuntimeConfig, name: &str, on: bool) {
    let drivers = &mut config.drivers;
    let (add, remove) = if on { (&mut drivers.enabled, &mut drivers.disabled) } else { (&mut drivers.disabled, &mut drivers.enabled) };
    remove.retain(|n| n != name);
    if !add.iter().any(|n| n == name) {
        add.push(name.to_owned());
    }
}

fn native_card(ui: &mut Ui, ctx: &mut PageCtx<'_>, info: &RuntimeInfo, config: &mut RuntimeConfig) {
    let p = palette();
    let simulated = ctx.model.simulated();
    widgets::card(ui, |ui| {
        let detail = "Found in SteamVR, in its list of other drivers and in OpenVRX's folder";
        widgets::card_header(ui, icons::PUZZLE_PIECE, "SteamVR drivers", Some(detail), |ui| {
            if ui.add(Btn::ghost("Open folder").icon(icons::FOLDER_OPEN).small()).clicked() {
                ctx.actions.push(AppAction::OpenFolder(openvrx_core::logging::driver_dir()));
            }
        });
        ui.add_space(4.0);
        let help = "They run inside OpenVRX and make the headset and its controllers work. Those whose hardware is connected start by themselves.";
        widgets::setting_row(ui, "Use SteamVR's drivers", help, |ui| widgets::toggle(ui, &mut config.drivers.allow_native_drivers));
        let help = "Besides the headset's driver, also run those of other connected hardware: Vive trackers or Index controllers with a Meta or other headset, as SteamVR's activateMultipleDrivers. \
                    Like SteamVR: SteamVR's own setting counts until you choose here.";
        widgets::setting_row(ui, "Several drivers at once", help, |ui| {
            widgets::segmented(ui, "several-drivers", &mut config.drivers.several, &[(None, "Like SteamVR"), (Some(false), "Off"), (Some(true), "On")]);
        });
        let help = "Drivers whose installer only registers them with SteamVR are found in Program Files and in Steam's game folders too.";
        widgets::setting_row(ui, "Look for drivers nothing registered", help, |ui| widgets::toggle(ui, &mut config.drivers.search));
        let help = "Says so when a headset is plugged in but its driver is turned off or isn't used. Off: a headset you leave unused is only listed on the Devices page.";
        widgets::setting_row(ui, "Tell me when a headset's driver is off", help, |ui| widgets::toggle(ui, &mut config.drivers.tell_when_off));
        added_folders(ui, ctx, config);
        if simulated {
            let text = if crate::platform::PREVIEW {
                "The runtime makes its devices up, as there are no headset drivers for macOS."
            } else {
                "The runtime was started with simulated hardware for testing, so no driver runs. Started from OpenVRX, it uses what is plugged in."
            };
            widgets::callout(ui, icons::INFO, Tone::Info, text);
        }
        if info.native_drivers.is_empty() {
            widgets::empty_state(ui, icons::PUZZLE_PIECE, "No drivers found", "Headsets bring theirs along with SteamVR or with their own software.");
        }
        let mut drivers: Vec<&NativeDriverSummary> = info.native_drivers.iter().collect();
        drivers.sort_by_key(|d| (!d.loaded, d.error.is_none(), !d.selected, d.name.to_lowercase()));
        for driver in drivers {
            ui.separator();
            driver_row(ui, ctx, driver, config, simulated);
        }
        if !info.native_drivers.is_empty() {
            ui.separator();
            let text = "Turning on a driver that isn't needed starts it even though its hardware wasn't found.";
            ui.label(RichText::new(text).font(font::regular(12.5)).color(p.text_dim));
        }
    });
}

/// The folders of drivers the user added, and the button that adds one.
fn added_folders(ui: &mut Ui, ctx: &mut PageCtx<'_>, config: &mut RuntimeConfig) {
    let p = palette();
    let help = "A driver that is somewhere else: choose its driver.vrdrivermanifest. It is used from the next start of the runtime.";
    widgets::setting_row(ui, "Drivers you added", help, |ui| {
        let free = ctx.state.drivers.picker.is_none();
        let response = ui.add_enabled(free, Btn::secondary("Add a driver…").icon(icons::FOLDER_OPEN).small());
        if response.clicked() {
            let filters = [("SteamVR drivers", "driver.vrdrivermanifest"), ("All files", "*.*")];
            ctx.state.drivers.picker = Some(crate::platform::pick_file("Choose the driver's driver.vrdrivermanifest", &filters, None));
        }
    });
    let mut gone = None;
    for (number, folder) in config.drivers.folders.iter().enumerate() {
        ui.horizontal(|ui| {
            let there = folder.join("driver.vrdrivermanifest").is_file();
            let text = if there { folder.display().to_string() } else { format!("{} (no driver there)", folder.display()) };
            ui.label(RichText::new(text).font(font::regular(12.5)).color(if there { p.text_dim } else { p.warn }));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.add(Btn::ghost("Remove").small()).clicked() {
                    gone = Some(number);
                }
            });
        });
    }
    if let Some(number) = gone {
        config.drivers.folders.remove(number);
    }
}

fn driver_row(ui: &mut Ui, ctx: &mut PageCtx<'_>, driver: &NativeDriverSummary, config: &mut RuntimeConfig, simulated: bool) {
    let p = palette();
    let chosen = config.drivers.enabled.contains(&driver.name) || config.drivers.disabled.contains(&driver.name);
    ui.horizontal(|ui| {
        // The controls come first, so long paths and lists wrap in the room
        // left.
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let mut on = is_on(driver, config);
            let allowed = config.drivers.allow_native_drivers;
            if ui.add_enabled_ui(allowed, |ui| widgets::toggle(ui, &mut on)).inner.changed() {
                switch(config, &driver.name, on);
            }
            if widgets::icon_button(ui, icons::FOLDER, "Open the driver's folder").clicked() {
                ctx.show_in_explorer(std::path::Path::new(&driver.directory));
            }
            if chosen && widgets::icon_button(ui, icons::ARROW_COUNTER_CLOCKWISE, "Decide automatically again").clicked() {
                config.drivers.enabled.retain(|n| n != &driver.name);
                config.drivers.disabled.retain(|n| n != &driver.name);
            }
            ui.add_space(6.0);
            ui.with_layout(Layout::top_down(Align::Min), |ui| {
                ui.spacing_mut().item_spacing.y = 2.0;
                let (state, tone) = state_of(driver, config, simulated);
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new(&driver.name).font(font::semibold(14.5)).color(p.text_strong));
                    widgets::pill(ui, state, tone);
                });
                let mut line = |text: &str, color| {
                    ui.add(egui::Label::new(RichText::new(text).font(font::regular(12.5)).color(color)).wrap())
                };
                let restart = state == RESTART_NEEDED;
                if restart {
                    let why = reason_of(driver).unwrap_or_default().to_owned();
                    line("It can only start again after a restart of the runtime. A game that runs loses its VR session.", p.text_dim).on_hover_text(why);
                } else if let Some(reason) = reason_of(driver) {
                    line(reason, if tone == Tone::Bad { p.bad } else { p.text_dim });
                }
                if !driver.refused.is_empty() {
                    line(&format!("Asked for what OpenVRX doesn't have: {}", driver.refused.join(", ")), p.warn);
                }
                if restart && ui.add(Btn::secondary("Restart the runtime").icon(icons::ARROW_CLOCKWISE).small()).clicked() {
                    ctx.actions.push(AppAction::RestartRuntime);
                }
                let folder = egui::Label::new(RichText::new(&driver.directory).font(font::mono(11.5)).color(p.text_faint)).truncate();
                let response = ui.add(folder);
                if !driver.interfaces.is_empty() {
                    response.on_hover_text(format!("Provides {}", driver.interfaces.join(", ")));
                }
            });
        });
    });
}

fn providers_card(ui: &mut Ui, providers: &[ProviderSummary]) {
    let p = palette();
    widgets::card(ui, |ui| {
        widgets::card_header(ui, icons::CPU, "Where devices come from", Some("Parts of the runtime that provide them"), |_| {});
        ui.add_space(2.0);
        if providers.is_empty() {
            ui.label(RichText::new("Nothing provides devices at the moment.").color(p.text_dim));
        }
        for (i, provider) in providers.iter().enumerate() {
            if i > 0 {
                ui.separator();
            }
            ui.horizontal(|ui| {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    widgets::pill(ui, &format!("{} device{}", provider.devices, if provider.devices == 1 { "" } else { "s" }), Tone::Neutral);
                    if provider.simulation {
                        widgets::pill(ui, "Simulation", Tone::Info);
                    }
                    ui.add_space(6.0);
                    ui.with_layout(Layout::top_down(Align::Min), |ui| {
                        ui.spacing_mut().item_spacing.y = 1.0;
                        ui.add(egui::Label::new(RichText::new(&provider.name).font(font::semibold(14.0)).color(p.text_strong)).truncate());
                        let detail = format!("{} {}", provider.id, provider.version);
                        ui.add(egui::Label::new(RichText::new(detail).font(font::mono(11.5)).color(p.text_faint)).truncate());
                    });
                });
            });
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn driver(selected: bool, loaded: bool, error: Option<&str>) -> NativeDriverSummary {
        NativeDriverSummary {
            name: "lighthouse".into(),
            binary: "driver_lighthouse.dll".into(),
            directory: String::new(),
            loaded,
            selected,
            interfaces: Vec::new(),
            refused: Vec::new(),
            error: error.map(str::to_owned),
            needs_restart: false,
            unused: false,
        }
    }

    #[test]
    fn a_switch_moves_a_driver_between_the_lists() {
        let mut config = RuntimeConfig::default();
        let idle = driver(false, false, None);
        assert!(!is_on(&idle, &config));
        switch(&mut config, "lighthouse", true);
        switch(&mut config, "lighthouse", true);
        assert_eq!((config.drivers.enabled.len(), config.drivers.disabled.len()), (1, 0));
        assert!(is_on(&idle, &config));
        switch(&mut config, "lighthouse", false);
        assert_eq!((config.drivers.enabled.len(), config.drivers.disabled.len()), (0, 1));
        assert!(!is_on(&driver(true, true, None), &config), "it is on its way out");
    }

    #[test]
    fn the_state_says_what_matters_most() {
        let mut config = RuntimeConfig::default();
        assert_eq!(state_of(&driver(true, true, None), &config, false).0, "Running");
        assert_eq!(state_of(&driver(true, false, Some("crashed")), &config, false).0, "Failed");
        assert_eq!(state_of(&driver(true, false, None), &config, false).0, "Starting");
        assert_eq!(state_of(&driver(false, false, None), &config, false).0, "Not running");
        // The runtime has a text for drivers that are well, too.
        let idle = driver(false, false, Some("it isn't running: nothing it is for is connected"));
        assert_eq!((state_of(&idle, &config, false).0, reason_of(&idle)), ("Not running", Some("nothing it is for is connected")));
        let simulated = driver(true, false, Some("it isn't running"));
        assert_eq!((state_of(&simulated, &config, true).0, reason_of(&simulated)), ("Not running", None));
        for text in ["it isn't running", "it is waiting for other drivers to start"] {
            assert_eq!(state_of(&driver(true, false, Some(text)), &config, false).0, "Starting");
        }
        // Turned off and on again.
        let again = NativeDriverSummary { needs_restart: true, ..driver(true, false, Some("something still uses its library")) };
        assert_eq!(state_of(&again, &config, false), ("Restart needed", Tone::Warn));
        // Nothing is wrong with one that is off.
        config.drivers.disabled.push("lighthouse".into());
        assert_eq!(state_of(&again, &config, false).0, "Off");
        config.drivers.disabled.clear();
        config.drivers.allow_native_drivers = false;
        assert_eq!(state_of(&driver(false, false, None), &config, false).0, "Off");
    }
}
