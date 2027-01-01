//! A window of an X server.

use std::sync::Arc;

use openvrx_vulkan::ash::{khr, vk};
use openvrx_vulkan::{Instance, Tried};
use x11rb::connection::Connection;
use x11rb::errors::ReplyOrIdError;
use x11rb::properties::WmHints;
use x11rb::protocol::xproto::{
    AtomEnum, ConfigureWindowAux, ConnectionExt as _, CreateWindowAux, EventMask, PropMode, StackMode, WindowClass, Window,
};
use x11rb::protocol::Event;
use x11rb::wrapper::ConnectionExt as _;

use super::{fitting, Kind, State};
use crate::renderer::output::linux::x11::Server;
use crate::renderer::output::Refused;

/// The window.
pub struct Shell {
    server: Arc<Server>,
    window: Window,
}

fn create(server: &Server, kind: &Kind, state: &State) -> Result<(Window, u32), ReplyOrIdError> {
    let c = &server.connection;
    let desktop = c.get_geometry(server.root)?.reply()?;
    let (at, size, covers) = match kind {
        Kind::Framed { size, .. } => ([0, 0], fitting(*size, [desktop.width.into(), desktop.height.into()]), false),
        Kind::Cover { area, .. } => ([area.x, area.y], [area.width, area.height], true),
    };
    let window = c.generate_id()?;
    let black = c.setup().roots.iter().find(|screen| screen.root == server.root).map_or(0, |screen| screen.black_pixel);
    // Nobody but the X server decides about one that covers a monitor.
    let about =
        CreateWindowAux::new().event_mask(EventMask::STRUCTURE_NOTIFY).background_pixel(black).override_redirect(u32::from(covers));
    let short = |side: u32| u16::try_from(side).unwrap_or(u16::MAX);
    c.create_window(
        x11rb::COPY_DEPTH_FROM_PARENT,
        window,
        server.root,
        at[0] as i16,
        at[1] as i16,
        short(size[0]),
        short(size[1]),
        0,
        WindowClass::INPUT_OUTPUT,
        x11rb::COPY_FROM_PARENT,
        &about,
    )?
    .check()?;
    let atom = |name: &str| c.intern_atom(false, name.as_bytes())?.reply().map(|reply| reply.atom);
    let (protocols, delete) = (atom("WM_PROTOCOLS")?, atom("WM_DELETE_WINDOW")?);
    let title = match kind {
        Kind::Framed { title, .. } => title,
        Kind::Cover { .. } => "OpenVRX",
    };
    c.change_property8(PropMode::REPLACE, window, AtomEnum::WM_NAME, AtomEnum::STRING, title.as_bytes())?;
    c.change_property8(PropMode::REPLACE, window, atom("_NET_WM_NAME")?, atom("UTF8_STRING")?, title.as_bytes())?;
    c.change_property8(PropMode::REPLACE, window, AtomEnum::WM_CLASS, AtomEnum::STRING, b"openvrx\0OpenVRX\0")?;
    c.change_property32(PropMode::REPLACE, window, protocols, AtomEnum::ATOM, &[delete])?;
    // Nothing is typed into it, so it needn't get the keyboard.
    let hints = WmHints { input: Some(false), ..WmHints::new() };
    hints.set(c, window)?;
    if covers {
        // Drivers hand its images to the monitor directly then.
        c.change_property32(PropMode::REPLACE, window, atom("_NET_WM_BYPASS_COMPOSITOR")?, AtomEnum::CARDINAL, &[1])?;
    }
    state.set_size(size);
    c.map_window(window)?;
    if covers {
        c.configure_window(window, &ConfigureWindowAux::new().stack_mode(StackMode::ABOVE))?;
    }
    c.flush()?;
    Ok((window, delete))
}

/// Listen to the server until the window is gone.
fn run(server: &Server, window: Window, delete: u32, state: &State) {
    loop {
        match server.connection.wait_for_event() {
            Ok(Event::ConfigureNotify(news)) if news.window == window => state.set_size([news.width.into(), news.height.into()]),
            Ok(Event::ClientMessage(message)) if message.window == window && message.format == 32 => {
                if message.data.as_data32()[0] == delete {
                    state.close();
                }
            }
            Ok(Event::DestroyNotify(news)) if news.window == window => return state.close(),
            Ok(_) => {}
            Err(error) => {
                tracing::debug!(%error, "the X server has gone");
                return state.close();
            }
        }
    }
}

impl Shell {
    pub fn open(kind: Kind, state: &Arc<State>) -> Result<Self, String> {
        let server = Arc::new(Server::connect()?);
        let (window, delete) = create(&server, &kind, state).map_err(|error| error.to_string())?;
        let this = Self { server: Arc::clone(&server), window };
        let state = Arc::clone(state);
        std::thread::Builder::new()
            .name("compositor-window".into())
            .spawn(move || run(&server, window, delete, &state))
            .map_err(|error| format!("no thread for the window: {error}"))?;
        Ok(this)
    }

    /// A surface on it, which has to go before it does.
    pub fn surface(&self, instance: &Instance) -> Result<vk::SurfaceKHR, Refused> {
        let calls = khr::xcb_surface::Instance::new(instance.entry(), instance.raw());
        let create = vk::XcbSurfaceCreateInfoKHR::default().connection(self.server.pointer().cast()).window(self.window);
        // SAFETY: the window and its connection exist.
        Ok(unsafe { calls.create_xcb_surface(&create, None) }.tried("preparing a window for pictures")?)
    }
}

impl Drop for Shell {
    fn drop(&mut self) {
        let c = &self.server.connection;
        // This ends the thread, which hears of it.
        if c.destroy_window(self.window).map(|cookie| cookie.ignore_error()).is_err() || c.flush().is_err() {
            tracing::debug!("the X server has gone before the window");
        }
    }
}
