//! Video: where the picture goes, refresh rate, render resolution and what
//! happens to late frames.

use egui::{RichText, Ui};
use openvrx_brand::icons;
use openvrx_brand::theme::{font, palette, Tone};
use openvrx_brand::widgets;
use openvrx_config::RuntimeConfig;
use openvrx_core::device::DeviceClass;

use super::{output, runtime_required, two_columns, PageCtx};
use crate::model::Model;

pub fn show(ui: &mut Ui, ctx: &mut PageCtx<'_>) {
    if runtime_required(ui, ctx, "display settings") {
        return;
    }
    let Some(mut config) = ctx.config() else {
        let why = ctx.model.config_error.as_deref().unwrap_or("Waiting for the runtime…");
        widgets::card(ui, |ui| widgets::empty_state(ui, icons::MONITOR, "Settings unavailable", why));
        return;
    };
    let before = config.clone();
    let p = palette();
    let hmd = ctx.model.devices.iter().find(|d| d.descriptor.class == DeviceClass::HeadMountedDisplay);
    let model = ctx.model;

    two_columns(
        ui,
        0.5,
        &mut config,
        |ui, config| {
            output::card(ui, model, &mut config.output);
            widgets::card(ui, |ui| {
                widgets::card_header(ui, icons::MONITOR, "Refresh rate", hmd.map(|h| h.descriptor.model.as_str()), |_| {});
                ui.add_space(10.0);
                let mut rates: Vec<u32> = hmd.map(|h| h.display_modes.iter().map(|m| m.refresh_hz().round() as u32).collect()).unwrap_or_default();
                rates.sort_unstable();
                rates.dedup();
                // A chosen rate stays, also when this headset doesn't have it.
                let chosen = config.compositor.forced_refresh_hz;
                let missing = chosen != 0 && !rates.contains(&chosen);
                if missing {
                    rates.push(chosen);
                    rates.sort_unstable();
                }
                if rates.is_empty() {
                    ui.label(RichText::new("No headset has reported display modes.").color(p.text_dim));
                } else {
                    let mut options: Vec<(u32, String)> = vec![(0, "Auto".into())];
                    options.extend(rates.iter().map(|r| (*r, format!("{r} Hz"))));
                    let refs: Vec<(u32, &str)> = options.iter().map(|(v, s)| (*v, s.as_str())).collect();
                    widgets::chips(ui, "refresh", &mut config.compositor.forced_refresh_hz, &refs);
                    ui.add_space(6.0);
                    if missing && config.compositor.forced_refresh_hz == chosen {
                        let text = match hmd {
                            Some(_) => format!("The headset that is connected now has no {chosen} Hz mode, so it uses its default."),
                            None => "No headset has reported display modes.".to_owned(),
                        };
                        widgets::callout(ui, icons::WARNING, Tone::Warn, &text);
                        ui.add_space(6.0);
                    }
                    ui.label(
                        RichText::new("Auto uses the headset's default mode. Higher rates need more GPU headroom per frame.")
                            .font(font::regular(12.5))
                            .color(p.text_dim),
                    );
                }
            });
            widgets::card(ui, |ui| {
                widgets::card_header(ui, icons::FRAME_CORNERS, "Render resolution", Some("Relative to what the headset recommends"), |_| {});
                ui.add_space(10.0);
                let mut pct = config.compositor.render_scale * 100.0;
                if ui.add(widgets::slider(&mut pct, 50.0..=200.0).suffix("%").decimals(0).fill()).changed() {
                    config.compositor.render_scale = (pct / 100.0).clamp(0.1, 3.0);
                }
                if let Some([width, height]) = full_size(model) {
                    let s = config.compositor.render_scale;
                    let (w, h) = ((width as f32 * s).round(), (height as f32 * s).round());
                    let mpix = w * h * 2.0 / 1e6;
                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        widgets::stat(ui, "Per eye", &format!("{w:.0} × {h:.0}"), "px", p.text_strong);
                        ui.add_space(24.0);
                        widgets::stat(ui, "Per frame", &format!("{mpix:.1}"), "MP", p.text_strong);
                    });
                }
                ui.add_space(8.0);
                widgets::setting_row(ui, "Fixed foveated rendering", FOVEATION_HELP, |ui| {
                    ui.add(widgets::slider(&mut config.compositor.fixed_foveated, 0.0..=1.0).percent());
                });
            });
            widgets::card(ui, |ui| {
                widgets::card_header(ui, icons::BINOCULARS, "View", Some("How much the headset shows and how big the world is"), |_| {});
                ui.add_space(8.0);
                widgets::setting_row(ui, "Field of view", FIELD_OF_VIEW_HELP, |ui| {
                    ui.add(field_of_view_slider(&mut config.compositor.field_of_view));
                });
                widgets::setting_row(ui, "World scale", WORLD_SCALE_HELP, |ui| {
                    ui.add(world_scale_slider(&mut config.compositor.world_scale));
                });
                ui.label(RichText::new("Each app can have its own values under Apps.").font(font::regular(12.5)).color(p.text_dim));
            });
            widgets::card(ui, |ui| {
                widgets::card_header(ui, icons::BINOCULARS, "IPD", Some("The distance between your eyes that the headset is drawn for"), |_| {});
                ui.add_space(8.0);
                widgets::setting_row(ui, "IPD adjustment", IPD_HELP, |ui| {
                    widgets::segmented(ui, "ipd-adjustment", &mut config.ipd.manual, &[(false, "Auto"), (true, "Manual")]);
                });
                if config.ipd.manual {
                    widgets::setting_row(ui, "IPD override", IPD_OVERRIDE_HELP, |ui| {
                        ui.add(ipd_slider(&mut config.ipd.millimetres));
                    });
                }
            });
        },
        |ui, config| {
            widgets::card(ui, |ui| {
                widgets::card_header(ui, icons::TIMER, "Frame timing", Some("What happens when an app misses a frame"), |_| {});
                ui.add_space(8.0);
                let help = "A frame that comes late is replaced by the last one, turned to where you look now. Off: it stays where it was.";
                widgets::setting_row(ui, "Asynchronous reprojection", help, |ui| {
                    widgets::toggle(ui, &mut config.compositor.asynchronous_reprojection);
                });
                let help = "A game that stops drawing for a second fades out to the surroundings. Off: its last picture stays, turned with your head.";
                widgets::setting_row(ui, "Fade to the surroundings when a game hangs", help, |ui| {
                    widgets::toggle(ui, &mut config.compositor.fade_on_hang);
                });
                unavailable(ui, "Motion smoothing", NO_SMOOTHING, &mut config.compositor.motion_smoothing, |v| *v, |v| *v = false);
            });
            widgets::card(ui, |ui| {
                widgets::card_header(ui, icons::SPEEDOMETER, "Throttling", Some("Hold apps below the refresh rate"), |_| {});
                ui.add_space(8.0);
                let hz = refresh_hz(config, model);
                widgets::setting_row(ui, "Frame rate cap", FRAME_CAP_HELP, |ui| {
                    frame_cap_control(ui, &mut config.compositor.frame_rate_cap, hz);
                });
                // A game's own cap counts in place of this one.
                let mut own: Vec<String> =
                    config.applications.iter().filter(|(_, profile)| profile.frame_rate_cap.is_some()).map(|(key, _)| key.clone()).collect();
                if !own.is_empty() {
                    own.sort();
                    let verb = if own.len() == 1 { "has" } else { "have" };
                    let text = format!("{} {verb} a cap of its own, which counts in place of this one.", own.join(", "));
                    ui.add_space(4.0);
                    ui.horizontal_wrapped(|ui| {
                        ui.label(RichText::new(text).color(p.text_faint));
                        if ui.add(widgets::Btn::secondary("Use for all").small()).clicked() {
                            config.applications.values_mut().for_each(|profile| profile.frame_rate_cap = None);
                        }
                    });
                }
            });
            widgets::card(ui, |ui| {
                widgets::card_header(ui, icons::GAUGE, "Frame budget", Some("At the selected refresh rate"), |_| {});
                ui.add_space(8.0);
                let hz = if config.compositor.forced_refresh_hz > 0 {
                    config.compositor.forced_refresh_hz as f32
                } else {
                    hmd.and_then(|h| h.display_modes.first()).map(|m| m.refresh_hz()).unwrap_or(90.0)
                };
                ui.horizontal(|ui| {
                    widgets::stat(ui, "Refresh", &format!("{hz:.0}"), "Hz", p.text_strong);
                    ui.add_space(24.0);
                    widgets::stat(ui, "Budget", &format!("{:.2}", 1000.0 / hz), "ms", p.text_strong);
                });
            });
        },
    );

    if config != before {
        ctx.set_config(config);
    }
}

