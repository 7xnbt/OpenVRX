//! Room setup: play area, floor calibration and boundary tracing.

use egui::{vec2, Align, Layout, RichText, Ui};
use glam::{Vec2, Vec3};
use openvrx_brand::icons;
use openvrx_brand::theme::{font, palette, Tone};
use openvrx_brand::widgets::{self, Btn};
use openvrx_core::device::{DeviceClass, DeviceSnapshot};
use openvrx_room_setup::{
    heading_of, is_roomy, needs_setup, size_text, CalibrationQuality, FloorSearch, FloorStep, Lying, RoomSetup, TrackingOriginMode, TOO_CLOSE_TO_CENTER,
};

use super::{runtime_required, two_columns, PageCtx};
use crate::backend::Command;
use crate::model::display_name;
use crate::space::{Camera, SpaceView};

mod first;
#[cfg(test)]
mod tests;
mod trace;

use trace::Trace;

/// Floor calibration in progress.
pub struct FloorCal {
    search: FloorSearch,
    /// The device that was chosen; without one the lowest controller is used.
    only: Option<u32>,
    /// How far it is, from 0 to 1.
    part: f32,
    /// Something lies still, but the user has to say whether on the floor.
    unsure: Option<Lying>,
    /// What it is for.
    then: Then,
}

/// What comes after the floor was measured.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Then {
    /// Nothing: only the floor changes.
    Nothing,
    /// A standing-only play area around the device.
    StandingOnly,
    /// Drawing the boundary, for which the floor has to be known.
    Draw,
}

/// How long the runtime may take to use a room that was sent, in seconds.
const ANSWER: f64 = 3.0;
/// The page wasn't shown for this long: the user was somewhere else, in
/// seconds.
const AWAY: f64 = 3.0;

/// Room page state.
pub struct State {
    pub camera: Camera,
    /// The saved room that the camera was put around.
    framed: Option<RoomSetup>,
    pub draft: Option<RoomSetup>,
    /// The saved room that the draft was made from.
    base: Option<RoomSetup>,
    /// The room before the last change and after it.
    undo: Option<(RoomSetup, RoomSetup)>,
    /// The room that was sent the last time, until it is the saved one, and
    /// when that was.
    sent_room: Option<RoomSetup>,
    sent: f64,
    /// What to tell the user once it is saved: a title and a text.
    news: Option<(String, String)>,
    /// When the page was shown the last time.
    seen: f64,
    pub trace: Option<Trace>,
    pub floor: Option<FloorCal>,
    pub floor_device: Option<u32>,
}

impl Default for State {
    fn default() -> Self {
        State { camera: Camera::around(None, false), framed: None, draft: None, base: None, undo: None, sent_room: None, sent: -ANSWER, news: None, seen: 0.0, trace: None, floor: None, floor_device: None }
    }
}

/// Save/discard buttons in the page header while there are unsaved edits,
/// and undoing the last change that was saved.
pub fn header(ui: &mut Ui, ctx: &mut PageCtx<'_>) {
    settle(ctx);
    let Some(draft) = ctx.state.room.draft.clone() else {
        let undo = ctx.state.room.undo.as_ref().filter(|(_, new)| ctx.model.room.as_ref() == Some(new)).map(|(old, _)| old.clone());
        if let Some(old) = undo {
            if ui.add(Btn::ghost("Undo").icon(icons::ARROW_COUNTER_CLOCKWISE)).on_hover_text("Back to the room before the last change").clicked() {
                save_now(ctx, &old);
                ctx.state.room.undo = None;
            }
        }
        return;
    };
    // What was just sent is about to be saved.
    if ctx.state.room.sent_room.is_some() && ctx.now - ctx.state.room.sent < ANSWER {
        return;
    }
    if ui.add(Btn::primary("Save room setup").icon(icons::CHECK)).clicked() {
        save_now(ctx, &draft);
    }
    if ui.add(Btn::ghost("Discard")).clicked() {
        ctx.state.room.draft = None;
    }
    widgets::pill(ui, "Unsaved changes", Tone::Warn);
}

