//! Updates of OpenVRX itself: the lines about them that any page can have, and
//! the card on the About page when there is something to do.
//!
//! openvrx-update does the work on threads of its own.  The app closes itself
//! once an installer runs, see `app/updating.rs`.

use std::time::{Duration, SystemTime};

use egui::{vec2, RichText, Ui};
use openvrx_brand::icons;
use openvrx_brand::theme::{font, palette, Tone};
use openvrx_brand::widgets::{self, Btn};
use openvrx_update::handover::Request;
use openvrx_update::{Activity, Newer, Problem, Updater, Version, View};

use super::{PageCtx, PageState};
use crate::app::AppAction;
use crate::model::Model;
use crate::platform;

/// Whether OpenVRX updates itself here.  On Linux the package does it, and on
/// macOS nobody.
const HERE: bool = cfg!(windows);

/// This version, with what a build for trying out has after its numbers.
pub const OWN: &str = env!("CARGO_PKG_VERSION");

/// Said while a game runs, as it ends with the runtime.
const ENDS_GAME: &str = "This closes the game that is running.";
/// The same below the reason why an update failed, which has closed nothing.
const AGAIN_ENDS_GAME: &str = "Trying again closes the game that is running.";

/// What is known about updates.
#[derive(Default)]
pub struct State {
    /// `None` in tests and on the screenshot tour, which ask nobody.
    updater: Option<Updater>,
    /// What there is to show in this frame.
    pub view: View,
}

impl State {
    /// Show what `updater` finds out from now on.
    pub fn start(&mut self, updater: Option<Updater>) {
        self.updater = updater;
        self.step(true);
    }

    /// Take over what is new; `automatic`: whether to look for newer versions
    /// without being told.
    pub fn step(&mut self, automatic: bool) {
        if let Some(updater) = &self.updater {
            updater.set_automatic(automatic);
            self.view = updater.view();
        }
    }

    /// Start the installer that was downloaded.
    pub fn install(&mut self, request: Request) {
        if let Some(updater) = &self.updater {
            updater.install(request);
            self.view = updater.view();
        }
    }

    /// Say why the installer gave up.
    pub fn failed(&mut self, problem: String) {
        if let Some(updater) = &self.updater {
            updater.failed(problem.clone());
        }
        self.view.activity = Activity::UpdateFailed(Problem::Other(problem));
    }

    /// The version that is newer than this one, if there is one.
    pub fn newer(&self) -> Option<Version> {
        self.view.newer.map(|newer| newer.version)
    }

    /// Whether there is more to show than that OpenVRX is up to date.
    pub fn needs_card(&self) -> bool {
        self.view.newer.is_some() || self.view.activity.is_update() || matches!(self.view.activity, Activity::UpdateFailed(_))
    }

    /// The user clicked on what was offered.
    pub(crate) fn take(&mut self, offer: Offer) {
        let Some(updater) = &self.updater else { return };
        match offer {
            Offer::Check => updater.check(),
            Offer::Update | Offer::TryAgain => updater.update(),
            Offer::Cancel => updater.cancel(),
            Offer::Nothing => {}
        }
        self.view = updater.view();
    }
}

/// What an update that was downloaded waits for, as a sentence.  Until then
/// OpenVRX doesn't close for it.
pub fn waits_for(state: &PageState, model: &Model, now: f64) -> Option<&'static str> {
    // The rest of a firmware update runs in this program.
    let firmware = state.tools.firmware.busy();
    // A play area is saved when it is done.  The page before the first step
    // opens by itself and has nothing to lose.  One that was left can be gone
    // on with for a while.
    let room = state.room.goes_on(now) || model.room_status.set_up_by.is_some() || model.room_status.left;
    // The runtime ends with OpenVRX, and no dongle waits without it.
    let pairing = state.tools.pairing.is_under_way(now);
    let reasons = [
        (firmware, "It is installed as soon as the firmware update is done."),
        (room, "It is installed as soon as the room setup is done."),
        (pairing, "It is installed as soon as the pairing is over."),
    ];
    reasons.into_iter().find_map(|(is_so, text)| is_so.then_some(text))
}

/// Whether an update would close a game.
fn is_playing(model: &Model) -> bool {
    model.connected() && model.live.scene().is_some()
}

/// The switch, and what is known with a button for what can be done.
pub fn rows(ui: &mut Ui, ctx: &mut PageCtx<'_>) {
    if switch(ui, ctx) {
        state_row(ui, ctx);
    }
}

