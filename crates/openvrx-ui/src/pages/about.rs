//! About: version, folders, and where device artwork comes from.

use std::path::PathBuf;

use egui::{vec2, Align, Layout, RichText, Sense, Ui};
use openvrx_brand::logo::LogoPose;
use openvrx_brand::theme::{font, palette, Tone};
use openvrx_brand::widgets;
use openvrx_brand::{icons, metrics};

use super::{two_columns, PageCtx};
use crate::app::AppAction;
use crate::skin::{self, LogoSkin};

pub fn show(ui: &mut Ui, ctx: &mut PageCtx<'_>) {
    two_columns(
        ui,
        0.5,
        ctx,
        |ui, ctx| {
            about_card(ui, ctx);
            status_card(ui);
        },
        |ui, ctx| {
            art_card(ui, ctx);
            folders_card(ui, ctx);
        },
    );
}

fn about_card(ui: &mut Ui, ctx: &mut PageCtx<'_>) {
    let p = palette();
    widgets::card(ui, |ui| {
        ui.horizontal(|ui| {
            let (r, _) = ui.allocate_exact_size(vec2(64.0, 64.0), Sense::hover());
            ui.painter().rect_filled(r, metrics::corner(16), p.surface_hi);
            skin::paint_logo(ui.painter(), r.shrink(8.0), &LogoSkin::colored(&p.swatches, !p.is_light()), &LogoPose::LIT, ctx.now, 1.0);
            ui.add_space(8.0);
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 2.0;
                ui.label(RichText::new("OpenVRX").font(font::semibold(20.0)).color(p.text_strong));
                ui.label(RichText::new(format!("Version {}", env!("CARGO_PKG_VERSION"))).color(p.text_dim));
                if let Some(info) = &ctx.model.info {
                    ui.label(RichText::new(format!("Runtime build {}", info.build_id)).color(p.text_dim));
                }
                ui.label(RichText::new("Open source under MIT or Apache-2.0").font(font::regular(12.5)).color(p.text_faint));
            });
        });
    });
}

/// What works today, stated plainly.
fn status_card(ui: &mut Ui) {
    let p = palette();
    widgets::card(ui, |ui| {
        widgets::card_header(ui, icons::LIST_CHECKS, "What OpenVRX does today", None, |_| {});
        ui.add_space(6.0);
        let rows: [(bool, &str); 9] = [
            (true, "VR programs made for OpenXR and OpenVR run on it"),
            (true, "SteamVR's drivers run inside it and track real hardware"),
            (true, "Its compositor draws applications, surroundings, boundary and dashboard"),
            (true, "VR View, frame timing, room setup and debug console"),
            (true, "Seen working in an HTC Vive and a Dell Visor"),
            (true, "Fixed foveated rendering for Direct3D 11 on NVIDIA cards"),
            (false, "Games and other headsets: most haven't been tried"),
            (false, "Motion smoothing"),
            (false, "Headsets without a SteamVR driver"),
        ];
        for (ok, text) in rows {
            ui.horizontal_top(|ui| {
                let (icon, color) = if ok { (icons::CHECK_CIRCLE, p.ok) } else { (icons::CIRCLE_DASHED, p.text_faint) };
                widgets::line_icon(ui, icon, 15.0, color);
                ui.add(egui::Label::new(RichText::new(text).color(if ok { p.text } else { p.text_dim })).wrap());
            });
        }
    });
}

fn art_card(ui: &mut Ui, ctx: &mut PageCtx<'_>) {
    let p = palette();
    let install = ctx.library.install();
    widgets::card(ui, |ui| {
        widgets::card_header(ui, icons::IMAGE, "Device artwork", Some("Status icons and 3D models"), |_| {});
        ui.add_space(8.0);
        ui.label(
            RichText::new(
                "OpenVRX ships none of SteamVR's or any vendor's artwork. It reads the icons and render models from your \
                own SteamVR and driver installs while it runs, and draws its own art where none is found.",
            )
            .color(p.text_dim),
        );
        ui.add_space(6.0);
        match &install.runtime {
            Some(path) => {
                ui.label(RichText::new("SteamVR").font(font::semibold(13.5)).color(p.text));
                ui.add(egui::Label::new(RichText::new(path.display().to_string()).font(font::mono(12.0)).color(p.text_dim)).truncate());
            }
            None => widgets::callout(ui, icons::INFO, Tone::Info, "SteamVR isn't installed: devices are shown with the icons and models of the drivers that are, or without any."),
        }
        if !install.drivers.is_empty() {
            ui.add_space(6.0);
            let external = install.drivers.iter().filter(|d| !d.builtin).count();
            let title = format!("{} drivers with artwork ({} installed separately)", install.drivers.len(), external);
            egui::CollapsingHeader::new(RichText::new(title).font(font::semibold(13.5)).color(p.text)).id_salt("about-drivers").show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = egui::vec2(6.0, 6.0);
                    for d in &install.drivers {
                        let tone = if d.resources_error.is_some() {
                            Tone::Warn
                        } else if d.builtin {
                            Tone::Neutral
                        } else {
                            Tone::Info
                        };
                        let r = widgets::pill(ui, &d.name, tone);
                        let what = if d.builtin { "Bundled with SteamVR" } else { "Installed separately" };
                        match &d.resources_error {
                            Some(e) => r.on_hover_text(format!("{what}. Its resources couldn't be read: {e}")),
                            None => r.on_hover_text(what),
                        };
                    }
                });
            });
        }
    });
}

fn folders_card(ui: &mut Ui, ctx: &mut PageCtx<'_>) {
    let p = palette();
    widgets::card(ui, |ui| {
        widgets::card_header(ui, icons::FOLDER, "Folders", None, |_| {});
        ui.add_space(8.0);
        // (label, path shown, folder opened)
        let mut rows: Vec<(&str, PathBuf, PathBuf)> = [
            ("Runtime data", openvrx_core::logging::runtime_dir()),
            ("Logs", openvrx_core::logging::log_dir()),
            ("Drivers", openvrx_core::logging::driver_dir()),
            ("Preferences", crate::prefs::Prefs::path().parent().map(|p| p.to_path_buf()).unwrap_or_default()),
        ]
        .into_iter()
        .map(|(label, dir)| (label, dir.clone(), dir))
        .collect();
        if let Some(exe) = ctx.daemon_exe {
            // Open the folder holding the runtime, never the program itself.
            if let Some(dir) = exe.parent() {
                rows.push(("Runtime program", exe.to_path_buf(), dir.to_path_buf()));
            }
        }
        for (label, shown, open) in rows {
            ui.horizontal(|ui| {
                // The button is laid out first so the path truncates before it.
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if widgets::icon_button(ui, icons::FOLDER_OPEN, "Open the folder").clicked() {
                        ctx.actions.push(AppAction::OpenFolder(open.clone()));
                    }
                    ui.with_layout(Layout::top_down(Align::Min), |ui| {
                        ui.spacing_mut().item_spacing.y = 0.0;
                        ui.label(RichText::new(label).color(p.text));
                        ui.add(egui::Label::new(RichText::new(shown.display().to_string()).font(font::mono(12.0)).color(p.text_dim)).truncate())
                            .on_hover_text(shown.display().to_string());
                    });
                });
            });
        }
    });
}
