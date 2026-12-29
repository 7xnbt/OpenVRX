//! What several groups need to let somebody choose a color, a gradient or a
//! file.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, TryRecvError};
use std::time::Duration;

use egui::color_picker::{color_edit_button_srgba, Alpha};
use egui::{pos2, vec2, Id, Rect, RichText, Sense, Stroke, StrokeKind, Ui};
use openvrx_assets::own_picture;
use openvrx_brand::color::{Rgb, Swatches};
use openvrx_brand::look::FontChoice;
use openvrx_brand::own_icon::IconPlace;
use openvrx_brand::theme::{c, font, palette, Tone};
use openvrx_brand::widgets::{self, Btn};
use openvrx_brand::{icons, metrics};

use super::{button_icons, device_icons, themes, PageCtx};
use crate::platform;
use crate::skin::{FillKind, Gradient, Rgba8};
use crate::sound;

// ---------------------------------------------------------------------------
// Files

/// What a file is chosen for.
#[derive(Debug, Clone, PartialEq)]
pub enum Pick {
    /// The status window's background.
    Picture,
    /// The sky of the surroundings.
    Panorama,
    /// The sky of the surroundings in the headset.
    HeadsetPanorama,
    /// The icon of a kind of device, or of a single one.
    DeviceIcon(device_icons::Target),
    /// One of OpenVRX's own icons.
    ButtonIcon(IconPlace),
    Font,
    Sound,
    ImportTheme,
    /// Where to write a copy of a theme of the library.
    ExportTheme(PathBuf),
}

const PICTURES: (&str, &str) = ("Pictures", "*.png;*.jpg;*.jpeg;*.bmp;*.tga");
/// What [`import_picture`] can read.
const ANY_PICTURE: (&str, &str) =
    ("Pictures", "*.png;*.jpg;*.jpeg;*.gif;*.webp;*.bmp;*.ico;*.tif;*.tiff;*.tga;*.svg;*.heic;*.avif");
const ALL: (&str, &str) = ("All files", "*.*");
const THEMES: (&str, &str) = ("OpenVRX themes", "*.toml");

/// Let the user choose a file.  One dialog is open at a time.
pub fn pick(ctx: &mut PageCtx<'_>, pick: Pick, save_as: Option<&str>) {
    if ctx.state.personalize.picker.is_some() {
        return;
    }
    let rx = match &pick {
        Pick::Picture => platform::pick_file("Choose a background picture", &[PICTURES, ALL], None),
        Pick::Panorama | Pick::HeadsetPanorama => platform::pick_file("Choose a panorama picture", &[PICTURES, ALL], None),
        Pick::DeviceIcon(_) | Pick::ButtonIcon(_) => platform::pick_file("Choose a picture for this icon", &[ANY_PICTURE, ALL], None),
        Pick::Font => platform::pick_file("Choose a font", &[("Fonts", "*.ttf;*.otf;*.ttc"), ALL], None),
        Pick::Sound => platform::pick_file("Choose a sound", &[("Sounds", "*.wav"), ALL], None),
        Pick::ImportTheme => platform::pick_file("Import a theme", &[THEMES, ALL], None),
        Pick::ExportTheme(_) => platform::pick_file("Export a theme", &[THEMES], save_as),
    };
    ctx.state.personalize.picker = Some((pick, rx));
}

/// Read a picture of any kind and keep it as an icon, away from the interface:
/// a large photo takes a moment.
fn import_picture(chosen: PathBuf) -> Receiver<Result<PathBuf, String>> {
    let (tx, rx) = std::sync::mpsc::channel();
    let work = move || {
        let folder = own_picture::folder(&openvrx_core::logging::runtime_dir());
        let _ = tx.send(own_picture::import(&chosen, &folder).map_err(|why| why.to_string()));
    };
    if let Err(why) = std::thread::Builder::new().name("own-picture".into()).spawn(work) {
        tracing::warn!("a picture can't be read: {why}");
    }
    rx
}

