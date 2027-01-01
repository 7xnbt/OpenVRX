//! Themes: the ones that come with OpenVRX, the user's own, and theme files.

use std::path::{Path, PathBuf};

use egui::{pos2, vec2, Align2, RichText, Sense, Stroke, StrokeKind, Ui, WidgetInfo, WidgetType};
use openvrx_brand::theme::{font, palette, Tone};
use openvrx_brand::widgets::{self, Btn};
use openvrx_brand::{icons, metrics};

use super::editors::{self, Pick};
use super::{change, example, PageCtx};
use crate::prefs::summary;
use crate::skin::BackgroundCache;
use crate::themes::{built_in, clean_name, file_name, Library, Theme};

/// Size of a theme's picture.
const TILE_W: f32 = 150.0;
const TILE_H: f32 = 84.0;
const GAP: f32 = 12.0;

/// What the groups remember.
#[derive(Default)]
pub struct State {
    /// Read when it is first shown.
    library: Option<Library>,
    /// The backgrounds of the tiles.
    backgrounds: Vec<BackgroundCache>,
    /// Name for the theme that is saved next.
    name: String,
    /// The theme that is being renamed, and its new name.
    renaming: Option<(PathBuf, String)>,
    /// The theme that is deleted when the user confirms it.
    deleting: Option<PathBuf>,
}

impl State {
    /// The user's themes.
    fn library(&mut self) -> &mut Library {
        let library = self.library.get_or_insert_with(|| Library::open(Library::folder()));
        library.refresh();
        library
    }
}

// ---------------------------------------------------------------------------
// Choosing a theme

/// The themes that come with OpenVRX, and the user's own.
fn all(ctx: &mut PageCtx<'_>) -> (Vec<Theme>, Vec<Theme>) {
    let own = ctx.state.personalize.themes.library().themes.iter().map(|saved| saved.theme.clone()).collect();
    (built_in(&ctx.prefs.skin), own)
}

/// The names of all of them in one line, for another page.
pub fn line(ui: &mut Ui, ctx: &mut PageCtx<'_>) {
    let (ready, own) = all(ctx);
    let themes = || ready.iter().chain(&own);
    let used = themes().position(|theme| theme.is_used(ctx.prefs));
    let name = used.and_then(|used| themes().nth(used)).map_or("Your own", |theme| theme.name.as_str());
    let mut chosen = None;
    widgets::setting_row(ui, "Theme", "", |ui| {
        egui::ComboBox::from_id_salt("theme-line").selected_text(name).width(ui.available_width()).truncate().show_ui(ui, |ui| {
            for (i, theme) in themes().enumerate() {
                if ui.selectable_label(used == Some(i), &theme.name).clicked() {
                    chosen = Some(theme.clone());
                }
            }
        });
    });
    if let Some(theme) = chosen {
        apply(ctx, &theme);
    }
}

pub fn show(ui: &mut Ui, ctx: &mut PageCtx<'_>) {
    let (ready, own) = all(ctx);
    let mut chosen = tiles(ui, ctx, &ready, 0);
    if !own.is_empty() {
        ui.add_space(6.0);
        ui.label(RichText::new("Yours").font(font::semibold(13.5)).color(palette().text));
        chosen = tiles(ui, ctx, &own, ready.len()).or(chosen);
    }
    if let Some(theme) = chosen {
        apply(ctx, &theme);
    }
}

/// Tiles of themes, `first` in the list of all; returns the one that was
/// clicked.
fn tiles(ui: &mut Ui, ctx: &mut PageCtx<'_>, themes: &[Theme], first: usize) -> Option<Theme> {
    let backgrounds = &mut ctx.state.personalize.themes.backgrounds;
    if backgrounds.len() < first + themes.len() {
        backgrounds.resize_with(first + themes.len(), BackgroundCache::small);
    }
    let width = ui.available_width();
    let columns = ((width + GAP) / (TILE_W + GAP)).floor().max(1.0);
    let w = ((width - GAP * (columns - 1.0)) / columns).floor();
    let mut chosen = None;
    for (row, themes) in themes.chunks(columns as usize).enumerate() {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = GAP;
            for (column, theme) in themes.iter().enumerate() {
                let background = &mut backgrounds[first + row * columns as usize + column];
                if tile(ui, ctx.prefs, theme, background, w, ctx.now) {
                    chosen = Some(theme.clone());
                }
            }
        });
        ui.add_space(4.0);
    }
    chosen
}

