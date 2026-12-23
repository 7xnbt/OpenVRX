//! A window on the desktop that shows what is on the headset's panel: for a
//! simulated headset, and to see what the compositor does.
//!
//! The desktop refreshes at a rate of its own, so it can't set the pace: the
//! frame loop runs at the headset's rate, and each picture replaces the last
//! one whenever Windows puts the desktop together.

use super::host::{Host, Kind};
use super::surface::Surface;
use super::{Feedback, Moment, Output, Refused, Shown};
use crate::renderer::paint::{Canvas, Painter};

/// The window.
pub struct Window {
    // Goes before the window does.
    surface: Surface,
    host: Host,
}

impl Window {
    /// Open it for a panel of this size.
    pub fn open(headset: &str, panel: [u32; 2]) -> Result<Self, Refused> {
        let title = format!("{headset} - OpenVRX");
        let host = Host::open(Kind::Framed { title, size: panel }).map_err(|e| Refused::for_good(format!("no window can be opened: {e}")))?;
        Ok(Self { surface: Surface::new(false), host })
    }
}

impl Output for Window {
    fn name(&self) -> String {
        "Window on the desktop".into()
    }

    fn draw(&mut self, painter: &Painter, canvas: &Canvas, _: &Moment) -> Result<(), Refused> {
        if self.host.is_closed() {
            return Err(Refused::for_good("The window with the headset's picture was closed. Choose an output in the settings to open it again."));
        }
        Ok(self.surface.draw(&self.host, painter, canvas)?)
    }

    fn present(&mut self, moment: &Moment) -> Result<Shown, Refused> {
        self.surface.present(moment.vsync, moment.under_way)
    }

    fn feedback(&mut self, _period_ns: u64) -> Option<Feedback> {
        // The desktop's refreshes say nothing about the headset's.
        None
    }
}
