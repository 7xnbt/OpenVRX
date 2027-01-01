//! The desktop on Linux, which isn't in the headset yet.
//!
//! Its picture and the way to its mouse and keyboard lead through the desktop
//! portal and PipeWire there, which nobody has written so far.  Until then there
//! is no monitor, and whoever asks for more is told why.

use super::{DesktopInput, DesktopSource, InputEvent};
use crate::gpu::{Canvas, Gpu};
use crate::state::Monitor;

pub(crate) const NO_PICTURE: &str = "OpenVRX can't show the PC's desktop in the headset on Linux so far.";
const NO_INPUT: &str = "OpenVRX can't use the PC's mouse and keyboard on Linux so far.";

/// Shows nothing and takes nothing.
#[derive(Debug, Default)]
pub struct NoDesktop;

impl DesktopSource for NoDesktop {
    fn monitors(&mut self) -> Vec<Monitor> {
        Vec::new()
    }

    fn draw(&mut self, _gpu: &Gpu, _monitor: &Monitor, _canvas: &Canvas) -> Result<bool, String> {
        Err(NO_PICTURE.into())
    }

    fn stop(&mut self) {}
}

impl DesktopInput for NoDesktop {
    fn send(&mut self, _desktop: [i32; 4], _events: &[InputEvent]) -> Result<(), String> {
        Err(NO_INPUT.into())
    }
}
