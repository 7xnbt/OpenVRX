//! Changing a play area by hand, one thing at a time: what the steps set up,
//! moved, turned, or measured again without going through all of them.

use egui::{vec2, Align, Layout, RichText, Ui};
use openvrx_brand::icons;
use openvrx_brand::theme::{font, palette, Tone};
use openvrx_brand::widgets::{self, Btn};
use openvrx_core::device::DeviceClass;
use openvrx_room_setup::{is_roomy, size_text, CalibrationQuality, RoomSetup, TrackingOriginMode, STATIONARY_RADII_M, TOO_CLOSE_TO_CENTER};

use super::floor::{self, Purpose};
use super::{change_now, head, small_note};
use crate::model::display_name;
use crate::pages::PageCtx;

/// Everything that can be changed.
pub fn cards(ui: &mut Ui, ctx: &mut PageCtx<'_>, room: &mut RoomSetup) {
    floor_card(ui, ctx, room);
    // Without one there is nothing to size or to turn.
    if room.has_play_area() {
        play_area_card(ui, ctx, room);
    }
}

fn play_area_card(ui: &mut Ui, ctx: &mut PageCtx<'_>, room: &mut RoomSetup) {
    let p = palette();
    let head = head(ctx);
    let stationary = room.stationary_radius();
    let drawn = room.chaperone.len() >= 3 && stationary.is_none();
    widgets::card(ui, |ui| {
        widgets::card_header(ui, icons::BOUNDING_BOX, "Play area", Some("The rectangle apps treat as your space"), |_| {});
        ui.add_space(10.0);
        let kind = if is_roomy(room.play_area_size) { "enough to walk around" } else { "for standing or sitting" };
        ui.label(RichText::new(format!("{}, {kind}", size_text(room.play_area_size))).color(p.text));
        if !room.play_area_fits() {
            ui.add_space(4.0);
            widgets::callout(ui, icons::WARNING_CIRCLE, Tone::Warn, "It reaches past your boundary. Fit it, or make it smaller.");
        }
        ui.add_space(6.0);
        ui.horizontal_wrapped(|ui| {
            if drawn && ui.add(Btn::secondary("Fit into boundary").small()).on_hover_text("The largest rectangle that fits").clicked() {
                room.fit_play_area();
            }
            let missing = "Needs a tracked headset.";
            let r = ui.add_enabled(head.is_some(), Btn::secondary("Center on headset").icon(icons::CROSSHAIR).small());
            let clicked = r.on_disabled_hover_text(missing).on_hover_text("The middle under the headset, the front where it looks").clicked();
            if clicked && head.is_some_and(|(place, yaw)| !room.center_on(place, yaw)) {
                ctx.notify(Tone::Warn, "The play area wasn't centered", TOO_CLOSE_TO_CENTER);
            }
            let r = ui.add_enabled(head.is_some(), Btn::secondary("Front where headset looks").small());
            if r.on_disabled_hover_text(missing).on_hover_text("The middle stays where it is").clicked() {
                if let Some((_, yaw)) = head {
                    room.turn_front(yaw);
                }
            }
        });
        ui.add_space(8.0);
        let before = room.clone();
        let mut radius = stationary;
        if let Some(radius) = &mut radius {
            slider_row(ui, "Radius", radius, STATIONARY_RADII_M, " m", 1);
        } else {
            slider_row(ui, "Width", &mut room.play_area_size.x, 0.5..=10.0, " m", 2);
            slider_row(ui, "Depth", &mut room.play_area_size.y, 0.5..=10.0, " m", 2);
        }
        let mut deg = room.play_area_yaw.to_degrees();
        if slider_row(ui, "Turned", &mut deg, -180.0..=180.0, "°", 0) {
            room.play_area_yaw = deg.to_radians();
        }
        slider_row(ui, "Sideways", &mut room.play_area_center.x, -5.0..=5.0, " m", 2);
        slider_row(ui, "Lengthwise", &mut room.play_area_center.z, -5.0..=5.0, " m", 2);
        if let Some(radius) = radius.filter(|_| *room != before || radius != stationary) {
            // The circle goes along with what is in it.
            let (center, yaw, floor) = (room.play_area_center, room.play_area_yaw, room.floor_height.unwrap_or(0.0));
            room.make_stationary(center, yaw, radius, floor, room.calibration_quality);
        }
        if room.has_play_area() {
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                let help = "The boundary becomes the edge of this rectangle";
                if drawn && ui.add(Btn::ghost("Remove what was drawn").small()).on_hover_text(help).clicked() {
                    room.chaperone.clear();
                }
                let help = "Later changes of the rectangle no longer move the boundary";
                if room.chaperone.is_empty() && ui.add(Btn::ghost("Keep its edge as boundary").small()).on_hover_text(help).clicked() {
                    room.chaperone = room.play_area_corners().to_vec();
                }
            });
        }
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.label(RichText::new("Used for").color(p.text_dim));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                widgets::segmented(
                    ui,
                    "origin-mode",
                    &mut room.origin_mode,
                    &[(TrackingOriginMode::Standing, "Standing"), (TrackingOriginMode::Seated, "Seated")],
                );
            });
        });
    });
}

