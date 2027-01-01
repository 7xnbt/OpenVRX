//! The displays that Linux has.
//!
//! * [`window`]: a window on the desktop, through Wayland or X11, for a simulated
//!   headset.
//! * [`panel`]: the headset's own display.  The desktop doesn't use it and lends
//!   it to the compositor: [`lease_wayland`] and [`lease_x11`] ask for it, and
//!   Vulkan then shows pictures on it without a desktop in between
//!   (`VK_KHR_display`).
//! * [`cover`]: a window that covers a monitor, for headsets that the desktop
//!   treats like one.
//!
//! What is decided is in [`decide`] and [`session`], apart from the calls, so
//! that it can be tried without a headset.  [`chain`] has the images,
//! [`refreshes`] listens to the display, and [`traffic`] keeps the books about
//! pictures on their way.

mod chain;
mod cover;
mod decide;
mod display;
mod lease_wayland;
mod lease_x11;
mod paced;
mod panel;
mod refreshes;
pub mod session;
mod traffic;
mod wayland;
mod window;
mod x11;

use std::ffi::CStr;
use std::sync::{Mutex, MutexGuard, PoisonError};

use openvrx_vulkan::ash::{ext, khr};

pub use cover::Cover;
pub use panel::{card_of, connectors, Panel};
pub use session::describe as describe_session;
pub use window::Window;

/// Extensions of Vulkan that displays need of the instance.  Those that aren't
/// there are left out.
pub const OF_INSTANCE: &[&CStr] = &[
    khr::surface::NAME,
    khr::wayland_surface::NAME,
    khr::xcb_surface::NAME,
    khr::display::NAME,
    ext::direct_mode_display::NAME,
    ext::acquire_drm_display::NAME,
    ext::acquire_xlib_display::NAME,
    ext::display_surface_counter::NAME,
];
/// The same of the graphics device.
pub const OF_DEVICE: &[&CStr] = &[khr::swapchain::NAME, khr::present_id::NAME, khr::present_wait::NAME, ext::display_control::NAME];

fn locked<T: ?Sized>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}
