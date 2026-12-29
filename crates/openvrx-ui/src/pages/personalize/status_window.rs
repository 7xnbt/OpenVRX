//! The groups about the status window, with a picture of it: its icons
//! depend on the devices that are on, so most changes couldn't be seen on the
//! window itself.

use egui::{vec2, Align, Align2, Layout, RichText, ScrollArea, Sense, Stroke, StrokeKind, Ui};
use openvrx_brand::logo::LogoPose;
use openvrx_brand::theme::{font, palette, Tone};
use openvrx_brand::widgets::{self, Btn};
use openvrx_brand::{icons, metrics, motion};

use super::editors::{self, Pick};
use super::{example, PageCtx};
use crate::devicon::DeviceIcons;
use crate::prefs::{Prefs, StatusLayout, Surfaces};
use crate::skin::{self, BackgroundCache, Basis, FillKind, GearSpin, IconAnimation, IconSkin, IconTint, ImageFit, Rgba8, Skin};
use crate::status::Preview;

/// What the groups remember.
#[derive(Default)]
pub struct State {
    preview: Preview,
    /// The preview has icons of its own: they are recolored for its
    /// background.
    icons: Option<DeviceIcons>,
    /// The backgrounds of the ready-made styles.
    styles: Vec<BackgroundCache>,
}

/// The skin these preferences would have if nothing was changed about it.
fn stock(prefs: &Prefs) -> Skin {
    Skin::stock(&Basis::of(&prefs.look))
}

/// The status window with example devices, drawn like the connected ones.
pub fn preview(ui: &mut Ui, ctx: &mut PageCtx<'_>) {
    let p = palette();
    let state = &mut ctx.state.personalize.status;
    let device_icons = state.icons.get_or_insert_with(|| DeviceIcons::new(ctx.library.clone()));
    let devices = example::devices(&ctx.model.devices);
    egui::Frame::new().fill(p.well).stroke(Stroke::new(1.0, p.stroke)).corner_radius(metrics::corner(12)).inner_margin(12.0).show(ui, |ui| {
        ScrollArea::horizontal().id_salt("status-preview").auto_shrink([false, true]).show(ui, |ui| {
            ui.vertical_centered(|ui| state.preview.show(ui, ctx.prefs, &devices, device_icons, ctx.now));
        });
        ui.vertical_centered(|ui| ui.label(RichText::new("Example devices, not yours").font(font::regular(12.0)).color(p.text_dim)));
    });
}

// ---------------------------------------------------------------------------
// What it shows

pub fn reset_content(prefs: &mut Prefs) {
    let stock = Prefs::default();
    prefs.status_layout = StatusLayout::default();
    prefs.status_graph = stock.status_graph;
    (prefs.skin.show_title, prefs.skin.always_on_top) = (stock.skin.show_title, stock.skin.always_on_top);
}

pub fn show_content(ui: &mut Ui, ctx: &mut PageCtx<'_>) {
    let p = palette();
    let Prefs { skin, status_layout: layout, status_graph, .. } = &mut *ctx.prefs;
    widgets::setting_row(ui, "Title", "Next to the logo", |ui| widgets::toggle(ui, &mut skin.show_title));
    if skin.show_title {
        ui.add(widgets::text_field(&mut layout.title, "OpenVRX").char_limit(StatusLayout::TITLE_LEN).desired_width(f32::INFINITY));
    }
    widgets::setting_row(ui, "Batteries", "A bar below each icon. It turns yellow and red when the battery gets low.", |ui| {
        widgets::toggle(ui, &mut layout.batteries);
    });
    widgets::setting_row(ui, "Performance graph", "Docked below the device icons", |ui| widgets::toggle(ui, status_graph));
    widgets::setting_row(ui, "Always on top", "Keep the status window above other windows", |ui| widgets::toggle(ui, &mut skin.always_on_top));
    ui.add_space(4.0);
    ui.label(RichText::new("Icons, from left to right").font(font::semibold(13.5)).color(p.text));
    let mut moved = None;
    let last = layout.order.len() - 1;
    for (i, kind) in layout.order.clone().into_iter().enumerate() {
        ui.horizontal(|ui| {
            let mut shown = layout.shows(kind);
            let eye = if shown { icons::EYE } else { icons::EYE_SLASH };
            if widgets::icon_button(ui, eye, if shown { "Hide" } else { "Show" }).clicked() {
                shown = !shown;
                layout.show(kind, shown);
            }
            ui.label(RichText::new(kind.label()).color(if shown { p.text } else { p.text_faint }));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                for (by, icon, hint, possible) in [(1, icons::ARROW_DOWN, "Further right", i < last), (-1, icons::ARROW_UP, "Further left", i > 0)] {
                    let button = Btn::ghost("").icon(icon).small();
                    if ui.add_enabled(possible, button).on_hover_text(hint).clicked() {
                        moved = Some((kind, by));
                    }
                }
            });
        });
    }
    if let Some((kind, by)) = moved {
        layout.shift(kind, by);
    }
    if !layout.hidden.is_empty() {
        ui.label(RichText::new("If something is wrong with a hidden headset, the window still says so.").font(font::regular(12.5)).color(p.text_dim));
    }
}

