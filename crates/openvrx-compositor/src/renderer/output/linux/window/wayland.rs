//! A window of a Wayland desktop.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use openvrx_vulkan::ash::{khr, vk};
use openvrx_vulkan::{Instance, Tried};
use wayland_client::protocol::wl_callback::{self, WlCallback};
use wayland_client::protocol::wl_compositor::WlCompositor;
use wayland_client::protocol::wl_output::{self, WlOutput};
use wayland_client::protocol::wl_pointer::{self, WlPointer};
use wayland_client::protocol::wl_registry::{self, WlRegistry};
use wayland_client::protocol::wl_seat::{self, WlSeat};
use wayland_client::protocol::wl_surface::WlSurface;
use wayland_client::{delegate_noop, Connection, Dispatch, EventQueue, Proxy, QueueHandle, WEnum};
use wayland_protocols::wp::viewporter::client::{wp_viewport::WpViewport, wp_viewporter::WpViewporter};
use wayland_protocols::xdg::decoration::zv1::client::zxdg_decoration_manager_v1::ZxdgDecorationManagerV1;
use wayland_protocols::xdg::decoration::zv1::client::zxdg_toplevel_decoration_v1::{self, ZxdgToplevelDecorationV1};
use wayland_protocols::xdg::shell::client::xdg_surface::{self, XdgSurface};
use wayland_protocols::xdg::shell::client::xdg_toplevel::{self, XdgToplevel};
use wayland_protocols::xdg::shell::client::xdg_wm_base::{self, XdgWmBase};

use super::{fitting, Kind, State};
use crate::renderer::output::linux::wayland::{connect, dispatch_until, display_pointer};
use crate::renderer::output::Refused;

/// How long the desktop may take to answer.
const ANSWER: Duration = Duration::from_secs(5);
/// The left mouse button, as Linux counts them.
const LEFT: u32 = 0x110;

/// A monitor of the desktop.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Screen {
    /// `DP-1`; older desktops don't say it.
    pub name: String,
    /// Pixels.
    pub size: [u32; 2],
    pub hz: f64,
}

struct Monitor {
    proxy: WlOutput,
    screen: Screen,
}

/// What the desktop has said.
#[derive(Default)]
struct Desk {
    listed: bool,
    compositor: Option<WlCompositor>,
    shell: Option<XdgWmBase>,
    decorations: Option<ZxdgDecorationManagerV1>,
    viewports: Option<WpViewporter>,
    seat: Option<WlSeat>,
    has_pointer: bool,
    monitors: Vec<Monitor>,
    window: Option<Inside>,
}

/// The window, as its thread knows it.
struct Inside {
    state: Arc<State>,
    surface: WlSurface,
    toplevel: XdgToplevel,
    /// Lays the pixels of one that covers a monitor over it one to one,
    /// whatever the desktop's scale.
    viewport: Option<WpViewport>,
    /// The size it gets when the desktop doesn't care.
    usual: [u32; 2],
    /// Its images keep the usual size.
    covers: bool,
    /// What the desktop asks for next.
    asked: [u32; 2],
    configured: bool,
}

impl Dispatch<WlRegistry, ()> for Desk {
    fn event(desk: &mut Self, registry: &WlRegistry, event: wl_registry::Event, _: &(), _: &Connection, queue: &QueueHandle<Self>) {
        let wl_registry::Event::Global { name, interface, version } = event else { return };
        if interface == WlCompositor::interface().name {
            desk.compositor = Some(registry.bind(name, version.min(4), queue, ()));
        } else if interface == XdgWmBase::interface().name {
            desk.shell = Some(registry.bind(name, 1, queue, ()));
        } else if interface == ZxdgDecorationManagerV1::interface().name {
            desk.decorations = Some(registry.bind(name, 1, queue, ()));
        } else if interface == WpViewporter::interface().name {
            desk.viewports = Some(registry.bind(name, 1, queue, ()));
        } else if interface == WlSeat::interface().name && desk.seat.is_none() {
            desk.seat = Some(registry.bind(name, 1, queue, ()));
        } else if interface == WlOutput::interface().name {
            desk.monitors.push(Monitor { proxy: registry.bind(name, version.min(4), queue, ()), screen: Screen::default() });
        }
    }
}

impl Dispatch<WlCallback, ()> for Desk {
    fn event(desk: &mut Self, _: &WlCallback, _: wl_callback::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        desk.listed = true;
    }
}

