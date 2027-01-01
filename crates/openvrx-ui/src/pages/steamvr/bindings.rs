//! Taking over the controller bindings that were chosen or made in SteamVR.
//! Their files are copied into OpenVRX's folder, so that they stay when
//! SteamVR goes.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver, TryRecvError};
use std::time::Duration;

use egui::{Align, Layout, RichText, Ui};
use openvrx_brand::icons;
use openvrx_brand::theme::{font, palette, Tone};
use openvrx_brand::widgets::{self, Btn};
use openvrx_config::RuntimeConfig;
use openvrx_input::editing::controller_label;
use openvrx_steamvr_import::bindings::{self, Found, Source, Usable};

use super::{note, Files, NO_STEAM};
use crate::app::{AppAction, Page};
use crate::pages::apps::bindings::{choose, folder_for, new_file};
use crate::pages::PageCtx;

/// The user's choices: the bindings of each application.
type Choices = BTreeMap<String, BTreeMap<String, PathBuf>>;

/// What the user has in OpenVRX for the same application and controller.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mine {
    Nothing,
    /// This very binding.
    Same,
    /// Another one.
    Other,
}

struct Row {
    found: Found,
    mine: Mine,
    /// It is to be imported.
    on: bool,
}

/// What the card remembers.
#[derive(Default)]
pub struct State {
    /// Reading SteamVR's files, while that goes on.
    reading: Option<Receiver<Result<Vec<Found>, String>>>,
    rows: Option<Result<Vec<Row>, String>>,
    /// The choices that the rows were compared with.
    compared: Option<Choices>,
    /// What came of the last import.
    done: Option<Result<String, String>>,
}

impl State {
    /// Read SteamVR's files on a thread of its own.
    fn read(&mut self, ctx: &egui::Context, files: &Files) {
        let (tx, rx) = channel();
        let (places, ctx) = (files.steamvr.clone(), ctx.clone());
        std::thread::spawn(move || {
            let found = places.as_ref().map_or_else(|| Err(NO_STEAM.to_owned()), bindings::read);
            // Nobody listens any more when the page's state is gone.
            let _ = tx.send(found);
            ctx.request_repaint();
        });
        (self.reading, self.compared) = (Some(rx), None);
    }

    #[cfg(test)]
    pub fn is_read(&self) -> bool {
        self.rows.is_some()
    }

    fn collect(&mut self) {
        let Some(reading) = &self.reading else { return };
        let found = match reading.try_recv() {
            Ok(found) => found,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => Err("SteamVR's bindings can't be read.".to_owned()),
        };
        let row = |found: Found| Row { on: found.in_use && found.binding.is_ok(), mine: Mine::Nothing, found };
        self.rows = Some(found.map(|found| found.into_iter().map(row).collect()));
        self.reading = None;
    }

    /// Compare what was found with what the user has, when that has changed.
    fn compare(&mut self, config: &RuntimeConfig) {
        let choices: Choices = config.applications.iter().map(|(key, profile)| (key.clone(), profile.bindings.clone())).collect();
        let Some(Ok(rows)) = &mut self.rows else { return };
        if self.compared.as_ref() == Some(&choices) {
            return;
        }
        for row in rows {
            let Ok(usable) = &row.found.binding else { continue };
            row.mine = match chosen(config, &row.found) {
                None => Mine::Nothing,
                Some(file) if is_same(file, usable) => Mine::Same,
                Some(_) => Mine::Other,
            };
            // The user's own choice is only replaced when they say so.
            row.on &= row.mine == Mine::Nothing;
        }
        self.compared = Some(choices);
    }
}

/// The key that OpenVRX has an application under: SteamVR doesn't tell upper
/// from lower case.
fn own_key(config: &RuntimeConfig, app_key: &str) -> String {
    config.applications.keys().find(|key| key.eq_ignore_ascii_case(app_key)).cloned().unwrap_or_else(|| app_key.to_owned())
}

/// The file the user has chosen for the same application and controller.
fn chosen<'a>(config: &'a RuntimeConfig, found: &Found) -> Option<&'a PathBuf> {
    let profile = config.applications.get(&own_key(config, &found.app_key))?;
    profile.bindings.iter().find(|(kind, _)| kind.eq_ignore_ascii_case(&found.controller)).map(|(_, file)| file)
}

fn is_same(file: &Path, usable: &Usable) -> bool {
    std::fs::read(file).is_ok_and(|bytes| bytes == usable.text.as_bytes())
}