// ---------------------------------------------------------------------------
// Styles

pub fn show_styles(ui: &mut Ui, ctx: &mut PageCtx<'_>) {
    const COLUMNS: usize = 3;
    const GAP: f32 = 10.0;
    const HEIGHT: f32 = 58.0;
    let p = palette();
    let look = ctx.prefs.look.clone();
    let styles = Skin::presets(&Basis::of(&look));
    let backgrounds = &mut ctx.state.personalize.status.styles;
    backgrounds.resize_with(styles.len(), BackgroundCache::small);
    let w = ((ui.available_width() - GAP * (COLUMNS as f32 - 1.0)) / COLUMNS as f32).floor();
    let mut chosen = None;
    for (styles, backgrounds) in styles.chunks(COLUMNS).zip(backgrounds.chunks_mut(COLUMNS)) {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = GAP;
            for ((name, style), background) in styles.iter().zip(backgrounds) {
                let style = ctx.prefs.skin.restyled(style.clone());
                let used = ctx.prefs.skin == style;
                let (rect, response) = ui.allocate_exact_size(vec2(w, HEIGHT + font::grown(24.0)), Sense::click());
                response.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::SelectableLabel, true, used, *name));
                let window = rect.with_max_y(rect.top() + HEIGHT).shrink(2.0);
                let painter = ui.painter_at(rect.expand(4.0));
                let radius = example::status_window(&painter, window, &style, &look, background, ctx.now);
                if used || response.hovered() || response.has_focus() {
                    painter.rect_stroke(window.expand(2.0), radius, Stroke::new(2.0, p.accent), StrokeKind::Outside);
                }
                let (face, color) = if used { (font::semibold(12.5), p.accent_text) } else { (font::regular(12.5), p.text) };
                let at = egui::pos2(rect.left() + 2.0, rect.bottom() - font::grown(9.0));
                painter.text(at, Align2::LEFT_CENTER, *name, face, color);
                if response.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                    chosen = Some((*name, style));
                }
            }
        });
        ui.add_space(4.0);
    }
    if let Some((name, style)) = chosen {
        super::change(ctx, format!("The status window has the style “{name}”."), true, |prefs| prefs.skin = style);
    }
}

// ---------------------------------------------------------------------------
// Background

pub fn reset_background(prefs: &mut Prefs) {
    prefs.skin.background = stock(prefs).background;
    prefs.surfaces = Surfaces::default();
}

pub fn show_background(ui: &mut Ui, ctx: &mut PageCtx<'_>) {
    let swatches = ctx.prefs.look.swatches;
    let background = &mut ctx.prefs.skin.background;
    widgets::segmented(ui, "bg-kind", &mut background.kind, &FillKind::ALL.map(|kind| (kind, kind.label())));
    ui.add_space(8.0);
    match background.kind {
        FillKind::Solid => {
            if let Some(color) = background.gradient.stops.first_mut() {
                editors::color_row(ui, "bg-color", color, &swatches, true);
            }
        }
        FillKind::Linear => editors::gradient(ui, "bg", &mut background.gradient, &swatches, true),
        FillKind::Radial => {
            editors::gradient(ui, "bg", &mut background.gradient, &swatches, false);
            let [x, y] = &mut background.center;
            widgets::setting_row(ui, "Center, from the left", "", |ui| {
                ui.add(widgets::slider(x, 0.0..=1.0).percent());
            });
            widgets::setting_row(ui, "Center, from the top", "", |ui| {
                ui.add(widgets::slider(y, 0.0..=1.0).percent());
            });
        }
        FillKind::Image => picture(ui, ctx),
    }
    ui.add_space(4.0);
    ui.label(RichText::new("Use it behind other things too").font(font::semibold(13.5)).color(palette().text));
    let surfaces = &mut ctx.prefs.surfaces;
    for (title, detail, on) in [
        ("Menus", "", &mut surfaces.menus),
        ("Notifications", "", &mut surfaces.notifications),
        ("Settings", "Behind the list of categories on the left", &mut surfaces.sidebar),
    ] {
        widgets::setting_row(ui, title, detail, |ui| widgets::toggle(ui, on));
    }
}

