//! The PC's desktop in the headset.

#[cfg(windows)]
pub mod capture;
pub mod hotkey;
#[cfg(windows)]
pub mod input;
pub mod keymap;
#[cfg(target_os = "linux")]
pub mod missing;

use crate::gpu::{Canvas, Gpu};
use crate::state::Monitor;

/// What the desktop's page says when there is nothing to show: a title, and what
/// it means.
#[cfg(windows)]
pub(crate) const NO_MONITOR: (&str, &str) = ("There is no monitor", "Windows shows its desktop on no monitor at the moment.");
#[cfg(target_os = "linux")]
pub(crate) const NO_MONITOR: (&str, &str) = ("The desktop isn't here on Linux yet", missing::NO_PICTURE);

/// Where pictures of the desktop come from.
pub trait DesktopSource {
    /// The monitors, the main one first.
    fn monitors(&mut self) -> Vec<Monitor>;
    /// Draw a monitor into a canvas of its size.  Returns whether anything
    /// changed since the last time; always true at first.  Fails with a
    /// reason for the user; it may work again later.
    fn draw(&mut self, gpu: &Gpu, monitor: &Monitor, canvas: &Canvas) -> Result<bool, String>;
    /// Nobody looks any more.
    fn stop(&mut self);
}

/// A button of the mouse.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum MouseButton {
    /// The one that clicks.
    #[default]
    Left,
    /// The one for menus.
    Right,
    /// The wheel, pressed.
    Middle,
}

/// Something a mouse or a keyboard does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InputEvent {
    /// The mouse goes to this pixel of the desktop.
    Move([i32; 2]),
    /// A mouse button.
    Button {
        /// Which one.
        button: MouseButton,
        /// It goes down.
        down: bool,
    },
    /// The wheel turns by this many steps, up or to the right.
    Wheel {
        /// Sideways.
        sideways: bool,
        /// How far.
        steps: i32,
    },
    /// A key.
    Key(keymap::Stroke),
}

/// Takes what the user does in the headset to the PC's desktop.
pub trait DesktopInput {
    /// Do it.  `desktop` is the area of all monitors together.  Fails with a
    /// reason for the user.
    fn send(&mut self, desktop: [i32; 4], events: &[InputEvent]) -> Result<(), String>;
}

/// The smallest area that contains all monitors.
pub fn whole(monitors: &[Monitor]) -> [i32; 4] {
    let all = |pick: fn([i32; 4], [i32; 4]) -> [i32; 4]| monitors.iter().map(|m| m.area).reduce(pick).unwrap_or_default();
    all(|a, b| [a[0].min(b[0]), a[1].min(b[1]), a[2].max(b[2]), a[3].max(b[3])])
}
