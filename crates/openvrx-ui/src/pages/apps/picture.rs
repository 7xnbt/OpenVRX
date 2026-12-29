//! A picture of the user's for an application, in place of its own.
//!
//! The picture is copied into OpenVRX's folder and named in the
//! application's profile ([`openvrx_config::ApplicationProfile::picture`]).
//! The runtime puts it into the list of applications, so it is seen
//! everywhere: here, and in the headset's dashboard.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::Duration;

use egui::{RichText, Ui};
use openvrx_assets::own_picture;
use openvrx_brand::icons;
use openvrx_brand::theme::{font, palette, Tone};
use openvrx_brand::widgets::{self, Btn};
use openvrx_config::RuntimeConfig;
use openvrx_ipc::status::{ApplicationEntry, ApplicationSource};

use super::PageCtx;
use crate::backend::Command;
use crate::platform;

/// What can be chosen.
const PICTURES: (&str, &str) = ("Pictures", "*.png;*.jpg;*.jpeg;*.gif;*.webp;*.bmp;*.ico;*.tif;*.tiff;*.tga;*.svg;*.heic;*.avif");

/// What is under way.
enum Step {
    /// The dialog is open.
    Choosing(Receiver<Option<PathBuf>>),
    /// The file is read and copied.
    Reading(Receiver<Result<PathBuf, String>>),
}

/// What the page remembers about pictures.
#[derive(Default)]
pub struct State {
    /// For which application, by key.
    step: Option<(String, Step)>,
    /// Why the last picture for an application can't be used.
    problem: Option<(String, String)>,
    /// The list has to be read again once the runtime has the change.
    changed: bool,
}

impl State {
    /// Take in what is done.  `folder` is where the pictures are kept.
    fn advance(&mut self, ctx: &egui::Context, config: &mut RuntimeConfig, folder: &Path) {
        let Some((key, step)) = self.step.take() else { return };
        let next = match step {
            Step::Choosing(dialog) => match dialog.try_recv() {
                Err(TryRecvError::Empty) => Some(Step::Choosing(dialog)),
                Ok(Some(file)) => Some(read(ctx.clone(), file, folder.to_owned())),
                Ok(None) | Err(TryRecvError::Disconnected) => None,
            },
            Step::Reading(result) => match result.try_recv() {
                Err(TryRecvError::Empty) => Some(Step::Reading(result)),
                Ok(Ok(picture)) => {
                    config.set_picture_of(&key, Some(picture));
                    self.changed = true;
                    None
                }
                Ok(Err(why)) => {
                    self.problem = Some((key.clone(), why));
                    None
                }
                Err(TryRecvError::Disconnected) => {
                    self.problem = Some((key.clone(), "It couldn't be read.".to_owned()));
                    None
                }
            },
        };
        if let Some(step) = next {
            self.step = Some((key, step));
            // The dialog can't wake the window.
            ctx.request_repaint_after(Duration::from_millis(100));
        }
    }
}

/// Copy a picture on a thread of its own: a photo takes a moment.
fn read(ctx: egui::Context, file: PathBuf, folder: PathBuf) -> Step {
    let (done, result) = mpsc::channel();
    let work = move || {
        let kept = own_picture::import_cover(&file, &folder).map_err(|error| {
            tracing::warn!(path = %file.display(), %error, "a picture for an application can't be used");
            error.to_string()
        });
        // Fails only when the app closes meanwhile.
        let _ = done.send(kept);
        ctx.request_repaint();
    };
    if let Err(error) = std::thread::Builder::new().name("cover".into()).spawn(work) {
        // Its end of the channel is gone, which the page tells as a failure.
        tracing::warn!(%error, "no thread to read a picture on");
    }
    Step::Reading(result)
}

/// Call every frame while the settings can be changed.
pub fn advance(ui: &Ui, ctx: &mut PageCtx<'_>, config: &mut RuntimeConfig) {
    // By then the runtime's list has the new picture.
    if ctx.state.apps.picture.changed && !ctx.state.config.pending() {
        ctx.state.apps.picture.changed = false;
        ctx.send(Command::ListApplications);
    }
    let folder = own_picture::covers_folder(&openvrx_core::logging::runtime_dir());
    ctx.state.apps.picture.advance(ui.ctx(), config, &folder);
}