/// A theme's picture with its name; returns whether it was clicked.
fn tile(ui: &mut Ui, prefs: &crate::prefs::Prefs, theme: &Theme, background: &mut BackgroundCache, w: f32, now: f64) -> bool {
    let p = palette();
    let used = theme.is_used(prefs);
    let (rect, response) = ui.allocate_exact_size(vec2(w, TILE_H + font::grown(24.0)), Sense::click());
    response.widget_info(|| WidgetInfo::selected(WidgetType::SelectableLabel, true, used, &theme.name));
    if ui.is_rect_visible(rect) {
        // A theme needn't hold everything: the rest stays as it is.
        let mut shown = prefs.clone();
        theme.apply(&mut shown);
        let picture = rect.with_max_y(rect.top() + TILE_H);
        example::tile(ui, picture, &shown, background, now);
        let painter = ui.painter_at(rect.expand(4.0));
        let lit = used || response.hovered() || response.has_focus();
        let (line, color) = if lit { (2.0, p.accent) } else { (1.0, p.stroke_hi) };
        let outside = if lit { 1.5 } else { 0.0 };
        painter.rect_stroke(picture.expand(outside), metrics::corner(9), Stroke::new(line, color), StrokeKind::Outside);
        let (face, color) = if used { (font::semibold(13.0), p.text_strong) } else { (font::regular(13.0), p.text) };
        let y = rect.bottom() - font::grown(9.0);
        let mut x = rect.left() + 2.0;
        if used {
            let mark = painter.text(pos2(x, y), Align2::LEFT_CENTER, icons::CHECK, font::icon(13.0), p.accent_text);
            x = mark.right() + 5.0;
        }
        let name = widgets::elided(ui, &theme.name, face, color, rect.right() - x);
        painter.galley(pos2(x, y - name.size().y * 0.5), name, color);
    }
    response.on_hover_cursor(egui::CursorIcon::PointingHand).clicked()
}

/// Use a theme.
fn apply(ctx: &mut PageCtx<'_>, theme: &Theme) {
    ctx.state.personalize.message = None;
    let mut turned_off = false;
    change(ctx, format!("“{}” is in use.", theme.name), true, |prefs| turned_off = theme.apply(prefs));
    if turned_off {
        if let Some(undo) = &mut ctx.state.personalize.undo {
            undo.text.push_str(" Light and dark don't change by themselves any more.");
        }
    }
}

// ---------------------------------------------------------------------------
// The user's themes

pub fn show_library(ui: &mut Ui, ctx: &mut PageCtx<'_>) {
    save_row(ui, ctx);
    ui.add_space(4.0);
    saved_rows(ui, ctx);
    ui.horizontal_wrapped(|ui| {
        editors::pick_button(ui, ctx, "Import…", icons::DOWNLOAD_SIMPLE, Pick::ImportTheme);
        if ui.add(Btn::secondary("Open folder").icon(icons::FOLDER_OPEN).small()).clicked() {
            open_folder(ctx);
        }
    });
    let library = ctx.state.personalize.themes.library();
    if !library.problems.is_empty() {
        let text = format!("Some theme files can't be used as they are: {}", summary(&library.problems));
        widgets::callout(ui, icons::WARNING, Tone::Warn, &text);
    }
}

/// Save the look of now under a name.
fn save_row(ui: &mut Ui, ctx: &mut PageCtx<'_>) {
    let p = palette();
    let state = &mut ctx.state.personalize.themes;
    let suggested = state.library().free_name("My theme");
    let name = if state.name.trim().is_empty() { suggested.clone() } else { clean_name(&state.name) };
    let replaces = state.library().find(&name).map(|saved| saved.theme.name.clone());
    let mut save = false;
    ui.horizontal(|ui| {
        let button = if replaces.is_some() { "Replace" } else { "Save" };
        let width = ui.available_width() - font::grown(108.0) - ui.spacing().item_spacing.x;
        let field = ui.add(widgets::text_field(&mut state.name, suggested.as_str()).char_limit(crate::themes::MAX_NAME).desired_width(width));
        save = field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) && replaces.is_none();
        save |= ui.add(Btn::primary(button).icon(icons::FLOPPY_DISK)).on_hover_text("Keep the look you have now as a theme").clicked();
    });
    if let Some(other) = replaces {
        ui.label(RichText::new(format!("You already have “{other}”. Saving replaces it.")).font(font::regular(12.5)).color(p.warn));
    }
    if save {
        let theme = Theme::of(ctx.prefs, &name);
        let done = match state.library().save(&theme) {
            Ok(()) => {
                state.name.clear();
                (Tone::Ok, format!("Saved as “{}”. {}", theme.name, left_out(&theme)).trim_end().to_owned())
            }
            Err(why) => (Tone::Bad, format!("The theme isn't saved: {why}.")),
        };
        ctx.state.personalize.message = Some(done);
    }
}

