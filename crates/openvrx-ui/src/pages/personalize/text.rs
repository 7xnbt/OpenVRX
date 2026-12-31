//! The groups about text, shapes and sizes.

use std::sync::mpsc::{Receiver, TryRecvError};

use egui::{vec2, RichText, ScrollArea, Sense, Ui, WidgetInfo, WidgetType};
use openvrx_brand::look::{Corners, Density, FontChoice, Look};
use openvrx_brand::theme::{self, font, palette, with_alpha, Tone};
use openvrx_brand::widgets::{self, Btn};
use openvrx_brand::{icons, metrics};

use super::editors::{self, Pick};
use super::PageCtx;
use crate::prefs::Prefs;

/// Windows' fonts by name, or why they can't be listed.
type Fonts = Result<Vec<String>, String>;

/// What the groups remember.
#[derive(Default)]
pub struct State {
    /// The list of fonts is open.
    choosing: bool,
    fonts: Option<Fonts>,
    /// Listing them takes a moment, so a thread does it.
    listing: Option<Receiver<Fonts>>,
    search: String,
}

impl State {
    /// Start listing the fonts, or take the list when it is done.
    fn poll(&mut self, ctx: &egui::Context) {
        if self.fonts.is_some() {
            return;
        }
        let Some(listing) = &self.listing else {
            let (tx, rx) = std::sync::mpsc::channel();
            let ctx = ctx.clone();
            let spawned = std::thread::Builder::new().name("openvrx-fonts".into()).spawn(move || {
                // Nobody waits for it when the program ends meanwhile.
                let _ = tx.send(theme::system_fonts());
                ctx.request_repaint();
            });
            match spawned {
                Ok(_) => self.listing = Some(rx),
                Err(e) => self.fonts = Some(Err(format!("couldn't start a thread: {e}"))),
            }
            return;
        };
        let fonts = match listing.try_recv() {
            Ok(fonts) => fonts,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => Err("listing the fonts failed".to_owned()),
        };
        if let Err(why) = &fonts {
            tracing::warn!("{} fonts can't be listed: {why}", if cfg!(windows) { "Windows'" } else { "the installed" });
        }
        (self.fonts, self.listing) = (Some(fonts), None);
    }
}

// ---------------------------------------------------------------------------
// Text

pub fn reset_text(prefs: &mut Prefs) {
    prefs.text_scale = Prefs::default().text_scale;
    prefs.look.font = FontChoice::Default;
}

/// The size, also for another page.
pub fn size_line(ui: &mut Ui, prefs: &mut Prefs) {
    widgets::setting_row(ui, "Text size", "", |ui| {
        ui.add(widgets::slider(&mut prefs.text_scale, 0.85..=1.3).percent());
    });
}

pub fn show_text(ui: &mut Ui, ctx: &mut PageCtx<'_>) {
    size_line(ui, ctx.prefs);
    let state = &mut ctx.state.personalize.text;
    let name = ctx.prefs.look.font.name();
    widgets::setting_row(ui, "Font", "Signs the font doesn't have come from OpenVRX's own.", |ui| {
        let label = if state.choosing { "Close the list" } else { "Choose…" };
        if ui.add(Btn::secondary(label).icon(icons::TEXT_T)).clicked() {
            state.choosing = !state.choosing;
            state.search.clear();
        }
    });
    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new("Now").color(palette().text_dim));
        ui.label(RichText::new(name).font(font::semibold(14.0)).color(palette().text_strong));
    });
    if let Some(problem) = ctx.font_problem {
        widgets::callout(ui, icons::WARNING, Tone::Warn, problem);
    }
    if ctx.state.personalize.text.choosing {
        font_list(ui, ctx);
    }
    ui.horizontal_wrapped(|ui| {
        editors::pick_button(ui, ctx, "From a file…", icons::FOLDER_OPEN, Pick::Font);
        let own = ctx.prefs.look.font == FontChoice::Default;
        if ui.add_enabled(!own, Btn::ghost("OpenVRX's own font").small()).clicked() {
            ctx.prefs.look.font = FontChoice::Default;
        }
    });
}

