//! Camera: the headset's camera in the headset, like SteamVR's camera
//! settings.  The camera is the driver's: without a driver that has one
//! this page says so and shows nothing else as working.

use std::ops::RangeInclusive;

use egui::Ui;
use openvrx_brand::icons;
use openvrx_brand::theme::Tone;
use openvrx_brand::widgets::{self, Btn};
use openvrx_config::camera::{
    BRIGHTNESS_RANGE, CONTRAST_RANGE, FRAME_RATES, OPACITY_RANGE, PANEL_DISTANCE_RANGE, PANEL_WIDTH_RANGE, ROOM_DISTANCE_RANGE,
    SATURATION_RANGE, USUAL_ROOM_DISTANCE,
};
use openvrx_config::{CameraConfig, CameraEyes, CameraView};
use openvrx_ipc::protocol::CameraStatus;

use super::{runtime_required, two_columns, PageCtx};
use crate::app::{AppAction, WindowKind};
use crate::backend::Command;

/// The buttons in the page header.
pub fn header(ui: &mut Ui, ctx: &mut PageCtx<'_>) {
    let status = ctx.model.live.camera.as_ref().and_then(|c| c.as_ref().ok()).cloned();
    let usable = ctx.model.connected() && status.as_ref().is_some_and(|s| s.present && s.allowed);
    let shown = status.as_ref().is_some_and(|s| s.shown);
    let (text, icon) = if shown { ("Hide in headset", icons::EYE_SLASH) } else { ("Show in headset", icons::VIDEO_CAMERA) };
    if ui.add_enabled(usable, Btn::secondary(text).icon(icon)).clicked() {
        ctx.send(Command::ShowCamera(!shown));
    }
    let window = Btn::secondary("Show in a window").icon(icons::MONITOR);
    if ui.add(window).on_hover_text("On this PC's screen. The camera is on while the window can be seen.").clicked() {
        ctx.actions.push(AppAction::Open(WindowKind::Camera));
    }
}

pub fn show(ui: &mut Ui, ctx: &mut PageCtx<'_>) {
    if runtime_required(ui, ctx, "the camera's settings") {
        return;
    }
    status_card(ui, ctx.model.live.camera.as_ref());
    ui.add_space(8.0);
    let Some(mut config) = ctx.config() else { return };
    let before = config.camera.clone();
    two_columns(ui, 0.5, &mut config.camera, use_card, look_card);
    if config.camera != before {
        ctx.set_config(config);
    }
}

/// What the runtime says about the camera.
fn status_card(ui: &mut Ui, camera: Option<&Result<CameraStatus, String>>) {
    widgets::card(ui, |ui| {
        widgets::card_header(ui, icons::VIDEO_CAMERA, "Headset camera", Some("The camera of the headset's driver, as SteamVR shows it"), |_| {});
        ui.add_space(4.0);
        let status = match camera {
            None => {
                widgets::callout(ui, icons::HOURGLASS, Tone::Neutral, "Asking the runtime…");
                return;
            }
            Some(Err(message)) => {
                widgets::callout(ui, icons::WARNING, Tone::Warn, &format!("The runtime can't tell: {message}"));
                return;
            }
            Some(Ok(status)) => status,
        };
        if !status.present {
            let text = status.problem.as_deref().unwrap_or(
                "The headset's driver offers no camera, or no headset is connected. The camera shows up here once a driver that has one is running.",
            );
            widgets::callout(ui, icons::INFO, Tone::Info, text);
            return;
        }
        let (text, tone) = match (status.allowed, status.shown, status.streaming, &status.problem) {
            (false, ..) => ("Switched off below", Tone::Neutral),
            (_, _, _, Some(_)) => ("Can't be used", Tone::Bad),
            (_, true, true, _) => ("Shown in the headset", Tone::Ok),
            (_, _, true, _) => ("Running", Tone::Accent),
            (_, true, false, _) => ("Starting", Tone::Warn),
            _ => ("Off", Tone::Neutral),
        };
        widgets::setting_row(ui, "Camera", "", |ui| widgets::status_pill(ui, text, tone, status.streaming));
        if let Some(problem) = &status.problem {
            widgets::callout(ui, icons::WARNING, Tone::Bad, problem);
        }
        if status.streaming {
            let size = status.size.map_or_else(|| "—".into(), |[w, h]| format!("{w} × {h}"));
            widgets::kv(ui, "Pictures", format!("{size}, {:.0} a second", status.rate));
            widgets::kv(ui, "Format", status.format.clone().unwrap_or_default());
        }
        let cameras = match status.cameras {
            0 => "Not known yet".to_owned(),
            1 => "One".to_owned(),
            2 => "Two".to_owned(),
            n => n.to_string(),
        };
        widgets::kv(ui, "Cameras", cameras);
        if status.streaming && !status.knows_view {
            widgets::callout(
                ui,
                icons::INFO,
                Tone::Info,
                "The driver doesn't say what the camera sees, so it is shown on a screen in front of you instead of all around.",
            );
        }
    });
}

fn percent(ui: &mut Ui, title: &str, detail: &str, value: &mut f32, range: RangeInclusive<f32>) {
    widgets::setting_row(ui, title, detail, |ui| ui.add(widgets::slider(value, range).percent()));
}

