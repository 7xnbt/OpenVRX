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
    if ui.add(window).on_hover_text("The camera is on while the window is open").clicked() {
        ctx.actions.push(AppAction::Open(WindowKind::Camera));
    }
}

pub fn show(ui: &mut Ui, ctx: &mut PageCtx<'_>) {
    if runtime_required(ui, ctx, "the camera's settings") {
        return;
    }
    let Some(mut config) = ctx.config() else { return };
    let before = config.camera.clone();
    let status = ctx.model.live.camera.as_ref();
    two_columns(ui, 0.5, &mut config.camera, |ui, camera| use_card(ui, status, camera), look_card);
    if config.camera != before {
        ctx.set_config(config);
    }
}

/// What keeps the camera from being shown, or shows it in another way.
fn problems(ui: &mut Ui, camera: Option<&Result<CameraStatus, String>>) {
    let status = match camera {
        None => {
            widgets::note(ui, "One moment…");
            return;
        }
        Some(Err(message)) => {
            widgets::callout(ui, icons::WARNING, Tone::Warn, &format!("The camera can't be asked: {message}"));
            return;
        }
        Some(Ok(status)) => status,
    };
    if !status.present {
        let text = status.problem.as_deref().unwrap_or("No camera was found. Connect a headset that has one.");
        widgets::callout(ui, icons::INFO, Tone::Info, text);
        return;
    }
    if let Some(problem) = &status.problem {
        widgets::callout(ui, icons::WARNING, Tone::Bad, problem);
    }
    if status.streaming && !status.knows_view {
        widgets::callout(ui, icons::INFO, Tone::Info, "This camera can only be shown on a screen in front of you.");
    }
}

/// How the camera is doing, beside the title of the card.
fn state(ui: &mut Ui, status: &CameraStatus) {
    if !status.present {
        return;
    }
    let (text, tone) = match (status.allowed, status.shown, status.streaming, &status.problem) {
        (_, _, _, Some(_)) => ("Can't be used", Tone::Bad),
        (false, ..) => return,
        (_, true, true, _) => ("Shown in the headset", Tone::Ok),
        (_, _, true, _) => ("On", Tone::Accent),
        (_, true, false, _) => ("Starting", Tone::Warn),
        _ => return,
    };
    let pill = widgets::status_pill(ui, text, tone, status.streaming);
    if status.streaming {
        let size = status.size.map_or_else(|| "—".into(), |[w, h]| format!("{w} × {h}"));
        let count = if status.cameras == 2 { "Two cameras" } else { "One camera" };
        let format = status.format.as_deref().unwrap_or("unknown format");
        pill.on_hover_text(format!("{count}, {size}, {:.0} pictures a second, {format}", status.rate));
    }
}

fn percent(ui: &mut Ui, title: &str, detail: &str, value: &mut f32, range: RangeInclusive<f32>) {
    widgets::setting_row(ui, title, detail, |ui| ui.add(widgets::slider(value, range).percent()));
}

fn metres(ui: &mut Ui, title: &str, detail: &str, value: &mut f32, range: RangeInclusive<f32>) {
    widgets::setting_row(ui, title, detail, |ui| ui.add(widgets::slider(value, range).suffix(" m").decimals(2)));
}

/// When the camera is used.
fn use_card(ui: &mut Ui, status: Option<&Result<CameraStatus, String>>, camera: &mut CameraConfig) {
    widgets::card(ui, |ui| {
        widgets::card_header(ui, icons::VIDEO_CAMERA, "Camera", None, |ui| {
            if *camera != CameraConfig::default() && ui.add(Btn::ghost("Reset").small()).clicked() {
                *camera = CameraConfig::default();
            }
            if let Some(Ok(status)) = status {
                state(ui, status);
            }
        });
        problems(ui, status);
        widgets::setting_row(ui, "Use the camera", "", |ui| widgets::toggle(ui, &mut camera.enabled));
        ui.add_enabled_ui(camera.enabled, |ui| {
            let hint = "One click still opens the dashboard, a moment later than usual";
            widgets::setting_row_hint(ui, "Show with a double-click", "Of the system button", hint, |ui| {
                widgets::toggle(ui, &mut camera.double_click)
            });
            widgets::setting_row(ui, "Behind the dashboard", "", |ui| widgets::toggle(ui, &mut camera.in_dashboard));
            widgets::setting_row(ui, "Near the boundary", "Fades in when you come close to the edge", |ui| {
                widgets::toggle(ui, &mut camera.near_boundary)
            });
        });
    });
}

