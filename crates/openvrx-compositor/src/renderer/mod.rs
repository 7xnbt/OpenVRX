//! The compositor that draws.
//!
//! ```text
//!   session manager ──► front ──commands──► frame loop ──► display, window
//!                         │                   ▲    │
//!                         └──jobs──► workshop ─┘    └──► programs: tickets,
//!                                  (slow things)         images given back
//! ```
//!
//! * [`Renderer`] answers the rest of the runtime ([`crate::api`]),
//! * `frame_loop` works at every refresh and never waits for anybody; `world`
//!   is what it knows about programs, and `plan` turns that into a picture,
//! * `workshop` makes what takes a while: outputs, models, a new graphics
//!   device,
//! * `paint` draws a picture, and `output` shows it.
//!
//! # Colours
//!
//! What the numbers in an image mean follows from the format the program
//! asked for: `_SRGB` formats hold gamma-encoded colours, all others linear
//! light, unless a layer says otherwise.  Blending happens in linear light.
//!
//! # Windows and Linux
//!
//! What draws is named by `backend`, so that `paint` and everything that knows
//! nothing of the system is the same for Direct3D and Vulkan.  What differs has a
//! `windows.rs` and a `linux.rs` in a folder with its name.

mod backend;
mod calm;
mod camera;
mod command;
mod edge;
mod frame_loop;
mod frames;
mod front;
mod images;
mod machine;
mod mirror;
mod models;
mod output;
mod overlays;
mod pacing;
mod paint;
mod picture;
mod plan;
mod presence;
mod progress;
mod ramp;
mod rank;
mod reports;
mod reveal;
mod summary;
mod schedule;
mod sessions;
mod settings;
mod stage;
#[cfg(target_os = "linux")]
pub mod trial;
mod wait;
mod workshop;
mod world;

use std::sync::Arc;

use openvrx_assets::library::AssetLibrary;

pub use front::Renderer;

use crate::api::{CompositorApi, CompositorServices};
use crate::gpu::AdapterChoice;

/// How to start the compositor.
#[derive(Clone)]
pub struct RendererOptions {
    /// The graphics adapter to draw on first.  Once the headset's display is
    /// known, the compositor moves to the card it is connected to, whoever
    /// made that card.
    pub adapter: AdapterChoice,
    /// Where render models come from.  Without it, controllers get simple
    /// drawn ones.
    pub assets: Option<Arc<AssetLibrary>>,
    /// Use the debug layer of Direct3D or Vulkan where it is installed.
    pub debug: bool,
}

impl Default for RendererOptions {
    fn default() -> Self {
        Self { adapter: AdapterChoice::Fastest, assets: None, debug: false }
    }
}

/// Why the compositor can't start.
#[derive(Debug, thiserror::Error)]
pub enum StartError {
    /// No graphics adapter can be used.
    #[error("the graphics card can't be used: {0}")]
    Device(backend::Error),
    /// The shaders don't compile, which only happens when a file of Windows
    /// is missing.  On Linux they come ready with the compositor.
    #[error("the shaders can't be compiled: {0}")]
    Shaders(String),
    /// The system has no thread left for it.
    #[error("a thread can't be started: {0}")]
    Thread(std::io::Error),
}

/// Start the compositor on threads of its own.
pub fn start(services: CompositorServices, options: RendererOptions) -> Result<Arc<dyn CompositorApi>, StartError> {
    Ok(Renderer::start(services, options)?)
}