/// A line per theme: its name and what can be done with its file.
fn saved_rows(ui: &mut Ui, ctx: &mut PageCtx<'_>) {
    enum Do {
        Rename(PathBuf, String),
        Delete(PathBuf),
        Export(PathBuf, String),
    }
    let p = palette();
    let state = &mut ctx.state.personalize.themes;
    let themes: Vec<(PathBuf, String)> = state.library().themes.iter().map(|saved| (saved.path.clone(), saved.theme.name.clone())).collect();
    if themes.is_empty() {
        ui.label(RichText::new("You have no themes of your own yet.").color(p.text_dim));
        return;
    }
    let mut wanted = None;
    for (path, name) in themes {
        let editing = state.renaming.as_ref().is_some_and(|(renaming, _)| *renaming == path);
        let asking = state.deleting.as_ref() == Some(&path);
        ui.horizontal(|ui| {
            if let Some((_, typed)) = state.renaming.as_mut().filter(|_| editing) {
                let width = ui.available_width() - font::grown(170.0);
                let field = ui.add(widgets::text_field(typed, name.as_str()).char_limit(crate::themes::MAX_NAME).desired_width(width));
                let entered = field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                if ui.add(Btn::secondary("Rename").small()).clicked() || entered {
                    wanted = Some(Do::Rename(path.clone(), typed.clone()));
                } else if ui.add(Btn::ghost("Cancel").small()).clicked() {
                    state.renaming = None;
                }
                return;
            }
            if asking {
                ui.label(RichText::new(format!("Delete “{name}”?")).color(p.text_strong));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.add(Btn::ghost("Keep").small()).clicked() {
                        state.deleting = None;
                    }
                    if ui.add(Btn::danger("Delete").icon(icons::TRASH).small()).on_hover_text("This can't be undone").clicked() {
                        wanted = Some(Do::Delete(path.clone()));
                    }
                });
                return;
            }
            let room = ui.available_width() - 3.0 * 40.0;
            let label = widgets::elided(ui, &name, font::regular(14.0), p.text, room.max(60.0));
            ui.label(label).on_hover_text(path.display().to_string());
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if widgets::icon_button(ui, icons::TRASH, "Delete").clicked() {
                    state.deleting = Some(path.clone());
                }
                if widgets::icon_button(ui, icons::EXPORT, "Save a copy somewhere else").clicked() {
                    wanted = Some(Do::Export(path.clone(), name.clone()));
                }
                if widgets::icon_button(ui, icons::PENCIL_SIMPLE, "Rename").clicked() {
                    state.renaming = Some((path.clone(), name.clone()));
                }
            });
        });
    }
    let done = match wanted {
        Some(Do::Rename(path, name)) => {
            state.renaming = None;
            state.library().rename(&path, &name).map_err(|why| format!("The theme isn't renamed: {why}."))
        }
        Some(Do::Delete(path)) => {
            state.deleting = None;
            state.library().delete(&path).map_err(|why| format!("The theme isn't deleted: {why}."))
        }
        Some(Do::Export(path, name)) => {
            editors::pick(ctx, Pick::ExportTheme(path), Some(&file_name(&name)));
            Ok(())
        }
        None => return,
    };
    ctx.state.personalize.message = done.err().map(|why| (Tone::Bad, why));
}

fn open_folder(ctx: &mut PageCtx<'_>) {
    let folder = Library::folder();
    match std::fs::create_dir_all(&folder) {
        Ok(()) => ctx.show_in_explorer(&folder),
        Err(e) => ctx.state.personalize.message = Some((Tone::Bad, format!("{} can't be created: {e}.", folder.display()))),
    }
}

/// Put a theme file into the library and use it.
pub fn import(ctx: &mut PageCtx<'_>, path: &Path) {
    let message = match ctx.state.personalize.themes.library().import(path) {
        Ok((theme, problems)) => {
            apply(ctx, &theme);
            if problems.is_empty() {
                (Tone::Ok, format!("Imported “{}”.", theme.name))
            } else {
                (Tone::Warn, format!("Imported “{}”, but not everything in it: {}", theme.name, summary(&problems)))
            }
        }
        Err(why) => (Tone::Bad, format!("That theme can't be used: {}.", why.trim_end_matches('.'))),
    };
    ctx.state.personalize.message = Some(message);
}

/// Write a copy of a theme of the library to a file.
pub fn export(ctx: &mut PageCtx<'_>, saved: &Path, to: &Path) {
    let library = ctx.state.personalize.themes.library();
    let message = match library.themes.iter().find(|theme| theme.path == saved).map(|found| &found.theme) {
        Some(theme) => match theme.save(to) {
            Ok(()) => (Tone::Ok, format!("Saved to {}. {}", to.display(), left_out(theme)).trim_end().to_owned()),
            Err(why) => (Tone::Bad, format!("The theme isn't exported: {why}.")),
        },
        None => (Tone::Bad, "The theme isn't exported: it isn't in the library any more.".to_owned()),
    };
    ctx.state.personalize.message = Some(message);
}

/// What somebody who gets the file has to know about pictures and fonts.
fn left_out(theme: &Theme) -> String {
    let mut files = theme.files();
    files.sort_unstable();
    files.dedup();
    match files.len() {
        0 => String::new(),
        1 => format!("{} isn't part of the file; on another PC, choose it there.", editors::name_of(files[0])),
        2 | 3 => {
            let names: Vec<String> = files.into_iter().map(editors::name_of).collect();
            format!("{} aren't part of the file; on another PC, choose them there.", names.join(" and "))
        }
        // Somebody with a picture for every icon.
        many => format!("Its {many} pictures and other files aren't part of the file; on another PC, choose them there."),
    }
}