/// Send a room to the runtime, so that it can be undone.  The runtime's
/// answer tells the user that it was saved, or why not.
fn send(ctx: &mut PageCtx<'_>, room: &RoomSetup) -> bool {
    match toml::to_string_pretty(room) {
        Ok(text) => {
            ctx.send(Command::SetRoom(text));
            let state = &mut ctx.state.room;
            state.undo = ctx.model.room.clone().map(|old| (old, room.clone()));
            (state.sent_room, state.sent, state.news) = (Some(room.clone()), ctx.now, None);
            true
        }
        Err(e) => {
            ctx.notify(Tone::Bad, "Couldn't save the room setup", e.to_string());
            false
        }
    }
}

/// This is the draft now.  It stays until the runtime has it, so that nothing
/// is lost when it can't be saved.
fn keep_draft(ctx: &mut PageCtx<'_>, room: &RoomSetup) {
    let state = &mut ctx.state.room;
    if state.draft.is_none() {
        state.base = ctx.model.room.clone();
    }
    state.draft = Some(room.clone());
}

/// Save the room as it is shown, with everything the user has changed.
fn save_now(ctx: &mut PageCtx<'_>, room: &RoomSetup) {
    if send(ctx, room) {
        keep_draft(ctx, room);
    }
}

/// Change the saved room, and save only that.  Other changes in `room`, the
/// draft, stay unsaved.
fn change_now(ctx: &mut PageCtx<'_>, room: &mut RoomSetup, change: impl Fn(&mut RoomSetup)) -> bool {
    // What was sent a moment ago is about to be the saved one.
    let on_its_way = ctx.state.room.sent_room.clone().filter(|_| ctx.now - ctx.state.room.sent < ANSWER);
    let Some(mut saved) = on_its_way.or_else(|| ctx.model.room.clone()) else { return false };
    change(&mut saved);
    change(room);
    let sent = send(ctx, &saved);
    keep_draft(ctx, room);
    sent
}

/// Forget a draft that is saved, or whose room is another one by now: it was
/// changed in the headset, or belongs to other base stations.
fn settle(ctx: &mut PageCtx<'_>) {
    let state = &mut ctx.state.room;
    let saved = ctx.model.room.as_ref();
    let mut news = None;
    if saved.is_some() && saved == state.sent_room.as_ref() {
        // The changes that are left are changes of this one.
        state.base = state.sent_room.take();
        news = state.news.take();
    }
    let gone = match &state.draft {
        Some(draft) if saved == Some(draft) => {
            state.draft = None;
            false
        }
        Some(_) => ctx.now - state.sent >= ANSWER && saved != state.base.as_ref(),
        None => false,
    };
    if gone {
        state.draft = None;
        ctx.notify(Tone::Info, "The room has changed", "It was changed somewhere else, so your unsaved changes are gone.");
    }
    if let Some((title, text)) = news {
        ctx.notify(Tone::Ok, title, text);
    }
}

/// The user left the page and has come back: what was drawn or measured then
/// is over.  (The runtime takes the line off the floor by itself.)
fn come_back(ctx: &mut PageCtx<'_>) {
    let last = std::mem::replace(&mut ctx.state.room.seen, ctx.now);
    if ctx.now - last > AWAY {
        trace::stop(ctx);
        ctx.state.room.floor = None;
    }
}