/// Windows' fonts, with a search field above them.
fn font_list(ui: &mut Ui, ctx: &mut PageCtx<'_>) {
    const VISIBLE: f32 = 8.0;
    let p = palette();
    let state = &mut ctx.state.personalize.text;
    state.poll(ui.ctx());
    let fonts = match &state.fonts {
        Some(Ok(fonts)) => fonts,
        Some(Err(why)) => {
            widgets::callout(ui, icons::WARNING_CIRCLE, Tone::Bad, &format!("{} fonts can't be listed: {why}. You can still choose a file.", if cfg!(windows) { "Windows'" } else { "The installed" }));
            return;
        }
        None => {
            ui.horizontal(|ui| {
                widgets::spinner(ui, 18.0);
                ui.label(RichText::new("Looking for your fonts…").color(p.text_dim));
            });
            return;
        }
    };
    ui.add(widgets::text_field(&mut state.search, "Search fonts").desired_width(f32::INFINITY));
    let wanted = state.search.trim().to_lowercase();
    let found: Vec<&String> = fonts.iter().filter(|name| name.to_lowercase().contains(&wanted)).collect();
    let row_h = metrics::height(26.0);
    let mut chosen = None;
    egui::Frame::new().fill(p.well).corner_radius(metrics::corner(8)).inner_margin(4.0).show(ui, |ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        if found.is_empty() {
            ui.label(RichText::new(format!("None of your {} fonts is called that.", fonts.len())).color(p.text_dim));
            return;
        }
        ScrollArea::vertical().max_height(row_h * VISIBLE).auto_shrink([false, true]).show_rows(ui, row_h, found.len(), |ui, rows| {
            for name in &found[rows] {
                let current = matches!(&ctx.prefs.look.font, FontChoice::Family(family) if family == *name);
                if font_row(ui, name, current, row_h) {
                    chosen = Some((*name).clone());
                }
            }
        });
    });
    if let Some(name) = chosen {
        ctx.prefs.look.font = FontChoice::Family(name);
    }
}

fn font_row(ui: &mut Ui, name: &str, current: bool, height: f32) -> bool {
    let p = palette();
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::click());
    response.widget_info(|| WidgetInfo::selected(WidgetType::SelectableLabel, true, current, name));
    if current || response.hovered() || response.has_focus() {
        ui.painter().rect_filled(rect, metrics::corner(6), with_alpha(p.accent_soft, if current { 1.0 } else { 0.5 }));
    }
    let (face, color) = if current { (font::semibold(13.5), p.text_strong) } else { (font::regular(13.5), p.text) };
    let text = widgets::elided(ui, name, face, color, rect.width() - 16.0);
    ui.painter().galley(egui::pos2(rect.left() + 8.0, rect.center().y - text.size().y * 0.5), text, color);
    response.clicked()
}

// ---------------------------------------------------------------------------
// Shape and spacing

pub fn reset_shape(prefs: &mut Prefs) {
    let Look { corners, density, .. } = Look::default();
    prefs.set_look(Look { corners, density, ..prefs.look.clone() });
}

pub fn show_shape(ui: &mut Ui, ctx: &mut PageCtx<'_>) {
    let mut look = ctx.prefs.look.clone();
    widgets::setting_row(ui, "Corners", "", |ui| {
        widgets::segmented(ui, "corners", &mut look.corners, &Corners::ALL.map(|corners| (corners, corners.label())));
    });
    widgets::setting_row(ui, "Spacing", "How close together settings, lists and menus are", |ui| {
        widgets::segmented(ui, "density", &mut look.density, &Density::ALL.map(|density| (density, density.label())));
    });
    if look != ctx.prefs.look {
        // The status window has the corners too, unless it has its own.
        ctx.prefs.set_look(look);
    }
}

// ---------------------------------------------------------------------------
// Size and motion

pub fn reset_size(prefs: &mut Prefs) {
    let stock = Prefs::default();
    (prefs.zoom, prefs.reduce_motion) = (stock.zoom, stock.reduce_motion);
}

pub fn show_size(ui: &mut Ui, ctx: &mut PageCtx<'_>) {
    const SIZES: [(u32, &str); 5] = [(90, "90%"), (100, "100%"), (110, "110%"), (125, "125%"), (150, "150%")];
    widgets::setting_row(ui, "Interface size", "Every window with everything in it. Ctrl and + or − change it too.", |ui| {
        let mut percent = (ctx.prefs.zoom * 100.0).round() as u32;
        if widgets::segmented(ui, "zoom", &mut percent, &SIZES).changed() {
            ctx.prefs.zoom = percent as f32 / 100.0;
        }
    });
    if !SIZES.iter().any(|(percent, _)| *percent == (ctx.prefs.zoom * 100.0).round() as u32) {
        ui.label(RichText::new(format!("Now {:.0}%.", ctx.prefs.zoom * 100.0)).color(palette().text_dim));
    }
    widgets::setting_row(ui, "Reduce motion", "Turn off animations, pulsing and transitions", |ui| widgets::toggle(ui, &mut ctx.prefs.reduce_motion));
}