/// The switch alone.  Returns `false`, with a line about it, where OpenVRX
/// doesn't update itself.
pub(super) fn switch(ui: &mut Ui, ctx: &mut PageCtx<'_>) -> bool {
    if !HERE {
        let how = if platform::PREVIEW {
            "OpenVRX doesn't update itself on macOS. New versions are on its GitHub page."
        } else {
            "Updates come with the package that OpenVRX was installed with."
        };
        ui.label(RichText::new(how).color(palette().text_dim));
        return false;
    }
    let detail = "Asks GitHub for the newest version. Nothing about you is sent.";
    if widgets::setting_row(ui, "Check for updates", detail, |ui| widgets::toggle(ui, &mut ctx.prefs.check_for_updates)).changed() {
        ctx.actions.push(AppAction::SavePrefs);
    }
    true
}

/// What the user can do now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Offer {
    Check,
    Update,
    TryAgain,
    Cancel,
    Nothing,
}

/// One line about what is known.
fn state_row(ui: &mut Ui, ctx: &mut PageCtx<'_>) {
    let (playing, waits) = (is_playing(ctx.model), waits_for(ctx.state, ctx.model, ctx.now));
    let updates = &mut ctx.state.updates;
    let (title, detail, offer) = line(&updates.view, playing, waits, SystemTime::now());
    let clicked = widgets::setting_row(ui, &title, &detail, |ui| match offer {
        Offer::Check => ui.add(Btn::secondary("Check now").icon(icons::ARROWS_CLOCKWISE)).clicked(),
        Offer::Update => ui.add(Btn::primary("Update").icon(icons::DOWNLOAD_SIMPLE)).clicked(),
        Offer::TryAgain => ui.add(Btn::primary("Try again").icon(icons::ARROWS_CLOCKWISE)).clicked(),
        Offer::Cancel => ui.add(Btn::secondary("Cancel")).clicked(),
        Offer::Nothing => {
            widgets::spinner(ui, 20.0);
            false
        }
    });
    if clicked {
        updates.take(offer);
    }
}

/// Title, explanation and button of that line.  `playing`: a game would be
/// closed; `waits`: what an update waits for.
fn line(view: &View, playing: bool, waits: Option<&str>, now: SystemTime) -> (String, String, Offer) {
    let named = |version: Option<Newer>| version.map_or("the update".to_owned(), |newer| format!("OpenVRX {}", newer.version));
    let own = format!("You have {OWN}.");
    let with_the_game = |text: String, warning: &str| {
        let dot = if text.ends_with(['.', '?']) { "" } else { "." };
        if playing { format!("{text}{dot} {warning}") } else { text }
    };
    match &view.activity {
        Activity::Checking => ("Looking for a newer version".into(), own, Offer::Nothing),
        Activity::Downloading { done, total } => {
            (format!("Downloading {}", named(view.newer)), with_the_game(progress(*done, *total), ENDS_GAME), Offer::Cancel)
        }
        Activity::Ready if waits.is_some() => {
            (format!("{} was downloaded", named(view.newer)), with_the_game(waits.unwrap_or_default().into(), ENDS_GAME), Offer::Cancel)
        }
        Activity::Ready | Activity::Starting | Activity::Started => {
            (format!("Installing {}", named(view.newer)), "OpenVRX closes and starts again.".into(), Offer::Nothing)
        }
        Activity::UpdateFailed(problem) => ("The update didn't work".into(), with_the_game(problem.to_string(), AGAIN_ENDS_GAME), Offer::TryAgain),
        Activity::Nothing | Activity::CheckFailed(_) if view.newer.is_some() => {
            let detail = with_the_game(format!("{own} OpenVRX closes and starts again."), ENDS_GAME);
            (format!("{} is available", named(view.newer)), detail, Offer::Update)
        }
        Activity::CheckFailed(problem) => ("Couldn't look for a newer version".into(), problem.to_string(), Offer::Check),
        Activity::Nothing => match view.checked {
            Some(at) => ("OpenVRX is up to date".into(), format!("Checked {}.", ago(at, now)), Offer::Check),
            None => (format!("OpenVRX {OWN}"), "GitHub wasn't asked for a newer version yet.".into(), Offer::Check),
        },
    }
}