pub fn show(ui: &mut Ui, ctx: &mut PageCtx<'_>, height: f32) {
    if runtime_required(ui, ctx, "your room") {
        return;
    }
    let Some(saved) = ctx.model.room.clone() else {
        widgets::card(ui, |ui| {
            let msg = ctx.model.room_error.clone().unwrap_or_else(|| "Waiting for the runtime…".into());
            widgets::empty_state(ui, icons::BOUNDING_BOX, "Room setup unavailable", &msg);
        });
        return;
    };
    come_back(ctx);
    settle(ctx);
    let mut room = ctx.state.room.draft.clone().unwrap_or(saved.clone());
    let before = room.clone();

    trace::update(ctx, &mut room);
    update_floor(ctx, &mut room);
    let first = needs_setup(Some(&saved));
    if first {
        first::card(ui, ctx, &mut room);
        ui.add_space(10.0);
    }

    // All of a new room is in view.
    if ctx.state.room.framed.as_ref() != Some(&saved) {
        ctx.state.room.camera = Camera::around(Some(&saved), ctx.state.room.camera.pitch > 1.3);
        ctx.state.room.framed = Some(saved.clone());
    }
    // Beside the cards it may be tall; above them they have to be seen too.
    let view_h = if ui.available_width() < 940.0 { 330.0 } else { (height - 40.0).clamp(420.0, 760.0) };
    two_columns(
        ui,
        0.62,
        &mut (&mut *ctx, &mut room),
        |ui, (ctx, room)| {
            let room: &RoomSetup = room;
            widgets::card(ui, |ui| {
                // The line that is drawn here, or in the headset.
                let own = ctx.state.room.trace.as_ref().map(|t| t.line().to_vec());
                let trace = own.or_else(|| line_from_headset(ctx));
                let measured = ctx.state.room.floor.as_ref().and_then(|f| f.unsure.map(|lying| lying.device).or(f.only));
                let selected = ctx.state.room.trace.as_ref().and_then(Trace::device).or(measured);
                // The line lies on the floor that was measured for it.
                let mut room = room.clone();
                room.floor_height = ctx.state.room.trace.as_ref().and_then(Trace::floor).or(room.floor_height);
                let room = &room;
                let response =
                    SpaceView { devices: &ctx.model.devices, room: Some(room), selected, labels: true, interactive: true, trace: trace.as_deref() }
                        .show(ui, &mut ctx.state.room.camera, vec2(ui.available_width(), view_h - 36.0));
                // Clicking a controller or tracker picks it for floor calibration.
                if let Some(id) = response.clicked {
                    let usable = ctx.model.devices.iter().any(|d| {
                        d.descriptor.id.0 == id
                            && matches!(
                                d.descriptor.class,
                                openvrx_core::device::DeviceClass::Controller | openvrx_core::device::DeviceClass::GenericTracker
                            )
                    });
                    if usable {
                        ctx.state.room.floor_device = Some(id);
                    }
                }
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    if ui.add(Btn::ghost("Perspective").icon(icons::CUBE).small()).clicked() {
                        ctx.state.room.camera = Camera::around(Some(room), false);
                    }
                    if ui.add(Btn::ghost("Top down").icon(icons::SQUARES_FOUR).small()).clicked() {
                        ctx.state.room.camera = Camera::around(Some(room), true);
                    }
                });
            });
        },
        |ui, (ctx, room)| {
            // Before anything is set up, the first card has all that counts.
            if !first {
                boundary_card(ui, ctx, room);
                floor_card(ui, ctx, room);
                play_area_card(ui, ctx, room);
            }
            super::boundary::card(ui, ctx);
        },
    );

    if room != before {
        if ctx.state.room.draft.is_none() {
            ctx.state.room.base = Some(saved);
        }
        ctx.state.room.draft = Some(room);
    }
}

/// The line that somebody draws in the headset at the moment.
fn line_from_headset(ctx: &PageCtx<'_>) -> Option<Vec<Vec2>> {
    let (line, _, at) = ctx.model.room_line.as_ref()?;
    // It is sent again every few seconds while it is there.
    (at.elapsed().as_secs() < 10).then(|| line.clone())
}

/// The headset's place and heading, while it is tracked.
fn head(ctx: &PageCtx<'_>) -> Option<(Vec3, f32)> {
    let head = ctx.model.devices.iter().find(|d| d.descriptor.class == DeviceClass::HeadMountedDisplay && d.pose.result.is_valid());
    head.map(|head| (head.pose.position, heading_of(&head.pose)))
}

fn small_note(ui: &mut Ui, text: impl Into<String>) {
    ui.label(RichText::new(text).font(font::regular(12.5)).color(palette().text_dim));
}