/// Use the pictures that were read since the last time.
fn poll_pictures(ctx: &mut PageCtx<'_>) {
    for (pick, rx) in std::mem::take(&mut ctx.state.personalize.importing) {
        let picture = match rx.try_recv() {
            Ok(picture) => picture,
            Err(TryRecvError::Empty) => {
                ctx.state.personalize.importing.push((pick, rx));
                continue;
            }
            Err(TryRecvError::Disconnected) => Err("it couldn't be read".to_owned()),
        };
        match (picture, pick) {
            (Ok(picture), Pick::DeviceIcon(target)) => device_icons::use_picture(ctx.prefs, &target, picture),
            (Ok(picture), Pick::ButtonIcon(place)) => button_icons::use_picture(ctx.prefs, place, picture),
            (Ok(_), other) => tracing::error!("{other:?} isn't an icon"),
            (Err(why), _) => ctx.state.personalize.message = Some((Tone::Bad, format!("That picture can't be used: {why}."))),
        }
    }
}

/// A button that opens a file dialog, or the one that is open already.
pub fn pick_button(ui: &mut Ui, ctx: &mut PageCtx<'_>, label: &str, icon: &str, what: Pick) {
    let free = ctx.state.personalize.picker.is_none();
    let response = ui.add_enabled(free, Btn::secondary(label).icon(icon).small());
    if response.on_disabled_hover_text("Another file dialog is open.").clicked() {
        pick(ctx, what, None);
    }
}

/// Use the file that was chosen, once the dialog is closed.
pub fn poll_picker(ctx: &mut PageCtx<'_>) {
    poll_pictures(ctx);
    let state = &mut ctx.state.personalize;
    let Some((_, rx)) = &state.picker else { return };
    let chosen = match rx.try_recv() {
        Ok(chosen) => chosen,
        Err(TryRecvError::Empty) => return,
        Err(TryRecvError::Disconnected) => None,
    };
    let Some((pick, _)) = state.picker.take() else { return };
    let Some(path) = chosen else { return };
    state.message = None;
    match pick {
        Pick::Picture => {
            let background = &mut ctx.prefs.skin.background;
            (background.image, background.kind) = (Some(path), FillKind::Image);
        }
        Pick::DeviceIcon(_) | Pick::ButtonIcon(_) => wait_for(state, pick, import_picture(path)),
        Pick::Panorama => ctx.prefs.environment.panorama = Some(path),
        Pick::HeadsetPanorama => {
            if let Some(mut config) = ctx.config() {
                config.environment.panorama = Some(path);
                ctx.set_config(config);
            }
        }
        Pick::Font => ctx.prefs.look.font = FontChoice::File(path),
        Pick::Sound => match sound::check(&path) {
            Ok(()) => ctx.prefs.notices.sound_file = Some(path),
            Err(why) => state.message = Some((Tone::Bad, format!("That sound can't be used: {why}."))),
        },
        Pick::ImportTheme => themes::import(ctx, &path),
        Pick::ExportTheme(saved) => themes::export(ctx, &saved, &path),
    }
}

/// Use a picture once it is read.  The one chosen last for an icon counts,
/// however long another takes.
pub(super) fn wait_for(state: &mut super::State, pick: Pick, picture: Receiver<Result<PathBuf, String>>) {
    state.importing.retain(|(other, _)| *other != pick);
    state.importing.push((pick, picture));
}

/// Look again soon while a file is being chosen or read: neither can wake the
/// window, which sleeps while the runtime is stopped.
pub fn keep_awake(ui: &Ui, state: &super::State) {
    if state.picker.is_some() || !state.importing.is_empty() {
        ui.ctx().request_repaint_after(Duration::from_millis(100));
    }
}

/// The name of a file without its folder.
pub fn name_of(path: &Path) -> String {
    path.file_name().map_or_else(|| path.display().to_string(), |name| name.to_string_lossy().into_owned())
}

/// A file that was chosen, with a button that forgets it.  Returns whether it
/// was clicked.
pub fn chosen_file(ui: &mut Ui, path: &Path, forget: &str) -> bool {
    let mut clicked = false;
    ui.horizontal(|ui| {
        ui.label(RichText::new(icons::FILE).font(font::icon(15.0)).color(palette().text_dim));
        let room = (ui.available_width() - 40.0).max(60.0);
        let name = widgets::elided(ui, &name_of(path), font::regular(13.0), palette().text, room);
        ui.label(name).on_hover_text(path.display().to_string());
        clicked = widgets::icon_button(ui, icons::X, forget).clicked();
    });
    clicked
}

// ---------------------------------------------------------------------------
// Colors