/// Copy a binding into the application's folder below `root` and choose it.
/// One that is there already isn't copied again.
fn take(found: &Found, usable: &Usable, root: &Path, config: &mut RuntimeConfig) -> Result<(), String> {
    let key = own_key(config, &found.app_key);
    let folder = folder_for(root, &key);
    let there = std::fs::read_dir(&folder).into_iter().flatten().flatten().map(|entry| entry.path()).find(|file| is_same(file, usable));
    let file = match there {
        Some(file) => file,
        None => {
            let file = new_file(&folder, &found.controller, if usable.title.is_empty() { "SteamVR" } else { &usable.title });
            std::fs::create_dir_all(&folder)
                .and_then(|()| std::fs::write(&file, &usable.text))
                .map_err(|e| format!("{} can't be written: {e}", file.display()))?;
            file
        }
    };
    tracing::info!(app = key, controller = found.controller, file = %file.display(), "took over a binding of SteamVR");
    choose(config, &key, &found.controller, Some(file));
    Ok(())
}

/// Take over what is marked.  What went well stays when something else
/// doesn't.
fn import(ctx: &mut PageCtx<'_>) -> Result<String, String> {
    let root = ctx.state.steamvr.files().own.join("bindings");
    let mut config = super::config(ctx)?;
    let (mut taken, mut problems) = (0, Vec::new());
    if let Some(Ok(rows)) = &ctx.state.steamvr.bindings.rows {
        for row in rows.iter().filter(|row| row.on) {
            let Ok(usable) = &row.found.binding else { continue };
            match take(&row.found, usable, &root, &mut config) {
                Ok(()) => taken += 1,
                Err(problem) => problems.push(problem),
            }
        }
    }
    if taken > 0 {
        super::store(ctx, config)?;
    }
    if !problems.is_empty() {
        return Err(format!("{} imported. {}", count(taken), problems.join(" ")));
    }
    Ok(format!("{} imported. The files are in OpenVRX's folder now, so they stay without SteamVR. A game that runs uses them within a second.", count(taken)))
}

fn count(bindings: usize) -> String {
    if bindings == 1 { "1 binding".to_owned() } else { format!("{bindings} bindings") }
}

pub fn card(ui: &mut Ui, ctx: &mut PageCtx<'_>) {
    let files = ctx.state.steamvr.files();
    let state = &mut ctx.state.steamvr.bindings;
    if state.rows.is_none() && state.reading.is_none() {
        state.read(ui.ctx(), &files);
    }
    state.collect();
    let config = super::config(ctx);
    if let Ok(config) = &config {
        ctx.state.steamvr.bindings.compare(config);
    }
    widgets::card(ui, |ui| {
        let again = |ui: &mut Ui| {
            if widgets::icon_button(ui, icons::ARROWS_CLOCKWISE, "Look again").clicked() {
                let state = &mut ctx.state.steamvr.bindings;
                (state.rows, state.done) = (None, None);
            }
        };
        widgets::card_header(ui, icons::GAME_CONTROLLER, "Import controller bindings", None, again);
        let state = &mut ctx.state.steamvr.bindings;
        match &mut state.rows {
            None => {
                ui.horizontal(|ui| {
                    widgets::spinner(ui, 18.0);
                    note(ui, "Reading SteamVR's files…");
                });
                ui.ctx().request_repaint_after(Duration::from_millis(200));
            }
            Some(Err(why)) => note(ui, why),
            Some(Ok(rows)) if rows.is_empty() => note(ui, "You changed no buttons in SteamVR, so there is nothing to import"),
            Some(Ok(rows)) => {
                list(ui, rows);
                let marked = rows.iter().filter(|row| row.on).count();
                ui.add_space(4.0);
                let text = if marked == 0 { "Import bindings".to_owned() } else { format!("Import {}", count(marked)) };
                let button = ui.add_enabled(marked > 0 && config.is_ok(), Btn::primary(&text).icon(icons::DOWNLOAD_SIMPLE));
                if let Err(why) = &config {
                    button.on_disabled_hover_text(why);
                } else if button.clicked() {
                    let done = import(ctx);
                    ctx.state.steamvr.bindings.done = Some(done);
                }
            }
        }
        match &ctx.state.steamvr.bindings.done {
            None => {}
            Some(Ok(text)) => {
                widgets::callout(ui, icons::CHECK_CIRCLE, Tone::Ok, text);
                note(ui, "You can change them on the page of each app");
                if ui.add(Btn::ghost("Apps").icon(icons::APP_WINDOW).small()).clicked() {
                    ctx.state.apps.open = None;
                    ctx.actions.push(AppAction::Navigate(Page::Apps));
                }
            }
            Some(Err(why)) => widgets::callout(ui, icons::WARNING_CIRCLE, Tone::Bad, why),
        }
    });
}