fn play_area_card(ui: &mut Ui, ctx: &mut PageCtx<'_>, room: &mut RoomSetup) {
    let p = palette();
    let head = head(ctx);
    let drawn = room.chaperone.len() >= 3;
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
            if r.on_disabled_hover_text(missing).on_hover_text("The middle under the headset, the front where it looks").clicked() {
                if head.is_some_and(|(place, yaw)| !room.center_on(place, yaw)) {
                    ctx.notify(Tone::Warn, "The play area wasn't centered", TOO_CLOSE_TO_CENTER);
                }
            }
            let r = ui.add_enabled(head.is_some(), Btn::secondary("Front where headset looks").small());
            if r.on_disabled_hover_text(missing).on_hover_text("The middle stays where it is").clicked() {
                if let Some((_, yaw)) = head {
                    room.turn_front(yaw);
                }
            }
        });
        ui.add_space(8.0);
        slider_row(ui, "Width", &mut room.play_area_size.x, 0.5..=10.0, " m", 2);
        slider_row(ui, "Depth", &mut room.play_area_size.y, 0.5..=10.0, " m", 2);
        let mut deg = room.play_area_yaw.to_degrees();
        if slider_row(ui, "Turned", &mut deg, -180.0..=180.0, "°", 0) {
            room.play_area_yaw = deg.to_radians();
        }
        slider_row(ui, "Sideways", &mut room.play_area_center.x, -5.0..=5.0, " m", 2);
        slider_row(ui, "Lengthwise", &mut room.play_area_center.z, -5.0..=5.0, " m", 2);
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
            measuring(ui, ctx, room);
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
                    measure(ctx, Some(chosen), Then::Nothing);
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
        small_note(ui, "Put the device on the floor first. Only the height of the floor changes, and it is saved at once.");
        ui.add_space(6.0);
        quick_calibrate(ui, ctx, room);
    });
}

/// Measure the floor with a device that lies on it: this one, or whichever
/// controller it is.
fn measure(ctx: &mut PageCtx<'_>, only: Option<u32>, then: Then) {
    ctx.state.room.floor = Some(FloorCal { search: FloorSearch::new(only), only, part: 0.0, unsure: None, then });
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
    small_note(
        ui,
        format!(
            "Without a controller: lay the headset on the floor in the middle of your space, facing the front. The floor is taken {:.0} cm below it, \
             the play area keeps its size around it and a drawn boundary is replaced by it.",
            openvrx_room_setup::HEADSET_ON_FLOOR_M * 100.0
        ),
    );
}

fn update_floor(ctx: &mut PageCtx<'_>, room: &mut RoomSetup) {
    let (model, now, head) = (ctx.model, ctx.now, head(ctx));
    let Some(cal) = ctx.state.room.floor.as_mut().filter(|cal| cal.unsure.is_none()) else { return };
    let tracked = |class: DeviceClass| model.devices.iter().filter(move |d| d.connected && d.descriptor.class == class && d.pose.result.is_valid());
    let mut devices: Vec<&DeviceSnapshot> = tracked(DeviceClass::Controller).collect();
    // Trackers are worn on feet: they only count when one was chosen, or
    // there is nothing else.
    let alone = devices.is_empty() && cal.only.is_none();
    devices.extend(tracked(DeviceClass::GenericTracker).filter(|d| alone || cal.only == Some(d.descriptor.id.0)));
    let places: Vec<(u32, Vec3)> = devices.iter().map(|d| (d.descriptor.id.0, d.pose.position)).collect();
    match cal.search.follow(&places, head.map(|(place, _)| place.y), now) {
        FloorStep::Waiting(part) => cal.part = part,
        FloorStep::Ask(lying) => cal.unsure = Some(lying),
        FloorStep::Found(lying) => use_floor(ctx, room, lying),
        FloorStep::Failed(flaw) => {
            ctx.state.room.floor = None;
            ctx.notify(Tone::Bad, "The floor wasn't measured", flaw.advice());
        }
    }
}

/// The floor is where this device lies.
fn use_floor(ctx: &mut PageCtx<'_>, room: &mut RoomSetup, lying: Lying) {
    let Some(cal) = ctx.state.room.floor.take() else { return };
    let yaw = head(ctx).map_or(room.play_area_yaw, |(_, yaw)| yaw);
    let height = lying.place.y;
    tracing::info!(height, below_head = lying.below_head, "the floor was measured");
    let name = ctx.model.device(lying.device).map_or_else(|| "A controller".to_owned(), display_name);
    let result = format!("Measured with: {name}. {}", lying.result());
    let quality = CalibrationQuality::Good;
    match cal.then {
        Then::Nothing => {
            if change_now(ctx, room, |room| room.set_floor(height, quality, Some((lying.place, yaw)))) {
                ctx.state.room.news = Some(("The floor is measured".into(), result));
            }
        }
        Then::StandingOnly => {
            let done = change_now(ctx, room, |room| {
                room.make_stationary(lying.place, yaw, height, quality);
            });
            if done {
                ctx.state.room.news = Some(("Your play area is ready".into(), result));
            }
        }
        Then::Draw => {
            // It is saved along with the boundary.
            trace::start(ctx, room, Some(height));
            ctx.notify(Tone::Ok, "The floor is measured", result);
        }
    }
}

