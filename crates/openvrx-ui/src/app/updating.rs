//! Updates of OpenVRX itself: it closes when the installer of a newer version
//! runs, and tells how the last update went.  What openvrx-update finds out is
//! shown by `pages/updates.rs`.

use std::path::PathBuf;
use std::time::Duration;

use egui::ViewportCommand;
use openvrx_brand::theme::Tone;
use openvrx_update::handover::{log_path, result_path, Outcome, Request};
use openvrx_update::{Activity, Options, Updater};

use super::{App, Page, RuntimeView};
use crate::model::Notice;
use crate::pages::updates::{waits_for, OWN};

/// A new version works when its window was painted this often, and is there for
/// this many seconds.
const FRAMES: u32 = 5;
const SECONDS: f64 = 1.5;
/// How often to look whether the installer gave up while OpenVRX is still
/// open, in seconds.
const LOOK: f64 = 1.0;

/// How far an update is, as the app sees it.
pub(super) struct Updating {
    /// The file of this program, which an update replaces.
    program: Option<PathBuf>,
    /// What this program was started with, as far as it matters for the next
    /// one.
    with: Vec<String>,
    /// Where the installer says what it does.
    log: PathBuf,
    /// Where the installer leaves its note, and what it said at the start.
    note: PathBuf,
    found: Option<Outcome>,
    /// When the window was painted first, and how often since.
    painted: Option<(f64, u32)>,
    /// The installer runs since then, or was looked for last.  It waits for
    /// this program to end.
    leaves: Option<f64>,
}

impl Default for Updating {
    fn default() -> Self {
        Updating { program: None, with: Vec::new(), log: log_path(), note: result_path(), found: None, painted: None, leaves: None }
    }
}

impl App {
    /// Look for newer versions from now on, and for the note of the installer
    /// that started this program, if one did.
    pub(super) fn look_for_updates(&mut self, ctx: &egui::Context, no_runtime: bool) {
        // The tour shows pages, and changes nothing.
        if self.tour.is_some() {
            return;
        }
        self.updating.with = if no_runtime { vec!["--no-runtime".to_owned()] } else { Vec::new() };
        self.updating.found = Outcome::read(&self.updating.note);
        match std::env::current_exe() {
            Ok(program) => {
                self.updating.program = Some(program.clone());
                let ctx = ctx.clone();
                self.state.updates.start(Updater::start(Options::usual(program, self.prefs.check_for_updates), move || ctx.request_repaint()));
            }
            Err(error) => tracing::error!(%error, "this program doesn't know its own file, so it can't be updated"),
        }
    }

    /// What the next version is started with, so that VR goes on as it is now.
    fn next_starts_with(&self) -> Vec<String> {
        match self.view() {
            RuntimeView::Running | RuntimeView::Starting if self.prefs.start_runtime_on_launch => Vec::new(),
            RuntimeView::Running | RuntimeView::Starting => vec!["--start-runtime".to_owned()],
            RuntimeView::Stopping | RuntimeView::Stopped => self.updating.with.clone(),
        }
    }

    /// Whether this program closes because an installer waits for it.
    pub(super) fn makes_way(&self) -> bool {
        self.updating.leaves.is_some()
    }

    pub(super) fn step_updates(&mut self, ctx: &egui::Context, now: f64) {
        self.tell_of_the_last_update(ctx, now);
        self.state.updates.step(self.prefs.check_for_updates);
        self.status.set_newer(self.state.updates.newer().filter(|_| self.prefs.check_for_updates));
        match (&self.state.updates.view.activity, self.updating.leaves) {
            // What it waits for may end without a word.
            (Activity::Ready, _) if waits_for(&self.state, &self.model, now).is_some() => {
                ctx.request_repaint_after(Duration::from_secs_f64(LOOK));
            }
            (Activity::Ready, _) => {
                if let Some(program) = self.updating.program.clone() {
                    let (log, result) = (self.updating.log.clone(), self.updating.note.clone());
                    self.state.updates.install(Request { log, result, ..Request::from_this_process(program, self.next_starts_with()) });
                }
            }
            (Activity::Started, None) => {
                tracing::info!("OpenVRX closes for its update");
                self.updating.leaves = Some(now);
                ctx.send_viewport_cmd(ViewportCommand::Close);
            }
            // Something keeps the window open.  The installer doesn't wait
            // forever.
            (Activity::Started, Some(looked)) => {
                ctx.request_repaint_after(Duration::from_secs_f64(LOOK));
                if now - looked < LOOK {
                    return;
                }
                self.updating.leaves = Some(now);
                if let Some(Outcome { problem: Some(problem), .. }) = Outcome::read(&self.updating.note) {
                    self.updating.leaves = None;
                    self.state.updates.failed(problem);
                    self.delete_note();
                }
            }
            _ => {}
        }
    }

    /// Say how the last update went, once this program has shown that it
    /// works: that is what the installer waits for.
    fn tell_of_the_last_update(&mut self, ctx: &egui::Context, now: f64) {
        if self.updating.found.is_none() {
            return;
        }
        let (since, frames) = self.updating.painted.map_or((now, 1), |(since, frames)| (since, frames + 1));
        self.updating.painted = Some((since, frames));
        if frames <= FRAMES || now - since < SECONDS {
            ctx.request_repaint();
            return;
        }
        let Some(Outcome { version, problem }) = self.updating.found.take() else { return };
        self.delete_note();
        match problem {
            Some(problem) => {
                tracing::error!(version, problem, "the update didn't work");
                self.state.updates.failed(problem);
                self.navigate(Page::About, now);
            }
            None if version == OWN => {
                tracing::info!(version, "OpenVRX was updated");
                // It answers a click, so it is shown whatever else the user
                // wants to hear of.
                self.show_notice(Notice::new(Tone::Ok, format!("Updated to {version}"), ""), now);
            }
            None => tracing::warn!(version, "the installer's note is about another version than this one"),
        }
    }

    /// The window closes before all that: it was there, so this version works.
    pub(super) fn close_after_an_update(&mut self) {
        if self.updating.painted.is_some() && self.updating.found.take().is_some() {
            self.delete_note();
        }
    }

    fn delete_note(&self) {
        if let Err(error) = Outcome::delete(&self.updating.note) {
            tracing::error!(%error, note = %self.updating.note.display(), "the installer's note can't be deleted");
        }
    }
}

#[cfg(test)]
mod tests;
