//! What the uses of an X server have in common.

use std::ffi::c_void;

use openvrx_core::display::PixelRect;
use x11rb::connection::{Connection, RequestConnection};
use x11rb::protocol::randr::{self, ConnectionExt as _};
use x11rb::protocol::xproto::{AtomEnum, ConnectionExt as _, Window};
use x11rb::xcb_ffi::XCBConnection;

use super::decide::{identification, Output};

/// A connection to an X server.
pub struct Server {
    pub connection: XCBConnection,
    pub root: Window,
    /// Version of its RandR extension.
    pub randr: (u32, u32),
}

/// An output with where it is on the desktop, if it is part of that.
#[derive(Debug, Clone)]
pub struct Placed {
    pub output: Output,
    pub area: PixelRect,
    pub hz: f64,
}

/// Refreshes per second of a mode.
pub fn rate(mode: &randr::ModeInfo) -> f64 {
    let lines = f64::from(mode.vtotal);
    let lines = if mode.mode_flags.contains(randr::ModeFlag::DOUBLE_SCAN) { lines * 2.0 } else { lines };
    let lines = if mode.mode_flags.contains(randr::ModeFlag::INTERLACE) { lines / 2.0 } else { lines };
    let pixels = f64::from(mode.htotal) * lines;
    if pixels > 0.0 { f64::from(mode.dot_clock) / pixels } else { 0.0 }
}

impl Server {
    /// Connect to the one this program runs with.
    pub fn connect() -> Result<Self, String> {
        let (connection, screen) = XCBConnection::connect(None).map_err(|error| error.to_string())?;
        let root = connection.setup().roots.get(screen).ok_or("the X server has no screen")?.root;
        let mut this = Self { connection, root, randr: (0, 0) };
        this.randr = this.version().unwrap_or((0, 0));
        Ok(this)
    }

    fn version(&self) -> Option<(u32, u32)> {
        self.connection.extension_information(randr::X11_EXTENSION_NAME).ok()??;
        let version = self.connection.randr_query_version(1, 6).ok()?.reply().ok()?;
        Some((version.major_version, version.minor_version))
    }

    /// The connection as Vulkan wants it.
    pub fn pointer(&self) -> *mut c_void {
        self.connection.get_raw_xcb_connection()
    }

    /// Everything a monitor could be plugged into.
    pub fn outputs(&self) -> Result<Vec<Placed>, x11rb::errors::ReplyError> {
        let c = &self.connection;
        let atom = |name: &str| c.intern_atom(true, name.as_bytes())?.reply().map(|reply| reply.atom);
        let (edid, non_desktop, connector) = (atom("EDID")?, atom("non-desktop")?, atom("CONNECTOR_ID")?);
        let property = |output: u32, name: u32| {
            // A server that doesn't know the name has no such property.
            if name == 0 {
                return None;
            }
            let reply = c.randr_get_output_property(output, name, AtomEnum::ANY, 0, 64, false, false).ok()?.reply().ok()?;
            Some(reply).filter(|reply| reply.num_items > 0)
        };
        let number = |output, name| {
            let reply = property(output, name)?;
            match (reply.format, reply.data.as_slice()) {
                (8, [first, ..]) => Some(u32::from(*first)),
                (32, [a, b, c, d, ..]) => Some(u32::from_ne_bytes([*a, *b, *c, *d])),
                _ => None,
            }
        };
        let all = c.randr_get_screen_resources_current(self.root)?.reply()?;
        let mut outputs = Vec::new();
        for id in all.outputs {
            let about = c.randr_get_output_info(id, all.config_timestamp)?.reply()?;
            let (mut area, mut hz) = (PixelRect::default(), 0.0);
            if about.crtc != 0 {
                let crtc = c.randr_get_crtc_info(about.crtc, all.config_timestamp)?.reply()?;
                area = PixelRect { x: crtc.x.into(), y: crtc.y.into(), width: crtc.width.into(), height: crtc.height.into() };
                hz = all.modes.iter().find(|mode| mode.id == crtc.mode).map_or(0.0, rate);
            }
            outputs.push(Placed {
                output: Output {
                    id,
                    name: String::from_utf8_lossy(&about.name).into_owned(),
                    connected: about.connection == randr::Connection::CONNECTED,
                    edid: property(id, edid).and_then(|reply| identification(&reply.data)),
                    non_desktop: number(id, non_desktop) == Some(1),
                    connector: number(id, connector),
                    crtc: about.crtc,
                    crtcs: about.crtcs,
                },
                area,
                hz,
            });
        }
        Ok(outputs)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_rate_follows_from_the_clock() {
        let mut mode = randr::ModeInfo { dot_clock: 148_500_000, htotal: 2200, vtotal: 1125, ..Default::default() };
        assert_eq!(rate(&mode), 60.0);
        mode.mode_flags = randr::ModeFlag::INTERLACE;
        assert_eq!(rate(&mode), 120.0);
        mode.htotal = 0;
        assert_eq!(rate(&mode), 0.0);
    }

    /// Only looks.  WSLg has a server with one output.
    #[test]
    fn the_server_lists_its_outputs() {
        let Ok(server) = Server::connect() else {
            eprintln!("skipped: there is no X server");
            return;
        };
        let outputs = server.outputs().expect("it answers");
        println!("RandR {:?}: {outputs:?}", server.randr);
        assert!(outputs.iter().filter(|it| it.output.crtc != 0).all(|it| it.area.width > 0 && it.hz >= 0.0));
    }
}
