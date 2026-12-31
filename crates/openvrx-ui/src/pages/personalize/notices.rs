//! The groups about notifications.

use std::path::{Path, PathBuf};

use egui::{RichText, Ui};
use openvrx_brand::icons;
use openvrx_brand::theme::{font, palette, Tone};
use openvrx_brand::widgets::{self, Btn};

use super::editors::{self, Pick};
use super::PageCtx;
use crate::app::AppAction;
use crate::model::Notice;
use crate::prefs::{NoticeLevel, NoticePlace, NoticeSound, Notices, Prefs};
use crate::sound;

/// What the groups remember.
#[derive(Default)]
pub struct State {
    /// Whether the chosen sound can be played, and when that was found out.
    checked: Option<(PathBuf, f64, Result<(), String>)>,
}

impl State {
    /// Whether a sound can be played.  Files come and go, so it is looked at
    /// again every few seconds.
    fn check(&mut self, file: &Path, now: f64) -> Result<(), String> {
        const AGAIN: f64 = 3.0;
        match &self.checked {
            Some((checked, at, result)) if checked == file && (0.0..AGAIN).contains(&(now - at)) => result.clone(),
            _ => {
                let result = sound::check(file);
                self.checked = Some((file.to_owned(), now, result.clone()));
                result
            }
        }
    }
}

pub fn reset_notices(prefs: &mut Prefs) {
    let (sound, sound_file) = (prefs.notices.sound, prefs.notices.sound_file.take());
    prefs.notices = Notices { sound, sound_file, ..Notices::default() };
}

pub fn show_notices(ui: &mut Ui, ctx: &mut PageCtx<'_>) {
    let p = palette();
    let notices = &mut ctx.prefs.notices;
    widgets::setting_row(ui, "Show", "Errors are always shown", |ui| {
        widgets::segmented(ui, "notice-level", &mut notices.level, &NoticeLevel::ALL.map(|level| (level, level.label())));
    });
    ui.label(RichText::new("Where").font(font::regular(14.0)).color(p.text_strong));
    widgets::chips(ui, "notice-place", &mut notices.place, &NoticePlace::ALL.map(|place| (place, place.label())));
    if notices.place == NoticePlace::StatusWindow {
        ui.label(
            RichText::new("At the bottom right of the screen while the status window is minimized.").font(font::regular(12.5)).color(p.text_dim),
        );
    }
    widgets::setting_row(ui, "How long", "Errors stay four seconds longer", |ui| {
        ui.add(widgets::slider(&mut notices.seconds, Notices::SECONDS).suffix(" s").step_by(1.0).decimals(0));
    });
    widgets::setting_row(ui, "At most", "The oldest makes room for a new one", |ui| {
        ui.add(widgets::slider(&mut notices.most, Notices::MOST).decimals(0));
    });
    if ui.add(Btn::secondary("Show an example").icon(icons::BELL_RINGING).small()).clicked() {
        let example = Notice::new(Tone::Info, "This is an example", "Notifications appear here, like this one.");
        ctx.actions.push(AppAction::NotifyExample(example));
    }
}

pub fn reset_sound(prefs: &mut Prefs) {
    let stock = Notices::default();
    (prefs.notices.sound, prefs.notices.sound_file) = (stock.sound, stock.sound_file);
}

pub fn show_sound(ui: &mut Ui, ctx: &mut PageCtx<'_>) {
    let notices = &mut ctx.prefs.notices;
    widgets::setting_row(ui, "Play a sound for", "Problems are warnings and errors", |ui| {
        widgets::segmented(ui, "notice-sound", &mut notices.sound, &NoticeSound::ALL.map(|sound| (sound, sound.label())));
    });
    if notices.sound == NoticeSound::Off {
        return;
    }
    let own = if cfg!(windows) { "Windows' own sounds" } else { "The desktop's own sounds" };
    match notices.sound_file.clone() {
        Some(file) => {
            if editors::chosen_file(ui, &file, if cfg!(windows) { "Use Windows' own sounds again" } else { "Use the desktop's own sounds again" }) {
                notices.sound_file = None;
            }
            if let Err(why) = ctx.state.personalize.notices.check(&file, ctx.now) {
                widgets::callout(ui, icons::WARNING_CIRCLE, Tone::Bad, &format!("It can't be played: {why}. {own} are used."));
            }
        }
        None => {
            ui.label(RichText::new(format!("{own} for information, warnings and errors")).color(palette().text_dim));
        }
    }
    ui.horizontal_wrapped(|ui| {
        editors::pick_button(ui, ctx, "Choose a .wav file…", icons::FOLDER_OPEN, Pick::Sound);
        if ui.add(Btn::ghost("Listen").icon(icons::PLAY).small()).clicked() {
            // A warning makes a sound in both settings.
            sound::play(&ctx.prefs.notices, Tone::Warn);
        }
    });
}
