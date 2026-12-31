//! Getting started: what OpenVRX is doing and the first things to try.

use egui::{vec2, RichText, Sense, Ui};
use openvrx_brand::logo::LogoPose;
use openvrx_brand::theme::{font, palette, Tone};
use openvrx_brand::widgets::{self, Btn};
use openvrx_brand::{icons, metrics};
use openvrx_config::RuntimeConfig;
use openvrx_room_setup::{headset_tracking, HeadsetTracking, RoomSetup};

use crate::app::{AppAction, Page, RuntimeView, WindowKind};
use crate::model::Model;
use crate::pages::apps::{Elsewhere, ACT_AS_STEAMVR};
use crate::platform::PREVIEW;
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

/// The step about games: whether it is done, what it says, and its button.
/// `config` is the running runtime's.
fn games_step(config: Option<&RuntimeConfig>) -> (bool, String, (&'static str, AppAction)) {
    let library = "Games in OpenVRX's library start with one click.";
    let Some(config) = config else {
        let text = format!("{library} For games started from Steam, OpenVRX has to stand in for SteamVR, which you can turn on.");
        return (false, text, ("Startup settings", AppAction::Navigate(Page::Startup)));
    };
    let elsewhere = Elsewhere::of(&config.compat);
    let text = format!("{library} {}", elsewhere.text());
    if elsewhere == Elsewhere::OpenVrx {
        return (true, text, ("Open the library", AppAction::Navigate(Page::Apps)));
    }
    (false, format!("{text} {ACT_AS_STEAMVR}"), ("Act as SteamVR", AppAction::ActAsSteamVr(true)))
}

pub fn show(
    ui: &mut Ui,
    model: &Model,
    config: Option<&RuntimeConfig>,
    prefs: &mut Prefs,
    view: RuntimeView,
    now: f64,
    actions: &mut Vec<AppAction>,
) {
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
            let (title, text) = if PREVIEW {
                (
                    "Look at simulated devices",
                    "This is a preview for macOS, which has neither headset drivers nor VR games. The runtime makes up a headset, controllers and base stations.",
                )
            } else {
                (
                    "Plug in your hardware",
                    "The runtime uses what is plugged in, through SteamVR's drivers. Settings → Devices says what it found and what is missing.",
                )
            };
            step(
                ui,
                2,
                found,
                title,
                text,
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
            if PREVIEW {
                step(ui, 4, false, "Play your games", "Not on macOS: there are no VR games for it. On a Windows PC, games use OpenVRX.", None, actions);
            } else {
                let (done, text, button) = games_step(config.filter(|_| model.connected()));
                step(ui, 4, done, "Play your games", &text, Some(button), actions);
            }
            let (text, button) = if PREVIEW {
                (
                    "The Devices page has everything about the simulated devices. The VR View stays black, as nothing draws a picture on macOS.",
                    ("Devices", AppAction::Navigate(Page::Devices)),
                )
            } else {
                (
                    "The VR View shows what the headset shows, or your devices from a spectator \
                    camera.",
                    ("Display VR View", AppAction::Open(WindowKind::VrView)),
                )
            };
            step(ui, 5, false, "Look around", text, Some(button), actions);
            step(
                ui,
                6,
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_step_about_games_is_done_once_openvrx_acts_as_steamvr() {
        let mut config = RuntimeConfig::default();
        let (done, text, (_, action)) = games_step(Some(&config));
        assert!(!done && text.contains("have no VR at the moment"), "{text}");
        assert!(matches!(action, AppAction::ActAsSteamVr(true)));
        config.compat.keep_steamvr_from_starting = false;
        let (done, text, (_, action)) = games_step(Some(&config));
        assert!(!done && text.contains("use SteamVR"), "{text}");
        assert!(matches!(action, AppAction::ActAsSteamVr(true)));
        config.compat.act_as_steamvr = true;
        let (done, text, (_, action)) = games_step(Some(&config));
        assert!(done && text.contains("use OpenVRX"), "{text}");
        assert!(matches!(action, AppAction::Navigate(Page::Apps)));
        // Without a runtime only the Startup page can change it.
        let (done, _, (_, action)) = games_step(None);
        assert!(!done && matches!(action, AppAction::Navigate(Page::Startup)));
    }
}