/// What was found: in use, only saved, and what can't come along.
fn list(ui: &mut Ui, rows: &mut [Row]) {
    let is_usable = |row: &Row| row.found.binding.is_ok();
    let total = |rows: &[Row], which: &dyn Fn(&Row) -> bool| rows.iter().filter(|row| which(row)).count();
    let (in_use, saved, lost) = (
        total(rows, &|row| row.found.in_use && is_usable(row)),
        total(rows, &|row| !row.found.in_use && is_usable(row)),
        total(rows, &|row| !is_usable(row)),
    );
    if in_use == 0 {
        note(ui, "None of the bindings that SteamVR uses now can be imported.");
    }
    let mut marked = None;
    let mut some = |ui: &mut Ui, rows: &mut [Row], in_use: bool| {
        for (at, row) in rows.iter_mut().enumerate().filter(|(_, row)| row.found.in_use == in_use) {
            if let Ok(usable) = &row.found.binding {
                if entry(ui, &row.found, usable, row.mine, &mut row.on) && row.on {
                    marked = Some(at);
                }
            }
        }
    };
    some(ui, rows, true);
    if saved > 0 {
        let title = format!("Also saved in SteamVR ({saved})");
        egui::CollapsingHeader::new(RichText::new(title).color(palette().text)).id_salt("bindings-saved").show(ui, |ui| some(ui, rows, false));
    }
    if lost > 0 {
        let title = format!("Can't be imported ({lost})");
        egui::CollapsingHeader::new(RichText::new(title).color(palette().text)).id_salt("bindings-lost").show(ui, |ui| {
            for row in rows.iter() {
                if let Err(why) = &row.found.binding {
                    name(ui, &row.found);
                    note_small(ui, &format!("{} · {why}", controller_name(&row.found.controller)));
                    // It may well be the same one: SteamVR doesn't always say.
                    if row.found.in_use && rows.iter().any(|other| !other.found.in_use && is_usable(other) && is_for_same(&row.found, &other.found)) {
                        note_small(ui, "You also have a saved one, in the list above.");
                    }
                    ui.add_space(4.0);
                }
            }
        });
    }
    // There is one binding for each application and controller.
    if let Some(at) = marked {
        let chosen = rows[at].found.clone();
        for (other, row) in rows.iter_mut().enumerate() {
            row.on &= other == at || !is_for_same(&row.found, &chosen);
        }
    }
}

/// Whether both are for the same application and kind of controller.
fn is_for_same(a: &Found, b: &Found) -> bool {
    a.controller == b.controller && a.app_key.to_lowercase() == b.app_key.to_lowercase()
}

/// Said of a binding that can't do all that it does in SteamVR; the pointer
/// on it shows what.
const DIFFERS: &str = "Not quite the same as in SteamVR";

/// One that can be imported; true when its box was clicked.
fn entry(ui: &mut Ui, found: &Found, usable: &Usable, mine: Mine, on: &mut bool) -> bool {
    let mut changed = false;
    ui.horizontal_top(|ui| {
        changed = ui.add_enabled(mine != Mine::Same, egui::Checkbox::without_text(on)).changed();
        ui.with_layout(Layout::right_to_left(Align::Min), |ui| {
            match (mine, *on) {
                (Mine::Nothing, _) => {}
                (Mine::Same, _) => _ = widgets::pill(ui, "Imported", Tone::Ok),
                (Mine::Other, true) => _ = widgets::pill(ui, "Replaces your choice", Tone::Warn),
                (Mine::Other, false) => _ = widgets::pill(ui, "You chose another", Tone::Neutral),
            }
            ui.with_layout(Layout::top_down(Align::Min), |ui| {
                ui.spacing_mut().item_spacing.y = 1.0;
                if name(ui, found).clicked() && mine != Mine::Same {
                    *on = !*on;
                    changed = true;
                }
                let source = match found.source {
                    Source::Saved => "made or changed in SteamVR",
                    Source::Workshop => "from the Steam Workshop",
                    Source::File => "a file",
                };
                let title = if usable.title.is_empty() { String::new() } else { format!("\u{201C}{}\u{201D}, ", usable.title) };
                note_small(ui, &format!("{} · {title}{source}", controller_name(&found.controller)));
                if !usable.notes.is_empty() {
                    let differs = RichText::new(format!("{} {DIFFERS}", icons::INFO)).font(font::regular(12.0)).color(palette().text_dim);
                    ui.add(egui::Label::new(differs).wrap()).on_hover_text(usable.notes.join("\n"));
                }
            });
        });
    });
    ui.add_space(4.0);
    changed
}

fn name(ui: &mut Ui, found: &Found) -> egui::Response {
    let name = found.name.as_deref().unwrap_or(&found.app_key);
    ui.add(egui::Label::new(RichText::new(name).font(font::semibold(13.5)).color(palette().text)).truncate().sense(egui::Sense::click())).on_hover_text(&found.app_key)
}

fn note_small(ui: &mut Ui, text: &str) {
    ui.add(egui::Label::new(RichText::new(text).font(font::regular(12.0)).color(palette().text_dim)).wrap());
}

/// The name for people of a kind of controller, or of a tracker with its
/// place.
fn controller_name(kind: &str) -> String {
    match kind.strip_prefix("vive_tracker_") {
        Some(place) => format!("Tracker ({})", place.replace('_', " ")),
        None => controller_label(kind).to_owned(),
    }
}