fn metres(ui: &mut Ui, title: &str, detail: &str, value: &mut f32, range: RangeInclusive<f32>) {
    widgets::setting_row(ui, title, detail, |ui| ui.add(widgets::slider(value, range).suffix(" m").decimals(2)));
}

/// When the camera is used.
fn use_card(ui: &mut Ui, camera: &mut CameraConfig) {
    widgets::card(ui, |ui| {
        widgets::card_header(ui, icons::TOGGLE_RIGHT, "Use", Some("When the camera shows"), |ui| {
            if *camera != CameraConfig::default() && ui.add(Btn::ghost("Reset").small()).clicked() {
                *camera = CameraConfig::default();
            }
        });
        ui.add_space(4.0);
        widgets::setting_row(ui, "Enable the camera", "Off, nothing turns it on, not even the window on the desktop", |ui| {
            widgets::toggle(ui, &mut camera.enabled)
        });
        ui.add_enabled_ui(camera.enabled, |ui| {
            widgets::setting_row(ui, "Double-click the system button", "Shows or hides it; one click still opens the dashboard", |ui| {
                widgets::toggle(ui, &mut camera.double_click)
            });
            if camera.double_click {
                widgets::callout(
                    ui,
                    icons::INFO,
                    Tone::Info,
                    "With a camera, one click opens the dashboard a moment later, once a second click can't come any more.",
                );
            }
            widgets::setting_row(ui, "Behind the dashboard", "Shows the room while the dashboard is open", |ui| {
                widgets::toggle(ui, &mut camera.in_dashboard)
            });
            widgets::setting_row(ui, "Near the boundary", "Fades in as you come close to the edge of the play area", |ui| {
                widgets::toggle(ui, &mut camera.near_boundary)
            });
            let mut rates: Vec<(u32, String)> = vec![(0, "Driver's".to_owned())];
            rates.extend(FRAME_RATES.iter().map(|r| (*r, format!("{r} Hz"))));
            let options: Vec<(u32, &str)> = rates.iter().map(|(r, label)| (*r, label.as_str())).collect();
            widgets::setting_row(ui, "Frame rate", "The camera may keep its own", |ui| {
                widgets::segmented(ui, "camera-rate", &mut camera.frame_rate, &options)
            });
            widgets::setting_row(ui, "Automatic exposure", "Let the camera adjust to the light", |ui| {
                widgets::toggle(ui, &mut camera.auto_exposure)
            });
        });
    });
}

/// How far away the walls and things of the room are taken to be.
fn room_distance(ui: &mut Ui, distance: &mut f32) {
    let mut chosen = *distance != 0.0;
    let detail = "How far away walls and things are taken to be; the floor is where it is anyway";
    widgets::setting_row(ui, "Distance of the room", detail, |ui| {
        let changed = widgets::segmented(ui, "camera-room", &mut chosen, &[(false, "Automatic"), (true, "Chosen")]);
        if chosen != (*distance != 0.0) {
            *distance = if chosen { USUAL_ROOM_DISTANCE } else { 0.0 };
        }
        changed
    });
    if chosen {
        metres(ui, "Walls and things", "Change it until things look as far away as they are", distance, ROOM_DISTANCE_RANGE);
    }
}

/// How the camera looks.
fn look_card(ui: &mut Ui, camera: &mut CameraConfig) {
    widgets::card(ui, |ui| {
        widgets::card_header(ui, icons::PAINT_BRUSH, "Look", Some("How the room appears"), |_| {});
        ui.add_space(4.0);
        ui.add_enabled_ui(camera.enabled, |ui| {
            let views = [(CameraView::Full, "All around"), (CameraView::Panel, "On a screen")];
            widgets::setting_row(ui, "Show it", "All around, everything is where it really is, like in SteamVR's room view", |ui| {
                widgets::segmented(ui, "camera-view", &mut camera.view, &views)
            });
            let eyes = [(CameraEyes::Both, "Each its own"), (CameraEyes::Left, "Left camera"), (CameraEyes::Right, "Right camera")];
            widgets::setting_row(ui, "Eyes", "For headsets with two cameras", |ui| {
                widgets::segmented(ui, "camera-eyes", &mut camera.eyes, &eyes)
            });
            if camera.view == CameraView::Full {
                room_distance(ui, &mut camera.room_distance);
            }
            percent(ui, "Opacity", "Below 100% the game shows through", &mut camera.opacity, OPACITY_RANGE);
            percent(ui, "Brightness", "", &mut camera.brightness, BRIGHTNESS_RANGE);
            percent(ui, "Contrast", "", &mut camera.contrast, CONTRAST_RANGE);
            percent(ui, "Color", "0% is black and white", &mut camera.saturation, SATURATION_RANGE);
            if camera.view == CameraView::Panel {
                metres(ui, "Screen distance", "", &mut camera.panel_distance, PANEL_DISTANCE_RANGE);
                metres(ui, "Screen width", "", &mut camera.panel_width, PANEL_WIDTH_RANGE);
                widgets::setting_row(ui, "Screen follows your head", "Otherwise it stays where it appeared", |ui| {
                    widgets::toggle(ui, &mut camera.panel_follows_head)
                });
            }
        });
    });
}
