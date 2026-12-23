//! Getting started: what OpenVRX is doing and the first things to try.

use egui::{vec2, RichText, Sense, Ui};
use openvrx_brand::logo::LogoPose;
use openvrx_brand::theme::{font, palette, Tone};
use openvrx_brand::widgets::{self, Btn};
use openvrx_brand::{icons, metrics};
use openvrx_room_setup::{headset_tracking, HeadsetTracking, RoomSetup};

use crate::app::{AppAction, Page, RuntimeView, WindowKind};
use crate::model::Model;
use crate::prefs::Prefs;
use crate::skin::{self, LogoSkin};

fn step(ui: &mut Ui, n: usize, done: bool, title: &str, body: &str, button: Option<(&str, AppAction)>, actions: &mut Vec<AppAction>) {
    let p = palette();
    widgets::card(ui, |ui| {
        ui.horizontal_top(|ui| {
            let (r, _) = ui.allocate_exact_size(vec2(30.0, 30.0), Sense::hover());
            let fill = if done { p.ok } else { p.accent_soft };
            ui.painter().circle_filled(r.center(), 14.0, fill);
            let text = if done { icons::CHECK.to_owned() } else { n.to_string() };
            let f = if done { font::icon(15.0) } else { font::semibold(14.0) };
            ui.painter().text(r.center(), egui::Align2::CENTER_CENTER, text, f, if done { p.accent_ink } else { p.accent_text });
            ui.add_space(6.0);
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 3.0;
                ui.label(RichText::new(title).font(font::semibold(15.0)).color(p.text_strong));
                ui.add(egui::Label::new(RichText::new(body).color(p.text_dim)).wrap());
                if let Some((label, action)) = button {
                    ui.add_space(4.0);
                    if ui.add(Btn::secondary(label).small()).clicked() {
                        actions.push(action);
                    }
                }
            });
        });
    });
}

pub fn show(ui: &mut Ui, model: &Model, prefs: &mut Prefs, view: RuntimeView, now: f64, actions: &mut Vec<AppAction>) {
    let p = palette();
    egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
        egui::Frame::new().inner_margin(egui::Margin { left: 26, right: 26, top: 22, bottom: 22 }).show(ui, |ui| {
            ui.horizontal(|ui| {
                let (r, _) = ui.allocate_exact_size(vec2(54.0, 54.0), Sense::hover());
                ui.painter().rect_filled(r, metrics::corner(14), p.surface);
                skin::paint_logo(ui.painter(), r.shrink(6.0), &LogoSkin::colored(&p.swatches, !p.is_light()), &LogoPose::LIT, now, 1.0);
                ui.add_space(6.0);
                ui.vertical(|ui| {
                    ui.label(RichText::new("Welcome to OpenVRX").font(font::semibold(22.0)).color(p.text_strong));
                    ui.label(RichText::new("An open runtime for VR headsets, controllers and trackers.").color(p.text_dim));
                });
            });
            ui.add_space(14.0);
            ui.spacing_mut().item_spacing.y = 10.0;

            let running = view == RuntimeView::Running;
            step(
                ui,
                1,
                running,
                "Start the runtime",
                "The status window starts the runtime for you; its devices appear as icons. Click an icon for its options, double-click for details.",
                (!running).then_some(("Start runtime", AppAction::StartRuntime)),
                actions,
            );
            let found = running && model.devices.iter().any(|d| d.connected);
            step(
                ui,
                2,
                found,
                "Plug in your hardware",
                "The runtime uses what is plugged in, through SteamVR's drivers. Settings → Devices says what it found and what is missing.",
                Some(("Devices", AppAction::Navigate(Page::Devices))),
                actions,
            );
            let itself = headset_tracking(&model.devices) == HeadsetTracking::Itself;
            // A headset that tracks itself has a floor and a boundary.
            let has_room = itself || model.room.as_ref().is_some_and(RoomSetup::has_play_area);
            step(
                ui,
                3,
                has_room,
                "Set up your play area",
                if itself {
                    "Your headset has a floor and a boundary of its own, so there is nothing to do. You can still set up OpenVRX's own."
                } else {
                    "A few short steps: where the floor is, and how much room you have to move."
                },
                Some(("Open room setup", AppAction::Open(WindowKind::RoomSetup))),
                actions,
            );
            step(
                ui,
                4,
                false,
                "Look around",
                "The VR View shows what the headset shows, or your devices from a spectator \
                camera.",
                Some(("Display VR View", AppAction::Open(WindowKind::VrView))),
                actions,
            );
            step(
                ui,
                5,
                false,
                "Make it yours",
                "Change the palette, the status window's background (gradients, moving colors or a \
                picture), its corners, border, logo colors and icon size.",
                Some(("Personalize", AppAction::Navigate(Page::Personalize))),
                actions,
            );
            ui.add_space(4.0);
            widgets::callout(
                ui,
                icons::CODE,
                Tone::Info,
                "Developer tools live in the ≡ menu: Debug commands, Performance graph \
                and the runtime log.",
            );
            ui.add_space(6.0);
            let mut hide = prefs.guide_seen;
            if ui.checkbox(&mut hide, "Don't show this at startup").changed() {
                prefs.guide_seen = hide;
                actions.push(AppAction::SavePrefs);
            }
        });
    });
}
