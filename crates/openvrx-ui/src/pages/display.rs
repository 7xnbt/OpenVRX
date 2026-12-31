//! Video: where the picture goes, refresh rate, render resolution and what
//! happens to late frames.

use egui::{Id, RichText, Ui};
use openvrx_brand::icons;
use openvrx_brand::theme::{font, palette};
use openvrx_brand::widgets;
use openvrx_config::{frame_limit, refresh_rate, MotionSmoothing, RuntimeConfig, SMOOTHING_STRENGTH_RANGE};
use openvrx_core::device::DeviceClass;

use super::{output, runtime_required, two_columns, PageCtx};
use crate::app::AppAction;
use crate::model::Model;
use crate::windows::vrview::options::combine;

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

    let mut vr_view = ctx.prefs.vr_view.clone();

    two_columns(
        ui,
        0.5,
        &mut config,
        |ui, config| {
            output::card(ui, model, &mut config.output);
            widgets::card(ui, |ui| {
                widgets::card_header(ui, icons::MONITOR, "Refresh rate", hmd.map(|h| h.descriptor.model.as_str()), |_| {});
                ui.add_space(10.0);
                let rates = refresh_rate(ui, model, &mut config.compositor.forced_refresh_hz);
                let text = match rates[..] {
                    [] => return,
                    [only] => format!("This headset only runs at {only} Hz."),
                    _ => "A higher rate is smoother, but leaves games less time for each frame.".to_owned(),
                };
                ui.add_space(6.0);
                ui.label(RichText::new(text).font(font::regular(12.5)).color(p.text_dim));
            });
            widgets::card(ui, |ui| {
                widgets::card_header(ui, icons::FRAME_CORNERS, "Render resolution", Some("Relative to what the headset recommends"), |_| {});
                ui.add_space(10.0);
                render_scale(ui, &mut config.compositor.render_scale);
                if let Some([w, h]) = eye_size(model, config.compositor.render_scale) {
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
            widgets::card(ui, |ui| {
                widgets::card_header(ui, icons::VIRTUAL_REALITY, "VR View", Some("With both eyes, in the window on this PC"), |_| {});
                ui.add_space(8.0);
                combine(ui, &mut vr_view);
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
                let mut smoothing = config.compositor.smoothing();
                widgets::setting_row(ui, "Motion smoothing", SMOOTHING_HELP, |ui| {
                    if smoothing_control(ui, "smoothing", &mut smoothing) {
                        config.compositor.set_smoothing(smoothing);
                    }
                });
                // Also for the apps that have it although it is off here.
                let own = config.applications.values().any(|p| p.smoothing(&config.compositor).is_some_and(|s| s != MotionSmoothing::Off));
                if smoothing != MotionSmoothing::Off || own {
                    widgets::setting_row(ui, "Smoothing strength", STRENGTH_HELP, |ui| {
                        ui.add(widgets::slider(&mut config.compositor.motion_smoothing_strength, SMOOTHING_STRENGTH_RANGE).percent())
                    });
                }
            });
            widgets::card(ui, |ui| {
                widgets::card_header(ui, icons::SPEEDOMETER, "Throttling", Some("Hold apps below the refresh rate"), |_| {});
                ui.add_space(8.0);
                let hz = refresh_hz(config, model);
                widgets::setting_row(ui, "Frame rate cap", FRAME_CAP_HELP, |ui| {
                    frame_cap_control(ui, "frame-cap", &mut config.compositor.frame_rate_cap, hz);
                });
                // A game's own cap counts in place of this one.
                let mut own: Vec<String> = config
                    .applications
                    .iter()
                    .filter_map(|(key, profile)| Some((key, profile.frame_rate_cap?)))
                    .map(|(key, cap)| format!("{key}: {}", frame_limit::name(frame_limit::refreshes_per_frame(cap, hz), hz)))
                    .collect();
                if !own.is_empty() {
                    own.sort();
                    let text = format!("Apps with a cap of their own, which counts in place of this one: {}.", own.join(", "));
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
                widgets::card_header(ui, icons::GAUGE, "Frame budget", Some("At the refresh rate the headset runs at"), |_| {});
                ui.add_space(8.0);
                let hz = refresh_hz(config, model);
                ui.horizontal(|ui| {
                    widgets::stat(ui, "Refresh", &format!("{hz:.0}"), "Hz", p.text_strong);
                    ui.add_space(24.0);
                    widgets::stat(ui, "Budget", &format!("{:.2}", 1000.0 / hz), "ms", p.text_strong);
                });
            });
        },
    );

    if vr_view != ctx.prefs.vr_view {
        ctx.prefs.vr_view = vr_view;
        ctx.actions.push(AppAction::SavePrefs);
    }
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

/// The size of one eye's image at this render resolution, in pixels.
pub(super) fn eye_size(model: &Model, scale: f32) -> Option<[f32; 2]> {
    full_size(model).map(|size| size.map(|side| (side as f32 * scale).round()))
}

/// The slider for the render resolution.
pub(super) fn render_scale(ui: &mut Ui, scale: &mut f32) {
    let mut percent = *scale * 100.0;
    if ui.add(widgets::slider(&mut percent, 50.0..=200.0).suffix("%").decimals(0).fill()).changed() {
        *scale = (percent / 100.0).clamp(0.1, 3.0);
    }
}

/// What motion smoothing does.
pub(super) const SMOOTHING_HELP: &str = "Moves the picture on when a game has no new frame. Late frames: only when one is missing. \
     Half rate: games draw every second frame. Edges of things that move fast can wobble.";
const STRENGTH_HELP: &str = "How much of a movement is made up for. Lower wobbles less and is less smooth.";
/// What fixed foveated rendering does, and where.
const FOVEATION_HELP: &str = "Draws the edges of the picture coarser, where the lenses blur anyway. Higher is faster and blurrier; 0% is off. \
     Only for Direct3D 11 games on NVIDIA GeForce GTX 16, RTX 20 and newer cards.";

pub(super) const FRAME_CAP_HELP: &str =
    "How often apps draw a new frame. In between, the headset shows the last one again, turned with your head, and moved on if motion smoothing is on.";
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

/// The refresh rate that frame limits are relative to: the one the picture
/// is really shown at.  Until the compositor has said it, the chosen one, else
/// the first the headset reports, else 90 Hz.
pub(super) fn refresh_hz(config: &RuntimeConfig, model: &Model) -> f32 {
    let usable = |hz: &f32| hz.is_finite() && *hz >= 10.0;
    if let Some(hz) = model.live.compositor.as_ref().map(|c| c.refresh_hz).filter(usable) {
        return hz;
    }
    if config.compositor.forced_refresh_hz > 0 {
        return config.compositor.forced_refresh_hz as f32;
    }
    model
        .devices
        .iter()
        .find(|d| d.descriptor.class == DeviceClass::HeadMountedDisplay)
        .and_then(|h| h.display_modes.first())
        .map(|m| m.refresh_hz())
        .filter(usable)
        .unwrap_or(90.0)
}

/// For how long the headset has run at another rate than the chosen one before
/// that is said, in seconds: changing it takes a moment.
const CHANGES_S: f64 = 3.0;

/// The rate the headset runs at while that isn't the one that is `shown` as
/// chosen: its own driver may not change it, or not before it starts again.
fn other_rate(ui: &Ui, model: &Model, shown: Option<u32>) -> Option<f32> {
    let running = model.live.compositor.as_ref().filter(|c| c.presenting && c.refresh_hz > 1.0).map(|c| c.refresh_hz);
    let other = running.zip(shown).filter(|(running, shown)| (running - *shown as f32).abs() > 1.0);
    let (id, now) = (Id::new("runs-at-another-rate"), ui.input(|i| i.time));
    ui.data_mut(|data| {
        let Some((running, shown)) = other else {
            data.remove::<(u32, f64)>(id);
            return None;
        };
        let since = data.get_temp::<(u32, f64)>(id).filter(|(rate, _)| *rate == shown).map_or(now, |(_, since)| since);
        data.insert_temp(id, (shown, since));
        (now - since >= CHANGES_S).then_some(running)
    })
}

/// A circle for each refresh rate that the headset has, or why there are
/// none.  Returns the rates.
pub(super) fn refresh_rate(ui: &mut Ui, model: &Model, chosen: &mut u32) -> Vec<u32> {
    let hmd = model.devices.iter().find(|d| d.descriptor.class == DeviceClass::HeadMountedDisplay);
    let rates = refresh_rate::offered(hmd.iter().flat_map(|h| &h.display_modes).map(|mode| mode.refresh_hz()));
    if rates.is_empty() {
        let text = if hmd.is_some() { "The headset doesn't say which refresh rates it has." } else { "Connect a headset to see its refresh rates." };
        ui.label(RichText::new(text).color(palette().text_dim));
        return rates;
    }
    let running = model.live.compositor.as_ref().map_or(0.0, |c| c.refresh_hz);
    let names: Vec<String> = rates.iter().map(|hz| format!("{hz} Hz")).collect();
    let options: Vec<(u32, &str)> = rates.iter().copied().zip(names.iter().map(String::as_str)).collect();
    if let Some(rate) = widgets::circles(ui, "refresh", &options, refresh_rate::current(&rates, *chosen, running)) {
        *chosen = rate;
    }
    if let Some(hz) = other_rate(ui, model, refresh_rate::current(&rates, *chosen, running)) {
        ui.add_space(4.0);
        ui.label(RichText::new(format!("It runs at {hz:.0} Hz now.")).font(font::regular(12.5)).color(palette().text_dim));
    }
    rates
}

/// The slider for a field-of-view fraction.
pub(super) fn field_of_view_slider(value: &mut f32) -> widgets::Slider<'_> {
    widgets::slider(value, *openvrx_config::FIELD_OF_VIEW_RANGE.start()..=*openvrx_config::FIELD_OF_VIEW_RANGE.end()).percent()
}

/// When motion smoothing makes pictures.  Returns whether that changed.
pub(super) fn smoothing_control(ui: &mut Ui, id_salt: impl std::hash::Hash, smoothing: &mut MotionSmoothing) -> bool {
    let before = *smoothing;
    widgets::segmented(ui, id_salt, smoothing, &MotionSmoothing::ALL.map(|s| (s, s.name())));
    *smoothing != before
}

/// The slider for a world scale; logarithmic, so 100% sits in the middle.
pub(super) fn world_scale_slider(value: &mut f32) -> widgets::Slider<'_> {
    widgets::slider(value, *openvrx_config::WORLD_SCALE_RANGE.start()..=*openvrx_config::WORLD_SCALE_RANGE.end()).logarithmic().percent()
}

/// The frame-rate cap control: the steps there are, and what the chosen one
/// does.  Returns whether the value changed.
pub(super) fn frame_cap_control(ui: &mut Ui, id_salt: impl std::hash::Hash, cap: &mut f32, hz: f32) -> bool {
    let before = frame_limit::refreshes_per_frame(*cap, hz);
    let mut refreshes = before;
    let mut steps = frame_limit::STEPS.to_vec();
    // One from the settings file, or from another refresh rate.
    if !steps.contains(&before) {
        steps.push(before);
    }
    let names: Vec<String> = steps.iter().map(|step| frame_limit::name(*step, hz)).collect();
    let options: Vec<(u32, &str)> = steps.iter().copied().zip(names.iter().map(String::as_str)).collect();
    ui.vertical(|ui| {
        widgets::chips(ui, id_salt, &mut refreshes, &options);
        if refreshes != before {
            *cap = frame_limit::limit_for(refreshes, hz);
        }
        ui.label(RichText::new(format!("{}.", frame_limit::explain(*cap, hz))).font(font::regular(12.5)).color(palette().text_dim));
    });
    refreshes != before
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn limits_go_by_the_rate_the_headset_runs_at() {
        use openvrx_core::device::DisplayMode;
        use openvrx_ipc::status::CompositorStatus;
        let mut config = RuntimeConfig::default();
        let mut model = Model::default();
        assert_eq!(refresh_hz(&config, &model), 90.0);
        let mut headset = crate::model::test_device(0, DeviceClass::HeadMountedDisplay);
        headset.display_modes = [80, 90, 120, 144].map(|hz| DisplayMode::new(1440, 1600, hz)).to_vec();
        model.devices.push(headset);
        model.live.compositor = Some(CompositorStatus { refresh_hz: 120.0, ..CompositorStatus::default() });
        assert_eq!(refresh_hz(&config, &model), 120.0, "not the slowest it can do");
        // A rate that is chosen, but that the headset doesn't have.
        config.compositor.forced_refresh_hz = 165;
        assert_eq!(refresh_hz(&config, &model), 120.0);
        // 0 is no display.
        model.live.compositor = Some(CompositorStatus::default());
        assert_eq!(refresh_hz(&config, &model), 165.0);
    }
}
