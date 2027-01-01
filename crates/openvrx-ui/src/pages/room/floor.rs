//! Measuring the floor with a controller, for the steps of the setup or for
//! the room that is there.

use egui::{vec2, RichText, Ui};
use glam::{Quat, Vec3};
use openvrx_brand::icons;
use openvrx_brand::theme::{palette, Tone};
use openvrx_brand::widgets::{self, Btn};
use openvrx_core::device::{DeviceClass, DeviceSnapshot};
use openvrx_core::pose::TrackingResult;
use openvrx_room_setup::{CalibrationQuality, FloorSearch, FloorStep, Lying, RoomSetup, Stage, HEADSET_ON_FLOOR_M};

use super::{change_now, head};
use crate::model::display_name;
use crate::pages::PageCtx;

/// Floor calibration in progress.
pub struct FloorCal {
    search: FloorSearch,
    /// The device that was chosen; without one the lowest controller is used.
    pub(super) only: Option<u32>,
    /// How far it is, from 0 to 1.
    pub(super) part: f32,
    /// Something lies still, but the user has to say whether on the floor.
    pub(super) unsure: Option<Lying>,
    /// A controller was seen, so trackers don't count.
    with_controllers: bool,
    purpose: Purpose,
}

/// What the floor is measured for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Purpose {
    /// The saved room: only its floor changes, at once.
    Room,
    /// The setup that is going on.
    Setup,
}

/// Measure the floor with a device that lies on it: this one, or whichever
/// controller it is.
pub fn measure(ctx: &mut PageCtx<'_>, only: Option<u32>, purpose: Purpose) {
    let state = &mut ctx.state.room;
    state.floor_problem = None;
    state.floor = Some(FloorCal { search: FloorSearch::new(only), only, part: 0.0, unsure: None, with_controllers: false, purpose });
}

/// Follow the controllers.
pub fn update(ctx: &mut PageCtx<'_>, room: &mut RoomSetup) {
    let (model, now, head) = (ctx.model, ctx.now, head(ctx));
    let on_its_page = ctx.state.room.wizard.as_ref().is_some_and(|wizard| wizard.stage() == Stage::Floor && wizard.floor().is_none());
    // Gone to another page, or given up.
    if ctx.state.room.floor.as_ref().is_some_and(|cal| (cal.purpose == Purpose::Setup) != on_its_page) {
        ctx.state.room.floor = None;
    }
    let Some(cal) = ctx.state.room.floor.as_mut().filter(|cal| cal.unsure.is_none()) else { return };
    // Places that are only guessed, such as those out of range, are no help.
    let measured = model.devices.iter().filter(|d| d.connected && d.pose.result == TrackingResult::Valid);
    let tracked = |class: DeviceClass| measured.clone().filter(move |d| d.descriptor.class == class);
    let mut devices: Vec<&DeviceSnapshot> = tracked(DeviceClass::Controller).collect();
    // Trackers are worn on feet: they only count when one was chosen, or
    // there is nothing else.  A controller on the floor may be hidden for a
    // while.
    cal.with_controllers |= !devices.is_empty();
    let alone = !cal.with_controllers && cal.only.is_none();
    devices.extend(tracked(DeviceClass::GenericTracker).filter(|d| alone || cal.only == Some(d.descriptor.id.0)));
    let places: Vec<(u32, Vec3, Quat)> = devices.iter().map(|d| (d.descriptor.id.0, d.pose.position, d.pose.orientation)).collect();
    match cal.search.follow(&places, head.map(|(place, _)| place.y), now) {
        FloorStep::Waiting(part) => cal.part = part,
        FloorStep::Ask(lying) => cal.unsure = Some(lying),
        FloorStep::Found(lying) => use_floor(ctx, room, lying),
        FloorStep::Failed(flaw) => {
            let purpose = cal.purpose;
            ctx.state.room.floor = None;
            match purpose {
                Purpose::Setup => ctx.state.room.floor_problem = Some(flaw.advice()),
                Purpose::Room => ctx.notify(Tone::Bad, "The floor wasn't measured", flaw.advice()),
            }
        }
    }
}

/// Where the floor is if the headset lies on it.  The floor may cover its
/// cameras, and where it is then only guessed to be is no help.
pub(super) fn below_headset(ctx: &PageCtx<'_>) -> Option<f32> {
    let headset = ctx.model.devices.iter().find(|d| d.descriptor.class == DeviceClass::HeadMountedDisplay);
    headset.filter(|d| d.pose.result == TrackingResult::Valid).map(|d| d.pose.position.y - HEADSET_ON_FLOOR_M)
}

/// The floor is where this device lies.
pub fn use_floor(ctx: &mut PageCtx<'_>, room: &mut RoomSetup, lying: Lying) {
    let Some(cal) = ctx.state.room.floor.take() else { return };
    let height = lying.place.y;
    tracing::info!(height, below_head = lying.below_head, "the floor was measured");
    if cal.purpose == Purpose::Setup {
        // It is saved along with the rest.
        if let Some(wizard) = &mut ctx.state.room.wizard {
            wizard.set_floor(height, CalibrationQuality::Good);
        }
        return;
    }
    let yaw = head(ctx).map_or(room.play_area_yaw, |(_, yaw)| yaw);
    let name = ctx.model.device(lying.device).map_or_else(|| "A controller".to_owned(), display_name);
    if change_now(ctx, room, |room| room.set_floor(height, CalibrationQuality::Good, Some((lying.place, yaw)))) {
        ctx.state.room.news = Some(("The floor is measured".into(), format!("Measured with: {name}. {}", lying.result())));
    }
}

/// How it is going, and what the user has to say about it.
pub fn measuring(ui: &mut Ui, ctx: &mut PageCtx<'_>, room: &mut RoomSetup) {
    let p = palette();
    let Some(cal) = &ctx.state.room.floor else { return };
    let (purpose, only) = (cal.purpose, cal.only);
    // The setup has buttons of its own to go back or give up.
    let can_stop = purpose == Purpose::Room;
    if let Some(lying) = cal.unsure {
        let name = ctx.model.device(lying.device).map_or_else(|| "The controller".to_owned(), display_name);
        widgets::callout(ui, icons::WARNING_CIRCLE, Tone::Warn, &format!("{name}: {}", lying.question()));
        ui.add_space(6.0);
        ui.horizontal_wrapped(|ui| {
            if ui.add(Btn::secondary("Yes, it is on the floor")).clicked() {
                use_floor(ctx, room, lying);
            }
            if ui.add(Btn::secondary("No, measure again")).clicked() {
                measure(ctx, only, purpose);
            }
            if can_stop && ui.add(Btn::ghost("Cancel")).clicked() {
                ctx.state.room.floor = None;
            }
        });
        return;
    }
    let what = if only.is_some() { "Leave the device still on the floor…" } else { "Waiting for a controller that lies still on the floor…" };
    ui.label(RichText::new(what).color(p.text));
    widgets::meter(ui, cal.part, p.accent, vec2(ui.available_width(), 6.0));
    if can_stop && ui.add(Btn::ghost("Cancel").small()).clicked() {
        ctx.state.room.floor = None;
    }
}