/// The size of one eye's image at 100%: what the compositor asks for, or
/// the panel's until that is known.
fn full_size(model: &Model) -> Option<[u32; 2]> {
    let asked = model.live.compositor.as_ref().map(|c| c.render_size).filter(|size| *size != [0, 0]);
    let headset = model.devices.iter().find(|d| d.descriptor.class == DeviceClass::HeadMountedDisplay);
    asked.or_else(|| headset?.display_modes.first().map(|mode| [mode.width, mode.height]))
}

/// Why motion smoothing can't be turned on.
pub(super) const NO_SMOOTHING: &str = "OpenVRX can't invent frames between two others yet. Late frames are turned with your head instead.";
/// What fixed foveated rendering does, and where.
const FOVEATION_HELP: &str = "Shades the edges of each eye's picture once per 2×2 or 4×4 pixels, where the lenses blur anyway. \
     Higher is faster and blurrier at the edges; 0% is off. It works in Direct3D 11 games on NVIDIA GeForce GTX 16, RTX 20 and newer cards. \
     Other games draw every pixel, and the game's log in OpenVRX's logs says why.";

/// A setting the compositor doesn't follow yet.  It can't be turned on, but
/// off when the settings file has it on.
fn unavailable<T>(ui: &mut Ui, title: &str, why: &str, value: &mut T, is_on: impl Fn(&T) -> bool, turn_off: impl Fn(&mut T)) {
    let mut on = is_on(value);
    widgets::setting_row(ui, title, why, |ui| {
        if ui.add_enabled_ui(on, |ui| widgets::toggle(ui, &mut on)).inner.changed() {
            turn_off(value);
        }
    });
}

