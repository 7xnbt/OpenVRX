//! A window on the desktop that shows what is on the headset's panel: for a
//! simulated headset, and to see what the compositor does.
//!
//! As on Windows, the desktop doesn't set the pace: each picture replaces the
//! last one whenever the desktop is put together.

mod wayland;
mod x11;

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;

use openvrx_core::display::PixelRect;
use openvrx_vulkan::ash::khr;

use super::chain::{Chain, ChainRequest, Pace, Surface};
use super::session::Session;
use crate::gpu::Gpu;
use crate::renderer::output::{Feedback, Moment, Output, Refused, Shown};
use crate::renderer::paint::{Canvas, Painter};

pub use wayland::screens as wayland_screens;

/// What kind of window.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Kind {
    /// An ordinary one with a title, whose inside has the shape of this size.
    /// It is made smaller when the desktop has no room for it.
    Framed { title: String, size: [u32; 2] },
    /// One without a frame in front of everything.  Under Wayland the desktop
    /// knows monitors by their names, under X11 by where they are.
    Cover { name: String, area: PixelRect },
}

/// Through what a window is opened.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Desktop {
    Wayland,
    X11,
}

/// What the window's thread tells the frame loop.
#[derive(Default)]
struct State {
    /// Size of its inside: width in the upper half.
    size: AtomicU64,
    closed: AtomicBool,
}

impl State {
    fn set_size(&self, [width, height]: [u32; 2]) {
        self.size.store(u64::from(width) << 32 | u64::from(height), Ordering::Release);
    }

    fn close(&self) {
        self.closed.store(true, Ordering::Release);
    }
}

/// An open window.  It never takes the keyboard's focus by itself, and closes
/// when this and its surface are dropped.
#[derive(Clone)]
pub struct Host {
    state: Arc<State>,
    window: Opened,
}

#[derive(Clone)]
enum Opened {
    Wayland(Arc<wayland::Shell>),
    X11(Arc<x11::Shell>),
}

impl Host {
    /// Open a window and wait until it is there.
    pub fn open(through: Desktop, kind: Kind) -> Result<Self, String> {
        let state = Arc::new(State::default());
        let window = match through {
            Desktop::Wayland => Opened::Wayland(Arc::new(wayland::Shell::open(kind, &state)?)),
            Desktop::X11 => Opened::X11(Arc::new(x11::Shell::open(kind, &state)?)),
        };
        Ok(Self { state, window })
    }

    /// Size of its inside in pixels; 0 while there is no room for a picture.
    pub fn size(&self) -> [u32; 2] {
        let packed = self.state.size.load(Ordering::Acquire);
        [(packed >> 32) as u32, packed as u32]
    }

    /// Somebody has closed it.
    pub fn is_closed(&self) -> bool {
        self.state.closed.load(Ordering::Acquire)
    }

    /// Where Vulkan shows pictures in it.
    pub fn surface(&self, gpu: &Gpu) -> Result<Surface, Refused> {
        let instance = gpu.device.instance();
        let raw = match &self.window {
            Opened::Wayland(shell) => shell.surface(instance)?,
            Opened::X11(shell) => shell.surface(instance)?,
        };
        // SAFETY: the surface is new, and its window stays with it.
        Ok(unsafe { Surface::new(instance, raw, Box::new(self.clone())) })
    }
}

/// The largest size with the same shape that leaves room on the desktop.
fn fitting(size: [u32; 2], desktop: [u32; 2]) -> [u32; 2] {
    let most = if desktop.contains(&0) { [960.0, 540.0] } else { desktop.map(|side| side as f32 * 0.6) };
    let scale = (most[0] / size[0].max(1) as f32).min(most[1] / size[1].max(1) as f32).min(1.0);
    size.map(|side| ((side as f32 * scale) as u32).max(64))
}

/// The desktops to try for a window, the better one first.
fn desktops(session: &Session, has: impl Fn(&std::ffi::CStr) -> bool) -> Vec<Desktop> {
    let wayland = session.wayland && has(khr::wayland_surface::NAME);
    let x11 = session.x11 && has(khr::xcb_surface::NAME);
    [(wayland, Desktop::Wayland), (x11, Desktop::X11)].into_iter().filter(|(there, _)| *there).map(|(_, desktop)| desktop).collect()
}

/// The window.
pub struct Window {
    // Goes before the window does.
    chain: Chain,
    host: Host,
    has_drawn: bool,
}

impl Window {
    /// Open it for a panel of this size.
    pub fn open(gpu: &Gpu, headset: &str, panel: [u32; 2]) -> Result<Self, Refused> {
        let mut why = None;
        for desktop in desktops(&Session::here(), |name| gpu.device.instance().has(name)) {
            match Self::open_through(gpu, desktop, headset, panel) {
                Ok(window) => return Ok(window),
                Err(refused) => {
                    tracing::debug!(?desktop, "no window can be opened: {}", refused.problem);
                    why.get_or_insert(refused);
                }
            }
        }
        Err(why.unwrap_or_else(|| {
            Refused::for_good(
                "No window can be opened: OpenVRX wasn't started from a desktop, or the graphics driver shows no pictures there. Start \
                 OpenVRX from the desktop itself, and install the newest graphics driver.",
            )
        }))
    }

    pub(super) fn open_through(gpu: &Gpu, desktop: Desktop, headset: &str, panel: [u32; 2]) -> Result<Self, Refused> {
        let kind = Kind::Framed { title: format!("{headset} - OpenVRX"), size: panel };
        let host = Host::open(desktop, kind).map_err(|why| Refused::for_good(format!("no window can be opened: {why}")))?;
        let request = ChainRequest { size: host.size(), pace: Pace::Newest, images: 3, follows: true };
        let chain = Chain::new(gpu, host.surface(gpu)?, request)?;
        tracing::info!(?desktop, "showing the headset's picture in a window");
        Ok(Self { chain, host, has_drawn: false })
    }
}

impl Output for Window {
    fn name(&self) -> String {
        "Window on the desktop".into()
    }

    fn draw(&mut self, painter: &Painter, canvas: &Canvas, _: &Moment) -> Result<(), Refused> {
        if self.host.is_closed() {
            return Err(Refused::for_good(
                "The window with the headset's picture was closed. Choose an output in the settings to open it again.",
            ));
        }
        self.chain.resize(self.host.size())?;
        self.has_drawn = self.chain.draw(painter, canvas)?;
        Ok(())
    }

    fn present(&mut self, _: &Moment) -> Result<Shown, Refused> {
        if !std::mem::take(&mut self.has_drawn) {
            return Ok(Shown::Busy);
        }
        self.chain.show(0)?;
        Ok(Shown::Yes)
    }

    fn feedback(&mut self, _period_ns: u64) -> Option<Feedback> {
        // The desktop's refreshes say nothing about the headset's.
        None
    }
}

#[cfg(test)]
pub mod tests;