/// Colors to choose from quickly, with their names.
fn suggestions(s: &Swatches) -> impl Iterator<Item = (&'static str, Rgb)> {
    s.named().into_iter().chain([("White", Rgb(255, 255, 255)), ("Ink", Rgb(18, 22, 26))])
}

/// Choose a color: with a picker, as a number like "#6D929B", or from the
/// palette.
pub fn color_row(ui: &mut Ui, id: &str, color: &mut Rgba8, swatches: &Swatches, alpha: bool) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        picker(ui, color, alpha);
        let mut rgb = color.rgb_part();
        if hex_field(ui, id, &mut rgb, true) {
            *color = with_color(*color, rgb);
        }
        ui.add_space(4.0);
        for (name, rgb) in suggestions(swatches) {
            if mini_swatch(ui, rgb, color.rgb_part() == rgb).on_hover_text(name).clicked() {
                *color = with_color(*color, rgb);
            }
        }
    });
}

/// `color` with the red, green and blue of `rgb`.
fn with_color(color: Rgba8, rgb: Rgb) -> Rgba8 {
    Rgba8([rgb.0, rgb.1, rgb.2, color.0[3]])
}

/// The button that opens the color picker.
fn picker(ui: &mut Ui, color: &mut Rgba8, alpha: bool) {
    let mut picked = color.color32();
    let mode = if alpha { Alpha::OnlyBlend } else { Alpha::Opaque };
    if color_edit_button_srgba(ui, &mut picked, mode).changed() {
        *color = Rgba8(picked.to_srgba_unmultiplied());
    }
}

/// A color as a button that opens the picker and as text, without the
/// palette.
pub fn color_field(ui: &mut Ui, id: &str, color: &mut Rgb) {
    let mut rgba = Rgba8::rgb(*color);
    picker(ui, &mut rgba, false);
    *color = rgba.rgb_part();
    hex_field(ui, id, color, true);
}

/// A color as text.  Returns whether another one was typed in.
fn hex_field(ui: &mut Ui, id: &str, color: &mut Rgb, strong: bool) -> bool {
    let p = palette();
    let id: Id = ui.id().with(("hex", id));
    // What is being typed, which needn't be a color yet.
    let typed: Option<String> = ui.data(|d| d.get_temp(id));
    let mut text = typed.unwrap_or_else(|| color.to_hex_string());
    let parsed = Rgb::parse_hex(&text);
    let ink = if parsed.is_none() {
        p.bad
    } else if strong {
        p.text
    } else {
        p.text_faint
    };
    let field = widgets::text_field(&mut text, "").id(id).font(font::mono(12.0)).text_color(ink).desired_width(font::grown(62.0));
    let response = ui.add(field);
    let mut changed = false;
    if response.changed() {
        if let Some(rgb) = Rgb::parse_hex(&text) {
            changed = rgb != *color;
            *color = rgb;
        }
    }
    // Asked before: egui's memory is locked inside the closure, and asking for
    // the focus there waits for that lock forever.
    let typing = response.has_focus();
    ui.data_mut(|d| if typing { d.insert_temp(id, text) } else { d.remove::<String>(id) });
    changed
}

/// A color on a settings line that is `automatic` unless the user chose one.
pub fn optional_color(ui: &mut Ui, title: &str, detail: &str, color: &mut Option<Rgb>, automatic: Rgb) {
    widgets::setting_row(ui, title, detail, |ui| {
        widgets::control_line(ui, |ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            let chosen = color.is_some();
            let reset = ui.add_enabled(chosen, Btn::ghost("").icon(icons::ARROW_COUNTER_CLOCKWISE).small());
            if reset.on_hover_text("Choose it automatically again").clicked() {
                *color = None;
            }
            let mut shown = Rgba8::rgb(color.unwrap_or(automatic));
            let before = shown;
            let mut rgb = shown.rgb_part();
            if hex_field(ui, title, &mut rgb, chosen) {
                shown = Rgba8::rgb(rgb);
            }
            picker(ui, &mut shown, false);
            if shown != before {
                *color = Some(shown.rgb_part());
            }
            if !chosen {
                ui.label(RichText::new("Automatic").font(font::regular(12.0)).color(palette().text_dim));
            }
        });
    });
}