/// What the button is called that takes the user's picture away again.
fn stock_label(source: ApplicationSource) -> &'static str {
    match source {
        ApplicationSource::Steam => "Use Steam's picture",
        ApplicationSource::Manifest | ApplicationSource::User => "Use the default picture",
    }
}

/// The buttons on an application's page.
pub fn buttons(ui: &mut Ui, state: &mut State, config: &mut RuntimeConfig, entry: &ApplicationEntry) {
    let key = entry.key.as_str();
    let reading = matches!(&state.step, Some((of, Step::Reading(_))) if of == key);
    ui.horizontal_wrapped(|ui| {
        let change = Btn::secondary("Change picture…").icon(icons::IMAGE).small();
        if ui.add_enabled(state.step.is_none(), change).on_hover_text("Show any picture for it, here and in the headset").clicked() {
            state.problem = None;
            state.step = Some((key.to_owned(), Step::Choosing(platform::pick_file("Choose a picture", &[PICTURES], None))));
        }
        let own = config.applications.get(key).is_some_and(|profile| profile.picture.is_some());
        let stock = Btn::ghost(stock_label(entry.source)).icon(icons::ARROW_COUNTER_CLOCKWISE).small();
        if own && ui.add_enabled(!reading, stock).clicked() {
            state.problem = None;
            config.set_picture_of(key, None);
            state.changed = true;
        }
        if reading {
            widgets::spinner(ui, 16.0);
            ui.label(RichText::new("Reading the picture…").font(font::regular(12.5)).color(palette().text_dim));
        }
    });
    if let Some((_, why)) = state.problem.as_ref().filter(|(of, _)| of == key) {
        widgets::callout(ui, icons::WARNING_CIRCLE, Tone::Bad, &format!("This picture can't be used. {why}"));
    }
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use super::*;

    /// Choose `file` for `key` and wait until it is taken or refused.
    fn choose(state: &mut State, config: &mut RuntimeConfig, key: &str, file: Option<PathBuf>, folder: &Path) {
        let ctx = egui::Context::default();
        let (chosen, dialog) = mpsc::channel();
        state.step = Some((key.to_owned(), Step::Choosing(dialog)));
        state.advance(&ctx, config, folder);
        assert!(state.step.is_some(), "the dialog is still open");
        chosen.send(file).unwrap();
        let deadline = Instant::now() + Duration::from_secs(20);
        while state.step.is_some() {
            assert!(Instant::now() < deadline, "the picture isn't read");
            state.advance(&ctx, config, folder);
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn a_chosen_picture_is_copied_and_named_in_the_profile() {
        let folder = std::env::temp_dir().join(format!("openvrx-app-picture-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).unwrap();
        let (file, covers) = (folder.join("cat.png"), folder.join("covers"));
        let picture = openvrx_assets::Rgba { width: 30, height: 20, pixels: [200, 100, 50, 255].repeat(600) };
        std::fs::write(&file, picture.to_png().unwrap()).unwrap();
        let (mut state, mut config) = (State::default(), RuntimeConfig::default());

        choose(&mut state, &mut config, "steam.app.1", None, &covers);
        assert!(!state.changed && config == RuntimeConfig::default(), "the dialog was closed");

        choose(&mut state, &mut config, "steam.app.1", Some(file.clone()), &covers);
        let kept = config.applications["steam.app.1"].picture.clone().unwrap();
        assert!(state.changed && state.problem.is_none() && kept.starts_with(&covers) && kept.is_file());

        // What is no picture leaves everything as it was, and says why.
        std::fs::write(&file, b"no picture").unwrap();
        let before = config.clone();
        choose(&mut state, &mut config, "steam.app.1", Some(file), &covers);
        assert!(config == before && state.problem.as_ref().is_some_and(|(key, why)| key == "steam.app.1" && !why.is_empty()));
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn the_way_back_is_named_after_where_the_picture_comes_from() {
        assert_eq!(stock_label(ApplicationSource::Steam), "Use Steam's picture");
        assert_eq!(stock_label(ApplicationSource::User), "Use the default picture");
    }
}
