//! Screenshots of the VR View: PNG files in the folder for pictures.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver, TryRecvError};

use egui::{Color32, ColorImage, Context};
use openvrx_assets::Rgba;

use crate::platform;

/// The folder in the user's pictures.
const FOLDER: &str = "OpenVRX";
/// How long the result is shown, in seconds.
const SHOWN_S: f64 = 6.0;
/// How long a picture may take to come.
const PATIENCE_S: f64 = 1.5;

/// What came of a screenshot: its file, or what went wrong.
pub type Outcome = Result<PathBuf, String>;

/// The one that is being taken, and the last one.
#[derive(Default)]
pub struct Shots {
    /// Since when a picture is waited for.
    waits: Option<f64>,
    writes: Option<Receiver<Outcome>>,
    last: Option<(Outcome, f64)>,
}

impl Shots {
    /// One that was just saved, for its picture.
    #[cfg(all(test, windows))]
    pub fn showing() -> Shots {
        Shots { last: Some((Ok(PathBuf::from("VR View.png")), 2.0)), ..Shots::default() }
    }

    /// Take one of the next picture, which the caller supplies.
    pub fn ask(&mut self, now: f64) {
        (self.waits, self.last) = (Some(now), None);
    }

    /// Whether one is being taken.
    pub fn busy(&self) -> bool {
        self.waits.is_some() || self.writes.is_some()
    }

    /// Write this picture, as it is shown.  Packing it takes a while, so that
    /// happens on a thread of its own.
    pub fn take(&mut self, ctx: &Context, image: ColorImage, swapped: bool, now: f64) {
        self.waits = None;
        let (done, outcome) = channel();
        let ctx = ctx.clone();
        let write = move || {
            let image = if swapped { with_halves_swapped(image) } else { image };
            // Nobody waits any more when the window was closed.
            let _ = done.send(save(&image));
            ctx.request_repaint_of(egui::ViewportId::ROOT);
        };
        match std::thread::Builder::new().name("vr view shot".into()).spawn(write) {
            Ok(_) => self.writes = Some(outcome),
            Err(error) => self.last = Some((Err(error.to_string()), now)),
        }
    }

    /// The result to show now.
    pub fn outcome(&mut self, now: f64) -> Option<&Outcome> {
        let done = match self.writes.as_ref().map(Receiver::try_recv) {
            Some(Ok(outcome)) => Some(outcome),
            Some(Err(TryRecvError::Disconnected)) => Some(Err("the thread that writes it has failed".into())),
            Some(Err(TryRecvError::Empty)) | None => None,
        };
        if let Some(outcome) = done {
            if let Err(why) = &outcome {
                tracing::warn!("a screenshot can't be saved: {why}");
            }
            (self.writes, self.last) = (None, Some((outcome, now)));
        }
        if self.waits.is_some_and(|since| now - since > PATIENCE_S) {
            (self.waits, self.last) = (None, Some((Err("no picture came from the headset".into()), now)));
        }
        self.last = self.last.take().filter(|(_, at)| now - at < SHOWN_S);
        self.last.as_ref().map(|(outcome, _)| outcome)
    }
}

/// The picture with its right half on the left.
fn with_halves_swapped(mut image: ColorImage) -> ColorImage {
    let half = image.size[0] / 2;
    for row in image.pixels.chunks_exact_mut(image.size[0].max(1)) {
        let (left, right) = row.split_at_mut(half);
        let odd = right.len() - half;
        left.swap_with_slice(&mut right[odd..]);
    }
    image
}

fn save(image: &ColorImage) -> Outcome {
    let folder = platform::pictures_folder().ok_or("the folder for pictures isn't known")?.join(FOLDER);
    let name = platform::date_for_a_name().map_or_else(|| "VR View".to_owned(), |date| format!("VR View {date}"));
    save_as(image, &folder, &name)
}

/// Write it into a folder under this name, or the next one that is free.
fn save_as(image: &ColorImage, folder: &Path, name: &str) -> Outcome {
    let pixels = image.pixels.iter().flat_map(Color32::to_array).collect();
    let picture = Rgba { width: image.size[0] as u32, height: image.size[1] as u32, pixels };
    let png = picture.to_png().map_err(|error| error.to_string())?;
    let because = |error: std::io::Error| format!("{}: {error}", folder.display());
    std::fs::create_dir_all(folder).map_err(because)?;
    for number in 1..1000 {
        let path = folder.join(if number == 1 { format!("{name}.png") } else { format!("{name} ({number}).png") });
        match std::fs::OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(mut file) => {
                return std::io::Write::write_all(&mut file, &png).map(|()| path.clone()).map_err(|error| {
                    // Half a picture is none.
                    let _ = std::fs::remove_file(&path);
                    because(error)
                });
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(because(error)),
        }
    }
    Err(format!("{} has too many pictures of this name", folder.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn picture() -> ColorImage {
        let pixels = [10, 20, 30, 40, 50].map(Color32::from_gray).to_vec();
        ColorImage { size: [5, 1], pixels }
    }

    #[test]
    fn a_screenshot_is_what_is_shown_and_never_replaces_another() {
        let folder = std::env::temp_dir().join(format!("openvrx-shots-{}", std::process::id())).join("OpenVRX");
        let first = save_as(&picture(), &folder, "VR View").expect("it is written");
        let second = save_as(&picture(), &folder, "VR View").expect("beside the first");
        assert_eq!([&first, &second].map(|path| path.file_name().unwrap().to_str().unwrap()), ["VR View.png", "VR View (2).png"]);
        let read = Rgba::load(&first).expect("a PNG file");
        assert_eq!(([read.width, read.height], &read.pixels[16..]), ([5, 1], &[50, 50, 50, 255][..]));
        std::fs::remove_dir_all(folder.parent().unwrap()).expect("the test's own folder");
        let nowhere = first.join("inside a file that is gone").join("\0");
        assert!(save_as(&picture(), &nowhere, "VR View").is_err());
    }

    #[test]
    fn eyes_that_are_swapped_are_so_in_the_screenshot() {
        let swapped = with_halves_swapped(picture());
        assert_eq!(swapped.pixels, [40, 50, 30, 10, 20].map(Color32::from_gray));
    }

    #[test]
    fn a_picture_that_never_comes_is_said_so_and_then_forgotten() {
        let mut shots = Shots::default();
        shots.ask(1.0);
        assert!(shots.busy() && shots.outcome(2.0).is_none());
        assert!(shots.outcome(3.0).is_some_and(|outcome| outcome.is_err()) && !shots.busy());
        assert!(shots.outcome(10.0).is_none());
    }
}
