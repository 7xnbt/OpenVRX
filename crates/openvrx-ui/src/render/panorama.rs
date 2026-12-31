//! A panorama picture all around, above the floor.
//!
//! The picture shows every direction: left to right once around (its middle
//! is straight ahead), top to bottom from the zenith to the ground, so it is
//! twice as wide as it is high.  It is decoded on a thread of its own.

use std::sync::mpsc::{Receiver, TryRecvError};
use std::time::{Duration, Instant};

use eframe::glow;
use eframe::glow::HasContext as _;
use openvrx_assets::backgrounds::Picture;
use openvrx_assets::Rgba;

use super::gpu;

/// Widest picture that is used as it is: about ten pixels per degree.
/// Larger ones are scaled down.
const MAX_WIDTH: u32 = 4096;
/// A picture that couldn't be loaded is tried again after this time: it may
/// be on a drive that appears later.
const RETRY: Duration = Duration::from_secs(10);

enum State {
    Nothing,
    Loading(Receiver<Result<Rgba, String>>),
    Ready(glow::Texture),
    /// Why it can't be shown, and since when.
    Failed(String, Instant),
}

/// The picture that is shown.
pub struct Panorama {
    picture: Option<Picture>,
    state: State,
}

impl Default for Panorama {
    fn default() -> Self {
        Panorama { picture: None, state: State::Nothing }
    }
}

impl Panorama {
    /// Show `picture`, or none.  Loading takes a moment; until
    /// then there is none.
    ///
    /// # Safety
    /// The renderer's OpenGL context must be current.
    pub unsafe fn update(&mut self, gl: &glow::Context, picture: Option<&Picture>) {
        let retry = matches!(&self.state, State::Failed(_, at) if at.elapsed() > RETRY);
        if self.picture.as_ref() != picture || retry {
            self.free(gl);
            self.picture = picture.cloned();
            if let Some(picture) = picture {
                self.state = State::Loading(start(picture));
            }
        }
        let State::Loading(receiver) = &self.state else { return };
        let loaded = match receiver.try_recv() {
            Err(TryRecvError::Empty) => return,
            Ok(loaded) => loaded,
            // The thread couldn't start, or the decoder gave up.
            Err(TryRecvError::Disconnected) => Err("the picture couldn't be decoded".to_owned()),
        };
        let shown = loaded.and_then(|image| gpu::texture(gl, &image, glow::CLAMP_TO_EDGE));
        self.state = match shown {
            Ok(texture) => State::Ready(texture),
            Err(why) => {
                tracing::warn!(picture = ?self.picture.as_ref().map(name), error = %why, "the panorama picture can't be shown");
                State::Failed(why, Instant::now())
            }
        };
    }

    /// The picture, once it is loaded.
    pub fn shown(&self) -> Option<glow::Texture> {
        match &self.state {
            State::Ready(texture) => Some(*texture),
            _ => None,
        }
    }

    /// Why the picture can't be shown.
    pub fn problem(&self) -> Option<&str> {
        match &self.state {
            State::Failed(why, _) => Some(why),
            _ => None,
        }
    }

    /// Show none, and give its memory back.
    ///
    /// # Safety
    /// The renderer's OpenGL context must be current.
    pub unsafe fn free(&mut self, gl: &glow::Context) {
        if let State::Ready(texture) = std::mem::replace(&mut self.state, State::Nothing) {
            gl.delete_texture(texture);
        }
        self.picture = None;
    }
}

/// Load a picture on its own thread.
fn start(picture: &Picture) -> Receiver<Result<Rgba, String>> {
    let (tx, rx) = std::sync::mpsc::channel();
    let picture = picture.clone();
    let spawned = std::thread::Builder::new().name("openvrx-panorama".into()).spawn(move || {
        // Nobody waits for it any more when another picture was chosen.
        let _ = tx.send(load(&picture));
    });
    if let Err(e) = spawned {
        // The receiver is closed, which counts as failed.
        tracing::error!(error = %e, "couldn't start a thread to load the panorama picture");
    }
    rx
}

/// The picture in words for the log.
fn name(picture: &Picture) -> String {
    match picture {
        Picture::Own(path) => path.display().to_string(),
        Picture::Included(background) => background.name.to_owned(),
    }
}

fn load(picture: &Picture) -> Result<Rgba, String> {
    let image = picture.load().map_err(|e| e.to_string())?.limited(MAX_WIDTH);
    if image.width == 0 || image.height == 0 {
        return Err("the picture is empty".to_owned());
    }
    Ok(image)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_that_is_no_picture_says_so() {
        let missing = std::env::temp_dir().join(format!("openvrx-no-panorama-{}.png", std::process::id()));
        assert!(load(&Picture::Own(missing)).is_err_and(|why| !why.is_empty()));
    }
}
