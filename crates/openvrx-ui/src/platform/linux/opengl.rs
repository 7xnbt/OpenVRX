//! Which windows OpenGL can draw into on this X server.  eframe has to be told
//! before, as it panics when there are none of the kind it is asked for.

use std::ptr::{self, NonNull};

use glutin::config::ConfigTemplateBuilder;
use glutin::display::{Display, DisplayApiPreference, GlDisplay as _};
use raw_window_handle::{RawDisplayHandle, XlibDisplayHandle};
use x11_dl::xlib::Xlib;

/// A kind of window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Kind {
    /// Of multisampling; 0 is without.
    pub samples: u16,
    pub transparent: bool,
}

/// The kinds that do, the best first.  Without multisampling the edges in the
/// VR View are rough; without transparency the windows have square corners.
const KINDS: [Kind; 4] = [
    Kind { samples: 4, transparent: true },
    Kind { samples: 0, transparent: true },
    Kind { samples: 4, transparent: false },
    Kind { samples: 0, transparent: false },
];

/// The best kind of window the X server has, with a depth buffer of so many
/// bits.
pub fn best_kind(depth: u8) -> Result<Kind, String> {
    let xlib = Xlib::open().map_err(|e| format!("Xlib can't be loaded: {e}"))?;
    // SAFETY: null means the server that `DISPLAY` names.
    let connection = unsafe { (xlib.XOpenDisplay)(ptr::null()) };
    let handle = NonNull::new(connection).ok_or("there is no X server")?;
    // SAFETY: the connection has just been opened.
    let screen = unsafe { (xlib.XDefaultScreen)(connection) };
    let found = find(RawDisplayHandle::Xlib(XlibDisplayHandle::new(Some(handle.cast()), screen)), depth);
    // SAFETY: `find` has dropped everything that used the connection.
    unsafe { (xlib.XCloseDisplay)(connection) };
    found
}

fn find(connection: RawDisplayHandle, depth: u8) -> Result<Kind, String> {
    // The same choice eframe makes.
    let first = DisplayApiPreference::GlxThenEgl(Box::new(winit::platform::x11::register_xlib_error_hook));
    // SAFETY: the caller closes the connection only after this function.
    let display = unsafe { Display::new(connection, first) }.map_err(|e| format!("there is no OpenGL: {e}"))?;
    let exists = |kind: &Kind| {
        let mut wanted = ConfigTemplateBuilder::new().with_depth_size(depth).with_stencil_size(0).with_transparency(kind.transparent);
        if kind.samples > 0 {
            wanted = wanted.with_multisampling(kind.samples as u8);
        }
        // SAFETY: nothing here names a window that could be gone.
        unsafe { display.find_configs(wanted.build()) }.is_ok_and(|mut found| found.next().is_some())
    };
    KINDS.into_iter().find(exists).ok_or_else(|| format!("OpenGL has no windows with a depth buffer of {depth} bits"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_kind_of_window_is_one_there_is_or_the_reason_is_told() {
        match best_kind(24) {
            Ok(kind) => println!("{kind:?}"),
            Err(why) => assert!(!why.is_empty()),
        }
        assert!(best_kind(200).is_err(), "nobody has such a depth buffer");
    }
}
