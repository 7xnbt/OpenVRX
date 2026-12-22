//! What the other threads tell the frame loop.
//!
//! The loop shares no locks with them: whoever wants something from it sends
//! a command, and the loop carries out what has come in at its next refresh.

use std::collections::BTreeMap;
use std::sync::mpsc::Sender;
use std::sync::Arc;

use openvrx_core::display::DisplayGeometry;
use openvrx_ipc::session::{AppLimits, OverlayState};

use super::images::Views;
use super::machine::Machine;
use super::mirror::MirrorTarget;
use super::output::Output;
use super::overlays::Overlay;
use super::paint::models::GpuModel;
use super::paint::Canvas;
use super::picture::{Backdrop, Sampled};
use super::plan::Boundary;
use super::sessions::Session;
use super::settings::Settings;
use super::wait::Signal;

/// The connected headset, as the frame loop needs it.
#[derive(Clone)]
pub struct Panel {
    /// Its display at the moment.
    pub geometry: Arc<DisplayGeometry>,
}

/// An output that was opened.  The number tells it from others.
pub struct Opened {
    /// Running number.
    pub number: u64,
    /// The output.
    pub output: Box<dyn Output>,
}

/// Something made in the workshop, where it doesn't matter how long that
/// takes.
pub enum Part {
    /// The tools for a graphics device.  Everything from an older device is
    /// useless from now on.
    Machine(Box<Machine>),
    /// Images and meshes for the headset's display.
    Canvas(Box<Canvas>),
    /// Where the picture goes from now on.
    Output(Opened),
    /// The picture goes nowhere; if that is a problem, what it is.
    NoOutput(Option<String>),
    /// The edge of the play area.
    Boundary(Option<Boundary>),
    /// The user's own panorama.
    Panorama(Option<Sampled>),
    /// Render models by device.
    Models(BTreeMap<u32, Arc<GpuModel>>),
}

/// Something that concerns the programs and their overlays.
pub enum Change {
    /// A program takes part.  The number is that of the graphics device its
    /// fence is on.
    Open(u64, Box<Session>),
    /// It left.
    Close(u32),
    /// What it may do changed.
    Limits(u32, AppLimits),
    /// Which scene application is shown.
    Scene(Option<u32>),
    /// Lay a colour over a session's world.
    Fade {
        /// The session.
        session: u32,
        /// Red, green, blue and opacity.
        color: [f32; 4],
        /// Time the change takes.
        seconds: f32,
    },
    /// Show the surroundings instead of its world.
    Surroundings {
        /// The session.
        session: u32,
        /// Show them, or its world again.
        visible: bool,
        /// Time the change takes.
        seconds: f32,
    },
    /// Surroundings a session brings along, and the value its fence reaches
    /// when they are drawn.
    Sky(u32, Option<(Backdrop, u64)>),
    /// A session has a new swapchain.
    AddChain {
        /// The session.
        session: u32,
        /// Number of the swapchain.
        number: u32,
        /// Its images.
        views: Arc<Views>,
    },
    /// It has destroyed one.
    RemoveChain {
        /// The session.
        session: u32,
        /// Number of the swapchain.
        number: u32,
    },
    /// There is a new overlay.
    AddOverlay(Box<Overlay>),
    /// An overlay looks different.
    SetOverlay(u32, Box<OverlayState>),
    /// An overlay has another picture.
    OverlayImage {
        /// The overlay.
        overlay: u32,
        /// The picture.
        image: Sampled,
        /// Value its session's fence reaches when it is drawn.
        fence_value: u64,
        /// Number of the change.
        update: u64,
    },
    /// An overlay is gone.
    RemoveOverlay(u32),
}

/// Something to do.
pub enum Command {
    /// Something about the programs and their overlays is different.
    World(Change),
    /// The settings changed.
    Configure(Box<Settings>),
    /// A headset was connected, its display changed, or it is gone.
    Panel(Option<Panel>),
    /// Keep this texture up to date with what an eye sees, or stop that.
    Mirror(usize, Option<MirrorTarget>),
    /// Something was made on the device with this number.
    Made(u64, Part),
    /// Behave as if the graphics device was lost: drop everything on it, so
    /// that the workshop makes it all again, on another graphics card when
    /// the headset is connected to that one.
    LoseDevice,
    /// The compositor is shut down.
    Stop,
}

impl From<Change> for Command {
    fn from(change: Change) -> Self {
        Self::World(change)
    }
}

/// The way to the frame loop.
#[derive(Clone)]
pub struct Link {
    commands: Sender<Command>,
    wake: Arc<Signal>,
}

impl Link {
    /// One that sends to `commands` and wakes up who waits for `wake`.
    pub fn new(commands: Sender<Command>, wake: Arc<Signal>) -> Self {
        Self { commands, wake }
    }

    /// Have something done.
    pub fn send(&self, command: impl Into<Command>) {
        // The loop only goes away when the compositor is shut down, and
        // nothing works after that.
        let _ = self.commands.send(command.into());
        self.wake.set();
    }
}