/// How far away the walls and things of the room are taken to be.
fn room_distance(ui: &mut Ui, distance: &mut f32) {
    let mut chosen = *distance != 0.0;
    widgets::setting_row(ui, "Room distance", "How far away your walls and things are", |ui| {
        let changed = widgets::segmented(ui, "camera-room", &mut chosen, &[(false, "Automatic"), (true, "Chosen")]);
        if chosen != (*distance != 0.0) {
            *distance = if chosen { USUAL_ROOM_DISTANCE } else { 0.0 };
        }
        changed
    });
    if chosen {
        metres(ui, "Distance", "Change it until things look right", distance, ROOM_DISTANCE_RANGE);
    }
}

/// How the camera looks.
fn look_card(ui: &mut Ui, camera: &mut CameraConfig) {
    widgets::card(ui, |ui| {
        widgets::card_header(ui, icons::PAINT_BRUSH, "Look", None, |_| {});
        ui.add_enabled_ui(camera.enabled, |ui| {
            let views = [(CameraView::Full, "All around"), (CameraView::Panel, "On a screen")];
            widgets::setting_row(ui, "View", "", |ui| widgets::segmented(ui, "camera-view", &mut camera.view, &views));
            if camera.view == CameraView::Panel {
                metres(ui, "Screen distance", "", &mut camera.panel_distance, PANEL_DISTANCE_RANGE);
                metres(ui, "Screen width", "", &mut camera.panel_width, PANEL_WIDTH_RANGE);
                widgets::setting_row(ui, "Screen follows your head", "", |ui| widgets::toggle(ui, &mut camera.panel_follows_head));
            }
            percent(ui, "Opacity", "Lower lets the game show through", &mut camera.opacity, OPACITY_RANGE);
            widgets::more(ui, "camera-look", |ui| {
                if camera.view == CameraView::Full {
                    room_distance(ui, &mut camera.room_distance);
                }
                let mut eyes = camera.eyes;
                let cameras = [(CameraEyes::Both, "Both cameras"), (CameraEyes::Left, "Left camera only"), (CameraEyes::Right, "Right camera only")];
                widgets::setting_row(ui, "Eyes", "For headsets with two cameras", |ui| widgets::dropdown(ui, "camera-eyes", &mut eyes, &cameras));
                camera.eyes = eyes;
                percent(ui, "Brightness", "", &mut camera.brightness, BRIGHTNESS_RANGE);
                percent(ui, "Contrast", "", &mut camera.contrast, CONTRAST_RANGE);
                percent(ui, "Color", "0% is black and white", &mut camera.saturation, SATURATION_RANGE);
                widgets::setting_row(ui, "Automatic exposure", "Adjusts to the light in the room", |ui| {
                    widgets::toggle(ui, &mut camera.auto_exposure)
                });
                let mut rates: Vec<(u32, String)> = vec![(0, "Automatic".to_owned())];
                rates.extend(FRAME_RATES.iter().map(|r| (*r, format!("{r} Hz"))));
                let options: Vec<(u32, &str)> = rates.iter().map(|(r, label)| (*r, label.as_str())).collect();
                widgets::setting_row(ui, "Frame rate", "Some cameras keep their own", |ui| {
                    widgets::dropdown(ui, "camera-rate", &mut camera.frame_rate, &options)
                });
            });
        });
    });
}