impl Dispatch<WlOutput, ()> for Desk {
    fn event(desk: &mut Self, output: &WlOutput, event: wl_output::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        let Some(monitor) = desk.monitors.iter_mut().find(|monitor| monitor.proxy == *output) else { return };
        match event {
            wl_output::Event::Mode { flags: WEnum::Value(flags), width, height, refresh } if flags.contains(wl_output::Mode::Current) => {
                monitor.screen.size = [width.max(0) as u32, height.max(0) as u32];
                monitor.screen.hz = f64::from(refresh) / 1000.0;
            }
            wl_output::Event::Name { name } => monitor.screen.name = name,
            _ => {}
        }
    }
}

impl Dispatch<WlSeat, ()> for Desk {
    fn event(desk: &mut Self, seat: &WlSeat, event: wl_seat::Event, _: &(), _: &Connection, queue: &QueueHandle<Self>) {
        let wl_seat::Event::Capabilities { capabilities: WEnum::Value(has) } = event else { return };
        if has.contains(wl_seat::Capability::Pointer) && !std::mem::replace(&mut desk.has_pointer, true) {
            seat.get_pointer(queue, ());
        }
    }
}

impl Dispatch<WlPointer, ()> for Desk {
    /// Where the desktop gives windows no title to hold them by, this one can be
    /// moved by its picture.
    fn event(desk: &mut Self, _: &WlPointer, event: wl_pointer::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        const PRESSED: WEnum<wl_pointer::ButtonState> = WEnum::Value(wl_pointer::ButtonState::Pressed);
        let wl_pointer::Event::Button { serial, button: LEFT, state: PRESSED, .. } = event else { return };
        if let (Some(window), Some(seat)) = (desk.window.as_ref().filter(|window| !window.covers), &desk.seat) {
            window.toplevel._move(seat, serial);
        }
    }
}

impl Dispatch<XdgWmBase, ()> for Desk {
    fn event(_: &mut Self, shell: &XdgWmBase, event: xdg_wm_base::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        if let xdg_wm_base::Event::Ping { serial } = event {
            shell.pong(serial);
        }
    }
}

impl Dispatch<XdgToplevel, ()> for Desk {
    fn event(desk: &mut Self, _: &XdgToplevel, event: xdg_toplevel::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        let Some(window) = &mut desk.window else { return };
        match event {
            xdg_toplevel::Event::Configure { width, height, .. } => window.asked = [width.max(0) as u32, height.max(0) as u32],
            xdg_toplevel::Event::Close => window.state.close(),
            _ => {}
        }
    }
}

impl Dispatch<XdgSurface, ()> for Desk {
    fn event(desk: &mut Self, surface: &XdgSurface, event: xdg_surface::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        let xdg_surface::Event::Configure { serial } = event else { return };
        surface.ack_configure(serial);
        let Some(window) = &mut desk.window else { return };
        window.configured = true;
        // The desktop leaves the size to the window with zeros.
        let size = if window.asked.contains(&0) { window.usual } else { window.asked };
        if !window.covers {
            window.state.set_size(size);
            return;
        }
        window.state.set_size(window.usual);
        // Both take effect with the next picture.
        match &window.viewport {
            Some(viewport) => viewport.set_destination(size[0] as i32, size[1] as i32),
            None if window.surface.version() >= 3 => window.surface.set_buffer_scale((window.usual[0] / size[0].max(1)).max(1) as i32),
            None => {}
        }
    }
}

delegate_noop!(Desk: ignore WlCompositor);
delegate_noop!(Desk: ignore WlSurface);
delegate_noop!(Desk: ignore ZxdgDecorationManagerV1);
delegate_noop!(Desk: ignore ZxdgToplevelDecorationV1);
delegate_noop!(Desk: ignore WpViewporter);
delegate_noop!(Desk: ignore WpViewport);

fn enter() -> Result<(Connection, EventQueue<Desk>, Desk), String> {
    let connection = connect()?;
    let mut queue = connection.new_event_queue();
    let handle = queue.handle();
    connection.display().get_registry(&handle, ());
    let mut desk = Desk::default();
    // Once for what there is, and once for what that says about itself.
    for _ in 0..2 {
        desk.listed = false;
        connection.display().sync(&handle, ());
        if !dispatch_until(&mut queue, &mut desk, ANSWER, |desk| desk.listed).map_err(|error| error.to_string())? {
            return Err("the desktop doesn't answer".into());
        }
    }
    Ok((connection, queue, desk))
}

/// The monitors of the desktop.
pub fn screens() -> Result<Vec<Screen>, String> {
    let (_, _, desk) = enter()?;
    Ok(desk.monitors.into_iter().map(|monitor| monitor.screen).collect())
}