/// The picture behind the status window.
fn picture(ui: &mut Ui, ctx: &mut PageCtx<'_>) {
    if let Some(path) = ctx.prefs.skin.background.image.clone() {
        if editors::chosen_file(ui, &path, "Don't use this picture") {
            ctx.prefs.skin.background.image = None;
        }
    }
    editors::pick_button(ui, ctx, "Choose a picture…", icons::IMAGE, Pick::Picture);
    if let Some(problem) = ctx.skin_error.filter(|_| ctx.prefs.skin.background.image.is_some()) {
        widgets::callout(ui, icons::WARNING_CIRCLE, Tone::Bad, &format!("The picture can't be shown: {problem}"));
    }
    let background = &mut ctx.prefs.skin.background;
    widgets::setting_row(ui, "Fit", "", |ui| {
        widgets::segmented(ui, "bg-fit", &mut background.fit, &ImageFit::ALL.map(|fit| (fit, fit.label())));
    });
    widgets::setting_row(ui, "Veil", "Makes the picture darker in dark mode and lighter in light mode, so text stays readable", |ui| {
        ui.add(widgets::slider(&mut background.dim, 0.0..=0.8).percent());
    });
}

// ---------------------------------------------------------------------------
// Shape and text

pub fn reset_shape(prefs: &mut Prefs) {
    let Skin { corner_radius, border, shadow, opacity, text, .. } = stock(prefs);
    prefs.skin = Skin { corner_radius, border, shadow, opacity, text, ..prefs.skin.clone() };
}

pub fn show_shape(ui: &mut Ui, ctx: &mut PageCtx<'_>) {
    let swatches = ctx.prefs.look.swatches;
    let skin = &mut ctx.prefs.skin;
    widgets::setting_row(ui, "Roundness", "", |ui| {
        ui.add(widgets::slider(&mut skin.corner_radius, 0.0..=40.0).suffix(" px").step_by(1.0).decimals(0));
    });
    widgets::setting_row(ui, "Border", "", |ui| widgets::toggle(ui, &mut skin.border.enabled));
    if skin.border.enabled {
        widgets::setting_row(ui, "Border width", "", |ui| {
            ui.add(widgets::slider(&mut skin.border.width, 0.5..=8.0).suffix(" px").step_by(0.5).decimals(1));
        });
        editors::color_row(ui, "border", &mut skin.border.color, &swatches, true);
    }
    widgets::setting_row(ui, "Shadow", "", |ui| widgets::toggle(ui, &mut skin.shadow));
    widgets::setting_row(ui, "Opacity", "How much of the desktop shows through the window", |ui| {
        ui.add(widgets::slider(&mut skin.opacity, 0.4..=1.0).percent());
    });
    let mut own = skin.text.is_some();
    widgets::setting_row(ui, "Own text color", "Off: one that can be read on the background", |ui| widgets::toggle(ui, &mut own));
    if own {
        let color = skin.text.get_or_insert(Rgba8::rgb(swatches.slate));
        editors::color_row(ui, "text", color, &swatches, false);
    } else {
        skin.text = None;
    }
}

// ---------------------------------------------------------------------------
// Logo

pub fn reset_logo(prefs: &mut Prefs) {
    prefs.skin.logo = stock(prefs).logo;
}

pub fn show_logo(ui: &mut Ui, ctx: &mut PageCtx<'_>) {
    let p = palette();
    let swatches = ctx.prefs.look.swatches;
    let logo = &mut ctx.prefs.skin.logo;
    let now = ctx.now;
    ui.horizontal(|ui| {
        let (rect, _) = ui.allocate_exact_size(vec2(84.0, 84.0), Sense::hover());
        ui.painter().rect_filled(rect, metrics::corner(14), p.surface_hi);
        let turns = logo.spin != GearSpin::Off && !motion::reduce_motion();
        let angle = if turns { (now as f32 * 1.4) % std::f32::consts::TAU } else { 0.0 };
        skin::paint_logo(ui.painter(), rect.shrink(10.0), logo, &LogoPose { gear_angle: angle, ..LogoPose::LIT }, now, 1.0);
        if turns {
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(33));
        }
        ui.add_space(8.0);
        ui.vertical(|ui| {
            widgets::setting_row(ui, "Turn the gear", "", |ui| {
                widgets::segmented(ui, "gear-spin", &mut logo.spin, &GearSpin::ALL.map(|spin| (spin, spin.label())));
            });
            widgets::setting_row(ui, "Size", "", |ui| {
                ui.add(widgets::slider(&mut logo.size, 14.0..=28.0).suffix(" px").step_by(1.0).decimals(0));
            });
        });
    });
    let heading = |ui: &mut Ui, text: &str| {
        ui.add_space(6.0);
        ui.label(RichText::new(text).font(font::semibold(13.5)).color(p.text));
    };
    heading(ui, "Headset");
    ui.push_id("visor", |ui| editors::gradient(ui, "visor", &mut logo.visor, &swatches, true));
    heading(ui, "Gear");
    ui.push_id("gear", |ui| editors::gradient(ui, "gear", &mut logo.gear, &swatches, true));
    heading(ui, "Lenses");
    editors::color_row(ui, "lens", &mut logo.lens, &swatches, false);
}