fn mini_swatch(ui: &mut Ui, rgb: Rgb, selected: bool) -> egui::Response {
    let p = palette();
    let (rect, response) = ui.allocate_exact_size(vec2(18.0, 18.0), Sense::click());
    let painter = ui.painter();
    painter.rect(rect.shrink(1.0), metrics::corner(5), c(rgb), Stroke::new(1.0, p.stroke_hi), StrokeKind::Inside);
    if selected || response.hovered() {
        painter.rect_stroke(rect.expand(1.0), metrics::corner(6), Stroke::new(1.5, p.accent), StrokeKind::Outside);
    }
    response
}

// ---------------------------------------------------------------------------
// Gradients

/// The most colors a gradient can be given here.
const MOST_STOPS: usize = 4;

/// The colors of a gradient, its direction and its motion.
pub fn gradient(ui: &mut Ui, id: &str, g: &mut Gradient, swatches: &Swatches, angle: bool) {
    let p = palette();
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 18.0), Sense::hover());
    paint_gradient(ui, rect, g, ui.input(|i| i.time));
    ui.add_space(4.0);
    let mut remove = None;
    let count = g.stops.len();
    for (i, stop) in g.stops.iter_mut().enumerate() {
        ui.horizontal(|ui| {
            ui.label(RichText::new(format!("Color {}", i + 1)).color(p.text_dim));
            ui.add_space(6.0);
            color_row(ui, &format!("{id}-{i}"), stop, swatches, true);
            if count > 1 && widgets::icon_button(ui, icons::X, "Remove this color").clicked() {
                remove = Some(i);
            }
        });
    }
    if let Some(i) = remove {
        g.stops.remove(i);
    }
    ui.horizontal(|ui| {
        if g.stops.len() < MOST_STOPS && ui.add(Btn::ghost("Add color").icon(icons::PLUS).small()).clicked() {
            let last = *g.stops.last().unwrap_or(&Rgba8::rgb(swatches.sky));
            g.stops.push(last);
        }
        if g.stops.len() > 1 && ui.add(Btn::ghost("Reverse").icon(icons::ARROWS_LEFT_RIGHT).small()).clicked() {
            g.stops.reverse();
        }
    });
    if g.stops.len() < 2 {
        return;
    }
    if angle {
        widgets::setting_row(ui, "Angle", "", |ui| {
            ui.add(widgets::slider(&mut g.angle, 0.0..=360.0).suffix("°").step_by(1.0).decimals(0));
        });
    }
    widgets::setting_row(ui, "Animate colors", "Let the colors flow along the gradient", |ui| widgets::toggle(ui, &mut g.animate));
    if g.animate {
        widgets::setting_row(ui, "Speed", "", |ui| {
            ui.add(widgets::slider(&mut g.speed, 0.1..=4.0).logarithmic().suffix("×").decimals(2));
        });
    }
}

/// The gradient from its first color to its last, in a rounded box.
fn paint_gradient(ui: &Ui, rect: Rect, g: &Gradient, t: f64) {
    const COLUMNS: usize = 48;
    let radius = f32::from(metrics::corner_points(4));
    let phase = g.phase(t);
    // Columns of colored points, with extra ones where the corners curve.
    let corner = [0.0, 0.25, 0.5, 0.75, 1.0].map(|k| k * radius);
    let mut xs = corner.to_vec();
    xs.extend((1..COLUMNS).map(|i| radius + (rect.width() - 2.0 * radius) * i as f32 / COLUMNS as f32));
    xs.extend(corner.iter().rev().map(|x| rect.width() - x));
    let mut mesh = egui::Mesh::default();
    for (i, x) in xs.into_iter().enumerate() {
        let from_corner = radius - x.min(rect.width() - x).min(radius);
        let inset = radius - (radius * radius - from_corner * from_corner).max(0.0).sqrt();
        let color = g.at_unit([x / rect.width(), 0.5], phase);
        mesh.colored_vertex(pos2(rect.left() + x, rect.top() + inset), color);
        mesh.colored_vertex(pos2(rect.left() + x, rect.bottom() - inset), color);
        if i > 0 {
            let b = i as u32 * 2;
            mesh.add_triangle(b - 2, b - 1, b);
            mesh.add_triangle(b - 1, b + 1, b);
        }
    }
    let painter = ui.painter();
    painter.add(egui::Shape::mesh(mesh));
    painter.rect_stroke(rect, metrics::corner(4), Stroke::new(1.0, palette().stroke), StrokeKind::Inside);
    if g.animate {
        ui.ctx().request_repaint_after(Duration::from_millis(33));
    }
}