/// The window.
pub struct Shell {
    connection: Connection,
    handle: QueueHandle<Desk>,
    surface: WlSurface,
    role: XdgSurface,
    toplevel: XdgToplevel,
    decoration: Option<ZxdgToplevelDecorationV1>,
    viewport: Option<WpViewport>,
    stop: Arc<AtomicBool>,
}

impl Shell {
    pub fn open(kind: Kind, state: &Arc<State>) -> Result<Self, String> {
        let (connection, mut queue, mut desk) = enter()?;
        let handle = queue.handle();
        let (Some(compositor), Some(shell)) = (&desk.compositor, &desk.shell) else {
            return Err("the desktop has no ordinary windows".into());
        };
        let surface = compositor.create_surface(&handle, ());
        let role = shell.get_xdg_surface(&surface, &handle, ());
        let toplevel = role.get_toplevel(&handle, ());
        toplevel.set_app_id("openvrx".into());
        let (mut decoration, mut viewport) = (None, None);
        let (usual, covers) = match &kind {
            Kind::Framed { title, size } => {
                toplevel.set_title(title.clone());
                decoration = desk.decorations.as_ref().map(|manager| manager.get_toplevel_decoration(&toplevel, &handle, ()));
                if let Some(decoration) = &decoration {
                    decoration.set_mode(zxdg_toplevel_decoration_v1::Mode::ServerSide);
                }
                (fitting(*size, desk.monitors.first().map_or([0; 2], |monitor| monitor.screen.size)), false)
            }
            Kind::Cover { name, area } => {
                toplevel.set_title("OpenVRX".into());
                let monitor = desk.monitors.iter().find(|monitor| monitor.screen.name == *name);
                let monitor = monitor.ok_or_else(|| format!("the desktop has no monitor {name}"))?;
                toplevel.set_fullscreen(Some(&monitor.proxy));
                viewport = desk.viewports.as_ref().map(|manager| manager.get_viewport(&surface, &handle, ()));
                ([area.width, area.height], true)
            }
        };
        desk.window = Some(Inside {
            state: Arc::clone(state),
            surface: surface.clone(),
            toplevel: toplevel.clone(),
            viewport: viewport.clone(),
            usual,
            covers,
            asked: [0; 2],
            configured: false,
        });
        surface.commit();
        let stop = Arc::new(AtomicBool::new(false));
        let this = Self { connection, handle, surface, role, toplevel, decoration, viewport, stop: Arc::clone(&stop) };
        let configured = |desk: &Desk| desk.window.as_ref().is_some_and(|window| window.configured);
        if !dispatch_until(&mut queue, &mut desk, ANSWER, configured).map_err(|error| error.to_string())? {
            return Err("the desktop doesn't show the window".into());
        }
        let state = Arc::clone(state);
        std::thread::Builder::new()
            .name("compositor-window".into())
            .spawn(move || {
                while !stop.load(Ordering::Acquire) {
                    if let Err(error) = queue.blocking_dispatch(&mut desk) {
                        tracing::debug!(%error, "the Wayland desktop has gone");
                        break;
                    }
                }
                state.close();
            })
            .map_err(|error| format!("no thread for the window: {error}"))?;
        Ok(this)
    }

    /// A surface on it, which has to go before it does.
    pub fn surface(&self, instance: &Instance) -> Result<vk::SurfaceKHR, Refused> {
        let calls = khr::wayland_surface::Instance::new(instance.entry(), instance.raw());
        let surface = self.surface.id().as_ptr().cast();
        let create = vk::WaylandSurfaceCreateInfoKHR::default().display(display_pointer(&self.connection)).surface(surface);
        // SAFETY: both exist, and belong together.
        Ok(unsafe { calls.create_wayland_surface(&create, None) }.tried("preparing a window for pictures")?)
    }
}

impl Drop for Shell {
    fn drop(&mut self) {
        // In the order the protocol wants.
        if let Some(decoration) = &self.decoration {
            decoration.destroy();
        }
        if let Some(viewport) = &self.viewport {
            viewport.destroy();
        }
        self.toplevel.destroy();
        self.role.destroy();
        self.surface.destroy();
        self.stop.store(true, Ordering::Release);
        // The answer wakes the thread up, which ends then.
        self.connection.display().sync(&self.handle, ());
        if let Err(error) = self.connection.flush() {
            tracing::debug!(%error, "the desktop has gone before the window");
        }
    }
}
