//! The first start: there is no play area yet, and the user picks how to set
//! one up.  Room-scale is the rest of the page; standing only is here.

use egui::{RichText, Ui};
use openvrx_brand::icons;
use openvrx_brand::theme::{font, palette, Tone};
use openvrx_brand::widgets::{self, Btn};
use openvrx_core::device::DeviceClass;
use openvrx_room_setup::{RoomSetup, STATIONARY_SIZE_M};

use super::{change_now, draw_button, line_from_headset, measure, measuring, trace, Then};
use crate::pages::PageCtx;

/// Show the choice.  Only while the saved room has no play area.
pub fn card(ui: &mut Ui, ctx: &mut PageCtx<'_>, room: &mut RoomSetup) {
    let p = palette();
    let headset = ctx.model.devices.iter().find(|d| d.descriptor.class == DeviceClass::HeadMountedDisplay && d.connected);
    let tracked_headset = headset.filter(|d| d.pose.result.is_valid());
    let ready = has_device(ctx, true);
    widgets::card(ui, |ui| {
        widgets::card_header(ui, icons::BOUNDING_BOX, "Set up your play area", Some("Apps need to know where your floor and space are"), |ui| {
            widgets::pill(ui, "Required", Tone::Warn);
        });
        ui.add_space(10.0);
        match (headset, tracked_headset) {
            (None, _) => {
                widgets::callout(ui, icons::PLUGS, Tone::Warn, "Connect your headset and turn it on. The play area is measured with it.");
                ui.add_space(8.0);
            }
            (Some(_), None) => {
                widgets::callout(ui, icons::WARNING_CIRCLE, Tone::Warn, "The headset isn't tracked. Make sure the base stations or cameras can see it.");
                ui.add_space(8.0);
            }
            _ => {}
        }

        if ctx.state.room.trace.is_some() {
            trace::steps(ui, ctx, room);
            return;
        }
        if ctx.state.room.floor.is_some() {
            measuring(ui, ctx, room);
            return;
        }
        if line_from_headset(ctx).is_some() {
            // Another line would take the place of that one.
            widgets::callout(ui, icons::HAND_POINTING, Tone::Info, "The edge of your space is being drawn in the headset.");
            return;
        }

        ui.label(RichText::new("Walk around").font(font::semibold(14.0)).color(p.text_strong));
        let how = "Press Draw and lay a controller on the floor: the floor is measured first. Then hold the trigger and walk once along the edge \
                   of your space, away from walls and furniture.";
        ui.add(egui::Label::new(RichText::new(how).color(p.text_dim)).wrap());
        ui.add_space(6.0);
        draw_button(ui, ctx, room, "Draw");
        ui.add_space(10.0);

        ui.label(RichText::new("Standing only").font(font::semibold(14.0)).color(p.text_strong));
        ui.add(
            egui::Label::new(
                RichText::new(format!(
                    "For playing on one spot. Lay a controller on the floor where you will stand. The play area becomes a \
                     {STATIONARY_SIZE_M:.1} m square around it, its front where the headset faces."
                ))
                .color(p.text_dim),
            )
            .wrap(),
        );
        ui.add_space(6.0);
        ui.horizontal_wrapped(|ui| {
            let r = ui.add_enabled(ready, Btn::secondary("Measure with a controller").icon(icons::PERSON_SIMPLE).small());
            if r.clicked() {
                measure(ctx, None, Then::StandingOnly);
            }
            if !ready {
                r.on_disabled_hover_text("Needs a tracked controller or tracker.");
            }
            let r = ui.add_enabled(tracked_headset.is_some(), Btn::secondary("Headset on the floor").icon(icons::VIRTUAL_REALITY).small());
            if r.clicked() {
                if let Some(headset) = tracked_headset {
                    if room.clone().quick_stationary(&headset.pose) {
                        change_now(ctx, room, |room| {
                            room.quick_stationary(&headset.pose);
                        });
                    } else {
                        ctx.notify(Tone::Bad, "The play area wasn't set up", "The headset's position can't be used.");
                    }
                }
            }
            if tracked_headset.is_none() {
                r.on_disabled_hover_text("Needs a tracked headset.");
            }
        });
        ui.label(
            RichText::new("No controller? Lay the headset on the floor in the middle of your spot, facing the front.")
                .font(font::regular(12.5))
                .color(p.text_dim),
        );
        ui.add_space(8.0);
        ui.label(
            RichText::new("Not now? Close this window. You are asked again when the headset connects.").font(font::regular(12.5)).color(p.text_dim),
        );
    });
}

/// Whether some tracked controller is there, or a tracker to measure with.
/// Trackers have no trigger, so they can't draw.
pub fn has_device(ctx: &PageCtx<'_>, trackers: bool) -> bool {
    let class = |c| c == DeviceClass::Controller || (trackers && c == DeviceClass::GenericTracker);
    ctx.model.devices.iter().any(|d| d.connected && class(d.descriptor.class) && d.pose.result.is_valid())
}