pub(super) const FRAME_CAP_HELP: &str =
    "Apps draw at most this many frames per second. Reprojection shows the frames in between, so the headset keeps its refresh rate.";
pub(super) const FIELD_OF_VIEW_HELP: &str = "Draw a narrower view than the lenses can show: fewer pixels to render, dark edges in return.";
const IPD_HELP: &str = "Auto: the headset's own IPD. Manual: the override below, on any headset. It applies at once.";
const IPD_OVERRIDE_HELP: &str =
    "Where the eyes are drawn, not where the lenses are. A value far from your own IPD changes how big the world looks and can strain your eyes. A few games read it only when they start.";

/// The IPD override in millimetres, in tenths.
fn ipd_slider(value: &mut f32) -> widgets::Slider<'_> {
    let range = openvrx_config::ipd::MILLIMETRES_RANGE;
    widgets::slider(value, *range.start()..=*range.end()).step_by(0.1).decimals(1).suffix(" mm").fill()
}

pub(super) const WORLD_SCALE_HELP: &str = "How large the world is, as in SteamVR. Above 100% the world is larger and you feel smaller; below 100% you feel larger.";

/// The refresh rate that frame limits are relative to: the forced one, else
/// the headset's default mode, else 90 Hz.
pub(super) fn refresh_hz(config: &RuntimeConfig, model: &Model) -> f32 {
    if config.compositor.forced_refresh_hz > 0 {
        return config.compositor.forced_refresh_hz as f32;
    }
    model
        .devices
        .iter()
        .find(|d| d.descriptor.class == DeviceClass::HeadMountedDisplay)
        .and_then(|h| h.display_modes.first())
        .map(|m| m.refresh_hz())
        .filter(|hz| hz.is_finite() && *hz >= 10.0)
        .unwrap_or(90.0)
}

/// The slider for a field-of-view fraction.
pub(super) fn field_of_view_slider(value: &mut f32) -> widgets::Slider<'_> {
    widgets::slider(value, *openvrx_config::FIELD_OF_VIEW_RANGE.start()..=*openvrx_config::FIELD_OF_VIEW_RANGE.end()).percent()
}

/// The slider for a world scale; logarithmic, so 100% sits in the middle.
pub(super) fn world_scale_slider(value: &mut f32) -> widgets::Slider<'_> {
    widgets::slider(value, *openvrx_config::WORLD_SCALE_RANGE.start()..=*openvrx_config::WORLD_SCALE_RANGE.end()).logarithmic().percent()
}

