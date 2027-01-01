//! Everything that lives on one graphics device, and what is done with it at
//! a refresh.  When the device is lost, all of this goes at once.

use glam::Quat;
use openvrx_ipc::shared::{MirrorBlock, MIRROR_LEFT, MIRROR_RIGHT, MIRROR_WITHOUT_BOUNDARY, MIRROR_WITHOUT_DASHBOARD};

use super::backend::{self, hand_over, Error};
use super::command::Opened;
use super::mirror::{Courier, MirrorTarget, View};
use super::output::{Feedback, Moment, Refused, Shown};
use super::paint::shaders::Compiled;
use super::paint::{Canvas, Painter};
use super::picture::Picture;
use super::progress::Progress;
use crate::gpu::Gpu;

/// The device and what was made on it.
pub struct Machine {
    /// Number of the device; a lost one is followed by another.
    pub generation: u64,
    /// How far the card is with the compositor's work.
    pub progress: Progress,
    /// Images and meshes for the headset's display.
    pub canvas: Option<Canvas>,
    /// Where the picture goes.
    pub output: Option<Opened>,
    painter: Painter,
    view: View,
    mirrors: [Option<MirrorTarget>; 2],
}

/// Why a picture didn't reach the output.
pub enum Trouble {
    /// It couldn't be drawn.
    Drawing(Error),
    /// The output doesn't work any more.
    Output(u64, Refused),
}

impl From<Error> for Trouble {
    fn from(error: Error) -> Self {
        Self::Drawing(error)
    }
}

impl Machine {
    /// Set up a device.  May be called on any thread.
    pub fn new(gpu: &Gpu, generation: u64, shaders: &Compiled) -> backend::Result<Self> {
        Ok(Self {
            generation,
            progress: Progress::new(gpu)?,
            canvas: None,
            output: None,
            painter: Painter::new(gpu, shaders)?,
            view: View::default(),
            mirrors: [None, None],
        })
    }

    /// The device.
    pub fn gpu(&self) -> &Gpu {
        self.painter.gpu()
    }

    /// Keep a texture up to date with what an eye sees.
    pub fn set_mirror(&mut self, eye: usize, target: Option<MirrorTarget>) {
        if let Some(slot) = self.mirrors.get_mut(eye) {
            *slot = target;
        }
    }

    /// Draw a picture for a moment and hand it to the output, if there is
    /// one.
    pub fn draw(&mut self, picture: &Picture, moment: &Moment) -> Result<Option<Shown>, Trouble> {
        let Some(canvas) = &self.canvas else { return Ok(None) };
        self.progress.begin();
        let drawn = self.painter.draw(canvas, picture);
        let corrected = match &mut self.output {
            Some(opened) if drawn.is_ok() => opened.output.draw(&self.painter, canvas, moment).map_err(|e| Trouble::Output(opened.number, e)),
            _ => Ok(()),
        };
        // Whatever went wrong, the card may have begun to read images of
        // programs, so the work is numbered in any case.
        let numbered = self.progress.end();
        drawn?;
        numbered?;
        corrected?;
        let Some(opened) = &mut self.output else { return Ok(None) };
        opened.output.present(moment).map(Some).map_err(|e| Trouble::Output(opened.number, e))
    }

    /// Whether the textures programs have opened, or the VR View, need a
    /// picture at this refresh.
    pub fn is_watched(&mut self, viewer: Option<&MirrorBlock>, now_ns: u64, refresh_ns: u64) -> bool {
        self.mirrors.iter().any(Option::is_some) || viewer.is_some_and(|block| self.view.wanted(block, now_ns, refresh_ns).is_some())
    }

    /// Give the picture that was drawn last, with the head turned like `head`,
    /// to everybody who looks, and have the card start with what it hasn't got
    /// yet.  What the VR View doesn't want to see is taken out of `picture`.
    pub fn pass_on(
        &mut self,
        picture: &mut Picture,
        head: Quat,
        viewer: Option<&MirrorBlock>,
        now_ns: u64,
        refresh_ns: u64,
    ) -> backend::Result<()> {
        if let Some(canvas) = &self.canvas {
            for (eye, mirror) in self.mirrors.iter().enumerate() {
                if let Some(mirror) = mirror {
                    mirror.update(&self.painter, canvas.eye(eye))?;
                }
            }
            if let Some(request) = viewer.and_then(|block| self.view.wanted(block, now_ns, refresh_ns)) {
                let boundary = request.flags & MIRROR_WITHOUT_BOUNDARY != 0 && picture.without_boundary();
                let dashboard = request.flags & MIRROR_WITHOUT_DASHBOARD != 0 && picture.without_dashboard();
                // Only then is there a difference to what the headset shows.
                let apart = boundary || dashboard;
                if apart {
                    let images = self.view.apart(self.painter.gpu(), canvas.eye(0).size)?;
                    let eyes = [(0, MIRROR_RIGHT), (1, MIRROR_LEFT)].into_iter().filter(|(_, other)| request.view != *other);
                    let drawn = eyes.map(|(eye, _)| self.painter.draw_apart(canvas, picture, eye, &images[eye]));
                    let drawn: backend::Result<()> = drawn.collect();
                    // Whatever went wrong, it may have begun to read images of
                    // programs.
                    self.progress.besides()?;
                    drawn?;
                }
                self.view.draw(&self.painter, canvas, request, head, apart, now_ns)?;
            }
        }
        // Of work that is dropped nothing ever comes back, so the VR View mustn't
        // wait for it, or take what was in its memory before for a picture.
        hand_over(self.gpu()).inspect_err(|_| self.view.start_over())
    }

    /// Pass on pictures for the VR View that have come back from the card.
    /// Returns whether more are on their way.
    pub fn collect(&mut self, courier: Option<&Courier>) -> bool {
        courier.is_some_and(|courier| self.view.collect(self.painter.gpu(), courier))
    }

    /// What the display has reported since the last call.
    pub fn feedback(&mut self, refresh_ns: u64) -> Option<Feedback> {
        self.output.as_mut()?.output.feedback(refresh_ns)
    }
}