/// How measuring the floor is going, and what the user has to say about it.
fn measuring(ui: &mut Ui, ctx: &mut PageCtx<'_>, room: &mut RoomSetup) {
    let p = palette();
    let Some(cal) = &ctx.state.room.floor else { return };
    let (then, only) = (cal.then, cal.only);
    if let Some(lying) = cal.unsure {
        let name = ctx.model.device(lying.device).map_or_else(|| "The controller".to_owned(), display_name);
        widgets::callout(ui, icons::WARNING_CIRCLE, Tone::Warn, &format!("{name}: {}", lying.question()));
        ui.add_space(6.0);
        ui.horizontal_wrapped(|ui| {
            if ui.add(Btn::primary("Measure again").small()).clicked() {
                measure(ctx, only, then);
            }
            if ui.add(Btn::secondary("Yes, it is on the floor").small()).clicked() {
                use_floor(ctx, room, lying);
            }
            if ui.add(Btn::ghost("Cancel").small()).clicked() {
                ctx.state.room.floor = None;
            }
        });
        return;
    }
    let what = if only.is_some() { "Leave the device still on the floor…" } else { "Lay a controller on the floor and leave it there…" };
    let after = if then == Then::Draw { " Then you draw the edge." } else { "" };
    ui.label(RichText::new(format!("{what}{after}")).color(p.text));
    widgets::meter(ui, cal.part, p.accent, vec2(ui.available_width(), 6.0));
    if ui.add(Btn::ghost("Cancel").small()).clicked() {
        ctx.state.room.floor = None;
    }
}

fn boundary_card(ui: &mut Ui, ctx: &mut PageCtx<'_>, room: &mut RoomSetup) {
    let p = palette();
    let drawn = room.chaperone.len() >= 3;
    widgets::card(ui, |ui| {
        let sub = if drawn { "The edge of your space, as you drew it" } else { "Not drawn yet" };
        widgets::card_header(ui, icons::POLYGON, "Boundary", Some(sub), |_| {});
        ui.add_space(10.0);
        if ctx.state.room.trace.is_some() {
            trace::steps(ui, ctx, room);
            return;
        }
        if line_from_headset(ctx).is_some() {
            widgets::callout(ui, icons::HAND_POINTING, Tone::Info, "It is being drawn in the headset.");
            return;
        }
        let size = match room.boundary_size() {
            Some(size) => {
                let around = size_text(Vec2::new(size.width, size.depth));
                let what = if drawn { "" } else { "The play area's edge: " };
                format!("{what}{around}, {:.1} m² inside", size.area)
            }
            None => "Nothing is shown in the headset until the floor is measured or a boundary is drawn.".to_owned(),
        };
        ui.label(RichText::new(size).color(p.text));
        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            draw_button(ui, ctx, room, if drawn { "Draw again" } else { "Draw" });
            if !drawn && room.has_play_area() && ui.add(Btn::ghost("Use play area").small()).on_hover_text("The play area's edge becomes the boundary").clicked() {
                room.chaperone = room.play_area_corners().to_vec();
            }
            if drawn && ui.add(Btn::ghost("Remove").small()).on_hover_text("Only the play area stays").clicked() {
                room.chaperone.clear();
            }
        });
        small_note(ui, "It can be drawn in the headset too, on the dashboard's Room page. How it looks and when it appears is set below.");
    });
}

/// Draws the boundary, and measures the floor before when nobody has.
fn draw_button(ui: &mut Ui, ctx: &mut PageCtx<'_>, room: &RoomSetup, label: &str) {
    let ready = first::has_device(ctx, false);
    let r = ui.add_enabled(ready, Btn::primary(label).icon(icons::FOOTPRINTS).small());
    if r.clicked() {
        if room.floor_height.is_some() {
            trace::start(ctx, room, None);
        } else {
            measure(ctx, None, Then::Draw);
        }
    }
    if !ready {
        r.on_disabled_hover_text("Needs a tracked controller.");
    }
}