/// How a frame-rate cap relates to the refresh rate.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum CapChoice {
    Off,
    Half,
    Third,
    Custom,
}

/// Which choice a stored cap is.
pub(super) fn cap_choice(cap: f32, hz: f32) -> CapChoice {
    if cap <= 0.0 {
        CapChoice::Off
    } else if (cap - hz / 2.0).abs() < 0.5 {
        CapChoice::Half
    } else if (cap - hz / 3.0).abs() < 0.5 {
        CapChoice::Third
    } else {
        CapChoice::Custom
    }
}

/// The cap a choice stands for; a custom one keeps `current` where that is
/// already a custom rate, and otherwise starts at three quarters of the
/// refresh rate.
pub(super) fn cap_for(choice: CapChoice, current: f32, hz: f32) -> f32 {
    let lowest = *openvrx_config::FRAME_RATE_CAP_RANGE.start();
    match choice {
        CapChoice::Off => 0.0,
        CapChoice::Half => (hz / 2.0).max(lowest),
        CapChoice::Third => (hz / 3.0).max(lowest),
        CapChoice::Custom if cap_choice(current, hz) == CapChoice::Custom => current,
        CapChoice::Custom => (hz * 0.75).round().max(lowest),
    }
}

/// What a cap is called in a line of text.
pub(super) fn cap_text(cap: f32) -> String {
    if cap > 0.0 {
        format!("{cap:.0} fps")
    } else {
        "off".to_owned()
    }
}

/// The frame-rate cap control: a slider from the lowest rate the runtime
/// allows to the headset's refresh rate, where the far right is no cap.
/// Returns whether the value changed.
pub(super) fn frame_cap_control(ui: &mut Ui, cap: &mut f32, hz: f32) -> bool {
    let before = *cap;
    let lowest = *openvrx_config::FRAME_RATE_CAP_RANGE.start();
    let top = hz.round().max(lowest + 1.0);
    let mut rate = if *cap > 0.0 { cap.min(top) } else { top };
    ui.vertical(|ui| {
        if ui.add(widgets::slider(&mut rate, lowest..=top).suffix(" fps").decimals(0).fill()).changed() {
            *cap = if rate >= top - 0.5 { 0.0 } else { rate.round() };
        }
        let text = match cap_choice(*cap, hz) {
            CapChoice::Off => format!("No cap: every refresh of the headset ({hz:.0} Hz)"),
            CapChoice::Half => "Half the refresh rate".to_owned(),
            CapChoice::Third => "A third of the refresh rate".to_owned(),
            CapChoice::Custom => format!("{:.0}% of the refresh rate", *cap / hz * 100.0),
        };
        ui.label(RichText::new(text).font(font::regular(12.5)).color(palette().text_dim));
    });
    *cap != before
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn caps_are_named_after_the_refresh_rate() {
        assert_eq!(cap_choice(0.0, 90.0), CapChoice::Off);
        assert_eq!(cap_choice(45.0, 90.0), CapChoice::Half);
        assert_eq!(cap_choice(30.0, 90.0), CapChoice::Third);
        assert_eq!(cap_choice(72.0, 90.0), CapChoice::Custom);
        // At 144 Hz half is 72 and a third is 48.
        assert_eq!(cap_choice(72.0, 144.0), CapChoice::Half);
        assert_eq!(cap_choice(48.0, 144.0), CapChoice::Third);
    }

    #[test]
    fn choosing_a_cap_gives_a_rate_the_runtime_accepts() {
        for hz in [60.0, 72.0, 80.0, 90.0, 120.0, 144.0] {
            for choice in [CapChoice::Off, CapChoice::Half, CapChoice::Third, CapChoice::Custom] {
                let cap = cap_for(choice, 0.0, hz);
                assert_eq!(cap_choice(cap, hz), choice, "{hz} Hz {choice:?}");
                let mut config = RuntimeConfig::default();
                config.compositor.frame_rate_cap = cap;
                assert!(config.validate().is_ok(), "{hz} Hz {choice:?} gives {cap}");
            }
        }
        // A custom rate stays when Custom is chosen again.
        assert_eq!(cap_for(CapChoice::Custom, 55.0, 90.0), 55.0);
    }
}