// ---------------------------------------------------------------------------
// Device icons

pub fn reset_icons(prefs: &mut Prefs) {
    // Those of single devices are a group of their own.
    let IconSkin { kinds, devices, .. } = std::mem::take(&mut prefs.skin.icons);
    prefs.skin.icons = IconSkin { kinds, devices, ..stock(prefs).icons };
}

pub fn show_icons(ui: &mut Ui, ctx: &mut PageCtx<'_>) {
    const TINTS: [(IconTint, &str); 5] = [
        (IconTint::Original, "Original"),
        (IconTint::Theme, "Theme"),
        (IconTint::Role, "By device"),
        (IconTint::Custom, "One color"),
        (IconTint::Gradient, "Gradient"),
    ];
    let swatches = ctx.prefs.look.swatches;
    let style = &mut ctx.prefs.skin.icons;
    ui.label(RichText::new("Color").font(font::regular(14.0)).color(palette().text_strong));
    let place = "Used in the status window, in Settings → Devices and for the devices in the headset's dashboard.";
    ui.label(RichText::new(place).font(font::regular(12.5)).color(palette().text_dim));
    widgets::chips(ui, "icon-tint", &mut style.tint, &TINTS);
    let explained = match style.tint {
        IconTint::Original => {
            "As SteamVR draws them: green while all is well. Outside the status window, devices that are off get lighter where they couldn't be seen."
        }
        IconTint::Theme => "The palette's slate, or its sky on a dark background.",
        IconTint::Role => "A color per kind of device, set in Colors → Device colors.",
        IconTint::Custom => "The same for all devices. Outside the status window it gets darker or lighter where it couldn't be seen.",
        IconTint::Gradient => {
            "The same for all devices. Outside the status window its colors get darker or lighter where they couldn't be seen. \
             In the headset, and with Reduce motion on, they stand still."
        }
    };
    ui.label(RichText::new(format!("{explained} Warnings and errors keep their own colors.")).font(font::regular(12.5)).color(palette().text_dim));
    match style.tint {
        IconTint::Custom => editors::color_row(ui, "icons", &mut style.color, &swatches, false),
        IconTint::Gradient => editors::gradient(ui, "icons", &mut style.gradient, &swatches, true),
        IconTint::Original | IconTint::Theme | IconTint::Role => {}
    }
    widgets::setting_row(ui, "Size", "In the status window. 32 px is SteamVR's size.", |ui| {
        ui.add(widgets::slider(&mut style.size, 24.0..=96.0).suffix(" px").step_by(1.0).decimals(0));
    });
    widgets::setting_row(ui, "Spacing", "In the status window", |ui| {
        ui.add(widgets::slider(&mut style.spacing, 4.0..=40.0).suffix(" px").step_by(1.0).decimals(0));
    });
    widgets::setting_row(ui, "Blink while searching", "Until tracking is found, like in SteamVR", |ui| widgets::toggle(ui, &mut style.blink));
    ui.label(RichText::new("Animation").font(font::regular(14.0)).color(palette().text_strong));
    const MOVES: [(IconAnimation, &str); 5] = [
        (IconAnimation::Still, IconAnimation::Still.label()),
        (IconAnimation::Breathe, IconAnimation::Breathe.label()),
        (IconAnimation::Pulse, IconAnimation::Pulse.label()),
        (IconAnimation::Bob, IconAnimation::Bob.label()),
        (IconAnimation::Sway, IconAnimation::Sway.label()),
    ];
    widgets::chips(ui, "icon-animation", &mut style.animation, &MOVES);
    if style.animation == IconAnimation::Still {
        return;
    }
    let explained = "Icons of connected devices move all the time, in the status window and in Settings → Devices. Not with Reduce motion on.";
    ui.label(RichText::new(explained).font(font::regular(12.5)).color(palette().text_dim));
    widgets::setting_row(ui, "Speed", "", |ui| {
        ui.add(widgets::slider(&mut style.animation_speed, IconSkin::ANIMATION_SPEED).suffix("×").decimals(2));
    });
    widgets::setting_row(ui, "Strength", "", |ui| ui.add(widgets::slider(&mut style.animation_strength, 0.0..=1.0).percent()));
    widgets::setting_row(ui, "One after another", "A wave across the icons", |ui| widgets::toggle(ui, &mut style.animation_wave));
}
