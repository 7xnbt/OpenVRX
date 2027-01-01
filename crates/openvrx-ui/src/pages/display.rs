//! Video: where the picture goes, refresh rate, render resolution, what
//! happens to late frames, and the picture's colours.

use egui::{Id, Ui};
use openvrx_brand::icons;
use openvrx_brand::widgets;
use openvrx_config::color::{BRIGHTNESS_RANGE, CONTRAST_RANGE, GAMMA_RANGE, SATURATION_RANGE, TINT_RANGE, WARMTH_RANGE};
use openvrx_config::{
    frame_limit, refresh_rate, ColorConfig, ColorLook, CompositorConfig, MotionSmoothing, RuntimeConfig, SMOOTHING_STRENGTH_RANGE,
};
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
        let why = ctx.model.config_error.as_deref().unwrap_or("One moment…");
        widgets::card(ui, |ui| widgets::empty_state(ui, icons::MONITOR, "Settings unavailable", why));
        return;
    };
    let before = config.clone();
    let model = ctx.model;
    let mut vr_view = ctx.prefs.vr_view.clone();

    two_columns(
        ui,
        0.5,
        &mut config,
        |ui, config| {
            widgets::card(ui, |ui| {
                widgets::card_header(ui, icons::MONITOR, "Picture", None, |_| {});
                output::problems(ui, model, &config.output);
                refresh_rate_row(ui, model, &mut config.compositor.forced_refresh_hz);
                render_scale_row(ui, model, &mut config.compositor.render_scale);
                widgets::more(ui, "video-picture", |ui| {
                    widgets::setting_row_hint(ui, "Fixed foveated rendering", "Blurs the edges a little to run faster", FOVEATION_HINT, |ui| {
                        ui.add(widgets::slider(&mut config.compositor.fixed_foveated, 0.0..=1.0).percent());
                    });
                    output::choice(ui, &mut config.output);
                    output::facts(ui, model, refresh_hz(config, model));
                });
            });
            widgets::card(ui, |ui| {
                widgets::card_header(ui, icons::BINOCULARS, "View", None, |_| {});
                widgets::setting_row(ui, "Eye distance (IPD)", "Automatic uses what the headset measures", |ui| {
                    widgets::segmented(ui, "ipd-adjustment", &mut config.ipd.manual, &[(false, "Automatic"), (true, "Manual")]);
                });
                if config.ipd.manual {
                    widgets::setting_row_hint(ui, "Distance", "Far from your own, it can strain your eyes", IPD_OVERRIDE_HINT, |ui| {
                        ui.add(ipd_slider(&mut config.ipd.millimetres));
                    });
                }
                widgets::setting_row_hint(ui, "Field of view", FIELD_OF_VIEW_HELP, PER_APP, |ui| {
                    ui.add(field_of_view_slider(&mut config.compositor.field_of_view));
                });
                widgets::setting_row_hint(ui, "World scale", WORLD_SCALE_HELP, PER_APP, |ui| {
                    ui.add(world_scale_slider(&mut config.compositor.world_scale));
                });
                combine(ui, &mut vr_view);
            });
        },
        |ui, config| {
            widgets::card(ui, |ui| {
                widgets::card_header(ui, icons::TIMER, "Smoothness", None, |_| {});
                let smoothing = smoothing_row(ui, &mut config.compositor);
                // Also for the apps that have it although it is off here.
                let own = config.applications.values().any(|p| p.smoothing(&config.compositor).is_some_and(|s| s != MotionSmoothing::Off));
                if smoothing != MotionSmoothing::Off || own {
                    widgets::setting_row(ui, "Smoothing strength", "Lower wobbles less, higher is smoother", |ui| {
                        ui.add(widgets::slider(&mut config.compositor.motion_smoothing_strength, SMOOTHING_STRENGTH_RANGE).percent())
                    });
                }
                frame_limit_rows(ui, config, model);
                widgets::more(ui, "video-smoothness", |ui| {
                    widgets::setting_row(ui, "Smooth late frames", REPROJECTION_HELP, |ui| {
                        widgets::toggle(ui, &mut config.compositor.asynchronous_reprojection);
                    });
                    widgets::setting_row(ui, "Fade out when a game hangs", "Shows your surroundings until it goes on", |ui| {
                        widgets::toggle(ui, &mut config.compositor.fade_on_hang);
                    });
                });
            });
            color_card(ui, &mut config.compositor.color);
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

/// The colours of the whole picture, in the headset and in the VR View.
fn color_card(ui: &mut Ui, color: &mut ColorConfig) {
    widgets::card(ui, |ui| {
        widgets::card_header(ui, icons::PALETTE, "Color", None, |ui| {
            if !color.is_neutral() && ui.add(widgets::Btn::ghost("Reset").small()).clicked() {
                *color = ColorConfig::NEUTRAL;
            }
        });
        let mut look = ColorLook::of(color);
        if widgets::chips(ui, "color-look", &mut look, &ColorLook::ALL.map(|look| (Some(look), look.label()))).changed() {
            *color = look.map_or(*color, ColorLook::config);
        }
        let row = |ui: &mut Ui, title: &str, detail: &str, value: &mut f32, range| {
            widgets::setting_row(ui, title, detail, |ui| ui.add(widgets::slider(value, range).percent()));
        };
        row(ui, "Brightness", "", &mut color.brightness, BRIGHTNESS_RANGE);
        row(ui, "Contrast", "", &mut color.contrast, CONTRAST_RANGE);
        row(ui, "Saturation", "0% is black and white", &mut color.saturation, SATURATION_RANGE);
        row(ui, "Warmth", "Lower is cooler, higher is warmer", &mut color.warmth, WARMTH_RANGE);
        widgets::more(ui, "video-color", |ui| {
            row(ui, "Gamma", "Higher shows more in the dark", &mut color.gamma, GAMMA_RANGE);
            row(ui, "Tint", "Lower is greener, higher is pinker", &mut color.tint, TINT_RANGE);
        });
    });
}

/// The line with a circle for each refresh rate.
pub(super) fn refresh_rate_row(ui: &mut Ui, model: &Model, chosen: &mut u32) {
    widgets::setting_row_hint(ui, "Refresh rate", "", "Higher is smoother, but leaves games less time for each picture", |ui| {
        refresh_rate(ui, model, chosen);
    });
}

/// The line for the render resolution, with what it comes to.
pub(super) fn render_scale_row(ui: &mut Ui, model: &Model, scale: &mut f32) {
    let pixels = eye_size(model, *scale).map(|[w, h]| format!("{w:.0} × {h:.0} pixels per eye")).unwrap_or_default();
    widgets::setting_row_hint(ui, "Render resolution", &pixels, "Higher is sharper, but slower. 100% is what the headset asks for", |ui| {
        render_scale(ui, scale);
    });
}

/// The line for motion smoothing.  Returns the choice.
pub(super) fn smoothing_row(ui: &mut Ui, compositor: &mut CompositorConfig) -> MotionSmoothing {
    let mut smoothing = compositor.smoothing();
    widgets::setting_row_hint(ui, "Motion smoothing", "Fills in when a game is too slow", SMOOTHING_HINT, |ui| {
        if smoothing_control(ui, "smoothing", &mut smoothing) {
            compositor.set_smoothing(smoothing);
        }
    });
    smoothing
}

/// The line for the frame rate limit, and the apps that have their own.
fn frame_limit_rows(ui: &mut Ui, config: &mut RuntimeConfig, model: &Model) {
    let hz = refresh_hz(config, model);
    let does = frame_limit::explain(config.compositor.frame_rate_cap, hz);
    widgets::setting_row_hint(ui, "Frame rate limit", &does, FRAME_LIMIT_HINT, |ui| {
        frame_cap_control(ui, "frame-cap", &mut config.compositor.frame_rate_cap, hz);
    });
    // A game's own limit counts in place of this one.
    let mut own: Vec<String> = config
        .applications
        .iter()
        .filter_map(|(key, profile)| Some((key, profile.frame_rate_cap?)))
        .map(|(key, cap)| format!("{key}: {}", frame_limit::name(frame_limit::refreshes_per_frame(cap, hz), hz)))
        .collect();
    if own.is_empty() {
        return;
    }
    own.sort();
    let title = if own.len() == 1 { "1 app has its own limit".to_owned() } else { format!("{} apps have their own limit", own.len()) };
    widgets::setting_row_hint(ui, &title, "", &own.join("\n"), |ui| {
        if ui.add(widgets::Btn::secondary("Use this one for all")).clicked() {
            config.applications.values_mut().for_each(|profile| profile.frame_rate_cap = None);
        }
    });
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

/// What the choices of motion smoothing are.
pub(super) const SMOOTHING_HINT: &str = "Late frames: only when a picture is missing. Half rate: games draw every second picture, \
                                         which is easier for the PC. \
                                         Things that move fast can wobble at their edges.";
/// What fixed foveated rendering needs.
const FOVEATION_HINT: &str = if cfg!(windows) {
    "0% is off. Works in Direct3D 11 games on NVIDIA GeForce GTX 16, RTX 20 and newer cards."
} else {
    "This does nothing on Linux so far."
};
pub(super) const REPROJECTION_HELP: &str = "Keeps the view steady when a picture comes late";
pub(super) const FRAME_LIMIT_HINT: &str = "Games draw fewer pictures, which is easier for the PC. In between, the last one follows your head.";
pub(super) const FIELD_OF_VIEW_HELP: &str = "Lower runs faster, with dark edges";
pub(super) const WORLD_SCALE_HELP: &str = "Higher makes everything look bigger";
const PER_APP: &str = "Each app can have its own value on the Apps page";
const IPD_OVERRIDE_HINT: &str = "Moves where the picture is drawn, not the lenses. It also changes how big the world looks. \
                                 A few games only read it when they start.";

/// The IPD override in millimetres, in tenths.
fn ipd_slider(value: &mut f32) -> widgets::Slider<'_> {
    let range = openvrx_config::ipd::MILLIMETRES_RANGE;
    widgets::slider(value, *range.start()..=*range.end()).step_by(0.1).decimals(1).suffix(" mm").fill()
}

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
/// none.
fn refresh_rate(ui: &mut Ui, model: &Model, chosen: &mut u32) {
    let hmd = model.devices.iter().find(|d| d.descriptor.class == DeviceClass::HeadMountedDisplay);
    let rates = refresh_rate::offered(hmd.iter().flat_map(|h| &h.display_modes).map(|mode| mode.refresh_hz()));
    if rates.is_empty() {
        widgets::note(ui, if hmd.is_some() { "The headset doesn't say which it has" } else { "Connect a headset to choose" });
        return;
    }
    let running = model.live.compositor.as_ref().map_or(0.0, |c| c.refresh_hz);
    let names: Vec<String> = rates.iter().map(|hz| format!("{hz} Hz")).collect();
    let options: Vec<(u32, &str)> = rates.iter().copied().zip(names.iter().map(String::as_str)).collect();
    if let Some(rate) = widgets::circles(ui, "refresh", &options, refresh_rate::current(&rates, *chosen, running)) {
        *chosen = rate;
    }
    if let Some(hz) = other_rate(ui, model, refresh_rate::current(&rates, *chosen, running)) {
        widgets::note(ui, format!("It runs at {hz:.0} Hz now."));
    }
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

/// The list of the frame rate limits there are.
pub(super) fn frame_cap_control(ui: &mut Ui, id_salt: impl std::hash::Hash, cap: &mut f32, hz: f32) {
    let mut refreshes = frame_limit::refreshes_per_frame(*cap, hz);
    let mut steps = frame_limit::STEPS.to_vec();
    // One from the settings file, or from another refresh rate.
    if !steps.contains(&refreshes) {
        steps.push(refreshes);
    }
    let names: Vec<String> = steps.iter().map(|step| frame_limit::name(*step, hz)).collect();
    let options: Vec<(u32, &str)> = steps.iter().copied().zip(names.iter().map(String::as_str)).collect();
    if widgets::dropdown(ui, id_salt, &mut refreshes, &options) {
        *cap = frame_limit::limit_for(refreshes, hz);
    }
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