/// The card for the top of the About page.  Only drawn when there is more to
/// say than the lines do, see [`State::needs_card`].
pub(super) fn card(ui: &mut Ui, ctx: &mut PageCtx<'_>) {
    let p = palette();
    let (playing, waits) = (is_playing(ctx.model), waits_for(ctx.state, ctx.model, ctx.now));
    let updates = &mut ctx.state.updates;
    let view = updates.view.clone();
    let named = view.newer.map_or("the update".to_owned(), |newer| format!("OpenVRX {}", newer.version));
    let small = |text: String| RichText::new(text).font(font::regular(12.5)).color(p.text_dim);
    let link = |ui: &mut Ui, text: &str| {
        if let Some(newer) = view.newer {
            let page = openvrx_update::page(newer.version);
            ui.hyperlink_to(RichText::new(text).font(font::regular(12.5)), &page).on_hover_text(format!("{page}, in your browser"));
        }
    };
    let ends_game = |ui: &mut Ui, text: &str| {
        if playing {
            widgets::callout(ui, icons::WARNING, Tone::Warn, text);
        }
    };
    let mut clicked = Offer::Nothing;
    let mut button = |ui: &mut Ui, button: Btn<'_>, offer: Offer| {
        if ui.add(button).clicked() {
            clicked = offer;
        }
    };
    widgets::card(ui, |ui| match &view.activity {
        Activity::Downloading { done, total } => {
            widgets::card_header(ui, icons::DOWNLOAD_SIMPLE, &format!("Downloading {named}"), Some(&progress(*done, *total)), |ui| {
                button(ui, Btn::secondary("Cancel"), Offer::Cancel);
            });
            ui.add_space(6.0);
            let share = if *total == 0 { 0.0 } else { *done as f32 / *total as f32 };
            widgets::meter(ui, share, p.accent, vec2(ui.available_width(), 6.0));
            ends_game(ui, ENDS_GAME);
            ui.label(small("OpenVRX closes and starts again when it is here.".into()));
        }
        Activity::Ready if waits.is_some() => {
            widgets::card_header(ui, icons::DOWNLOAD_SIMPLE, &format!("{named} was downloaded"), waits, |ui| {
                button(ui, Btn::secondary("Cancel"), Offer::Cancel);
            });
            ends_game(ui, ENDS_GAME);
        }
        Activity::Ready | Activity::Starting | Activity::Started => {
            widgets::card_header(ui, icons::DOWNLOAD_SIMPLE, &format!("Installing {named}"), Some("OpenVRX closes and starts again."), |ui| {
                widgets::spinner(ui, 22.0);
            });
        }
        Activity::UpdateFailed(problem) => {
            let title = view.newer.map_or("The update didn't work".to_owned(), |newer| format!("The update to {} didn't work", newer.version));
            widgets::card_header(ui, icons::WARNING, &title, Some(&format!("You still have {OWN}")), |ui| {
                button(ui, Btn::primary("Try again").icon(icons::ARROWS_CLOCKWISE), Offer::TryAgain);
            });
            ui.add_space(4.0);
            widgets::callout(ui, icons::WARNING_CIRCLE, Tone::Bad, &problem.to_string());
            ends_game(ui, AGAIN_ENDS_GAME);
            link(ui, "Get it from the release's page");
        }
        Activity::Nothing | Activity::Checking | Activity::CheckFailed(_) => {
            widgets::card_header(ui, icons::ARROW_CIRCLE_UP, &format!("{named} is available"), Some(&format!("You have {OWN}")), |ui| {
                button(ui, Btn::primary("Update").icon(icons::DOWNLOAD_SIMPLE), Offer::Update);
            });
            ui.add_space(2.0);
            ends_game(ui, ENDS_GAME);
            ui.horizontal_wrapped(|ui| {
                let size = view.newer.map_or(0, |newer| newer.size);
                ui.label(small(format!("{} MB. OpenVRX closes and starts again.", megabytes(size))));
                link(ui, "What's new");
            });
        }
    });
    if clicked != Offer::Nothing {
        updates.take(clicked);
    }
}

/// How long ago something was, in words.
fn ago(then: SystemTime, now: SystemTime) -> String {
    let seconds = now.duration_since(then).unwrap_or(Duration::ZERO).as_secs();
    let (count, unit) = match seconds {
        0..60 => return "just now".into(),
        60..3600 => (seconds / 60, "minute"),
        3600..86_400 => (seconds / 3600, "hour"),
        _ => (seconds / 86_400, "day"),
    };
    format!("{count} {unit}{} ago", if count == 1 { "" } else { "s" })
}

/// A size as Windows and GitHub show it.
fn megabytes(bytes: u64) -> String {
    format!("{:.1}", bytes as f64 / f64::from(1 << 20))
}

fn progress(done: u64, total: u64) -> String {
    if total == 0 {
        return "Asking GitHub for it.".into();
    }
    format!("{} of {} MB", megabytes(done), megabytes(total))
}

#[cfg(test)]
mod tests;