fn slider_row(ui: &mut Ui, label: &str, value: &mut f32, range: std::ops::RangeInclusive<f32>, suffix: &str, decimals: usize) -> bool {
    let p = palette();
    let mut changed = false;
    ui.horizontal(|ui| {
        ui.allocate_ui_with_layout(vec2(font::grown(78.0), font::grown(20.0)), egui::Layout::left_to_right(egui::Align::Center), |ui| {
            ui.set_width(font::grown(78.0));
            ui.add(egui::Label::new(RichText::new(label).color(p.text_dim)).truncate());
        });
        changed = ui.add(widgets::slider(value, range).suffix(suffix).decimals(decimals).fill()).changed();
    });
    changed
}

fn floor_card(ui: &mut Ui, ctx: &mut PageCtx<'_>, room: &mut RoomSetup) {
    let p = palette();
    let candidates: Vec<(u32, String)> = ctx
        .model
        .devices
        .iter()
        .filter(|d| matches!(d.descriptor.class, DeviceClass::Controller | DeviceClass::GenericTracker) && d.pose.result.is_valid())
        .map(|d| (d.descriptor.id.0, display_name(d)))
        .collect();
    widgets::card(ui, |ui| {
        widgets::card_header(ui, icons::RULER, "Floor", Some("How high the ground is for apps"), |ui| {
            let (label, tone) = match room.calibration_quality {
                CalibrationQuality::Uncalibrated => ("Not measured", Tone::Warn),
                CalibrationQuality::Rough => ("Rough", Tone::Info),
                CalibrationQuality::Good => ("Measured", Tone::Ok),
                CalibrationQuality::RoomScale => ("Measured", Tone::Ok),
            };
            widgets::pill(ui, label, tone);
        });
        ui.add_space(10.0);
        if !room.has_play_area() {
            ui.label(RichText::new("Measure the floor first. You get a small circle around you, and can change everything about it then.").color(p.text));
            ui.add_space(6.0);
        }
        // Without a play area there is nothing it could be the floor of.
        if let Some(height) = room.floor_height {
            let mut floor = height * 100.0;
            let range = (floor - 1.0).min(-100.0)..=(floor + 1.0).max(100.0);
            if slider_row(ui, "Height", &mut floor, range, " cm", 1) {
                room.floor_height = Some(floor / 100.0);
            }
            ui.add_space(4.0);
        }
        if ctx.state.room.floor.is_some() {
            floor::measuring(ui, ctx, room);
            return;
        }
        if candidates.is_empty() {
            ui.label(RichText::new("Turn on a controller or tracker to measure the floor.").color(p.text_dim));
            quick_calibrate(ui, ctx, room);
            return;
        }
        let chosen = ctx.state.room.floor_device.filter(|id| candidates.iter().any(|c| c.0 == *id)).unwrap_or(candidates[0].0);
        ui.horizontal(|ui| {
            // Button first, so the picker takes whatever width is left.
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.add(Btn::secondary("Measure").icon(icons::RULER).small()).clicked() {
                    floor::measure(ctx, Some(chosen), Purpose::Room);
                }
                let w = (ui.available_width() - 8.0).clamp(90.0, 220.0);
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    ui.spacing_mut().interact_size.y = font::grown(34.0);
                    egui::ComboBox::from_id_salt("floor-device")
                        .selected_text(candidates.iter().find(|c| c.0 == chosen).map(|c| c.1.clone()).unwrap_or_default())
                        .width(w)
                        .truncate()
                        .show_ui(ui, |ui| {
                            for (id, name) in &candidates {
                                if ui.selectable_label(*id == chosen, name).clicked() {
                                    ctx.state.room.floor_device = Some(*id);
                                }
                            }
                        });
                });
            });
        });
        let changes = if room.has_play_area() { "Only the height of the floor changes, and it is saved at once." } else { "It is saved at once." };
        small_note(ui, format!("Put the device on the floor first. {changes}"));
        ui.add_space(6.0);
        quick_calibrate(ui, ctx, room);
    });
}

/// SteamVR's "Quick Calibrate", with the headset lying on the floor.
fn quick_calibrate(ui: &mut Ui, ctx: &mut PageCtx<'_>, room: &mut RoomSetup) {
    let headset = ctx.model.devices.iter().find(|d| d.descriptor.class == DeviceClass::HeadMountedDisplay && d.pose.result.is_valid());
    ui.horizontal_wrapped(|ui| {
        let r = ui.add_enabled(headset.is_some(), Btn::ghost("Quick calibrate").icon(icons::VIRTUAL_REALITY).small());
        if r.clicked() {
            if let Some(headset) = headset {
                if room.clone().quick_calibrate(&headset.pose) {
                    change_now(ctx, room, |room| {
                        room.quick_calibrate(&headset.pose);
                    });
                } else {
                    ctx.notify(Tone::Bad, "Quick calibration failed", "The headset's position can't be used.");
                }
            }
        }
        if headset.is_none() {
            r.on_disabled_hover_text("Needs a tracked headset.");
        }
    });
    let below = openvrx_room_setup::HEADSET_ON_FLOOR_M * 100.0;
    // Without a play area there is nothing that could be kept.
    let kept = if room.has_play_area() {
        ", the play area keeps its size around it and a drawn boundary is replaced by it. A stationary circle moves along with it."
    } else {
        "."
    };
    small_note(
        ui,
        format!(
            "Without a controller: lay the headset on the floor in the middle of your space, facing the front. \
             The floor is taken {below:.0} cm below it{kept}"
        ),
    );
}
