//! Borrowing the headset's display from an X server.
//!
//! The server keeps displays that call themselves "non-desktop" out of the
//! desktop.  Since RandR 1.6 it lends the connector as a file of the kernel, as
//! a Wayland desktop does.  Drivers can also talk to the server on their own
//! (`VK_EXT_acquire_xlib_display`), which NVIDIA's has done for longer; that
//! goes through Xlib, which is loaded only for this.

use std::ffi::{c_char, c_int, c_ulong, c_void};
use std::os::fd::OwnedFd;
use std::sync::{Arc, Mutex, OnceLock};

use openvrx_core::display::EdidId;
use openvrx_vulkan::ash::{ext, khr, vk};
use openvrx_vulkan::Tried;
use x11rb::connection::Connection;
use x11rb::protocol::randr::{ConnectionExt as _, Notify, NotifyMask};
use x11rb::protocol::Event;

use super::decide::{drivers_display, free_crtc, headsets_output, Output, Place};
use super::display::{needs, Lease, Leased, Taken};
use super::session::Lends;
use super::x11::Server;
use crate::gpu::Gpu;
use crate::renderer::output::Refused;

/// What is known about the headset's display.
#[derive(Clone, Copy)]
pub struct Sought<'a> {
    pub headset: &'a str,
    pub edid: Option<EdidId>,
    pub place: Option<&'a Place>,
    pub size: [u32; 2],
}

struct RandrLease {
    server: Server,
    id: u32,
    ended: bool,
}

impl Lease for RandrLease {
    fn lost(&mut self) -> Option<String> {
        loop {
            match self.server.connection.poll_for_event() {
                Ok(None) => return self.ended.then(|| "the X server has taken it back".into()),
                Ok(Some(Event::RandrNotify(notify))) => {
                    // Other kinds of news have other things in the same place.
                    if notify.sub_code == Notify::LEASE {
                        let news = notify.u.as_lc();
                        self.ended |= news.lease == self.id && news.created == 0;
                    }
                }
                Ok(Some(_)) => {}
                Err(error) => return Some(format!("the X server has gone: {error}")),
            }
        }
    }
}

impl Drop for RandrLease {
    fn drop(&mut self) {
        // The display goes dark and stays out of the desktop.
        let freed = self.server.connection.randr_free_lease(self.id, 1).map(|cookie| cookie.ignore_error());
        if freed.is_err() || self.server.connection.flush().is_err() {
            tracing::debug!("the X server has gone before it got the headset's display back");
        }
    }
}

/// A display lent by the X server.
pub struct Borrowed {
    /// The kernel's number for the connector, if the server tells.
    pub connector: Option<u32>,
    pub name: String,
    pub file: OwnedFd,
    pub lease: Leased,
}

/// Borrow the connector of the headset.  `Ok(None)` when the server has none to
/// lend; `lends` says why.
pub fn borrow(server: Server, sought: Sought<'_>, lends: &mut Lends) -> Result<Option<Borrowed>, Refused> {
    let Sought { headset, .. } = sought;
    let Some((output, all)) = find(&server, sought, lends)? else { return Ok(None) };
    let busy: Vec<u32> = all.iter().map(|output| output.crtc).filter(|crtc| *crtc != 0).collect();
    let Some(crtc) = free_crtc(&output, &busy) else {
        return Err(Refused::for_now(format!(
            "The graphics card can't run the display of the {headset} besides the monitors. Unplug or switch off one of them."
        )));
    };
    let gone = |error: x11rb::errors::ReplyOrIdError| {
        let who = "Another program may have it: close SteamVR, Monado and everything else for headsets.";
        Refused::for_now(format!("The X server doesn't lend the display of the {headset} ({error}). {who}"))
    };
    let lent = (|| {
        let connection = &server.connection;
        connection.randr_select_input(server.root, NotifyMask::LEASE)?;
        let id = connection.generate_id()?;
        let reply = connection.randr_create_lease(server.root, id, &[crtc], &[output.id])?.reply()?;
        Ok((id, reply.master_fd))
    })();
    let (id, file) = lent.map_err(gone)?;
    let lease = Arc::new(Mutex::new(RandrLease { server, id, ended: false }));
    Ok(Some(Borrowed { connector: output.connector, name: output.name, file, lease }))
}

fn find(server: &Server, sought: Sought<'_>, lends: &mut Lends) -> Result<Option<(Output, Vec<Output>)>, Refused> {
    if server.randr < (1, 6) {
        *lends = Lends::Never;
        return Ok(None);
    }
    let outputs = server.outputs().map_err(|e| Refused::for_now(format!("The X server doesn't tell which displays there are: {e}")))?;
    let mut outputs: Vec<_> = outputs.into_iter().map(|placed| placed.output).collect();
    tracing::debug!(?outputs, "outputs of the X server");
    let kept = outputs.iter().any(|output| output.connected && output.non_desktop);
    *lends = if kept { Lends::Others } else { Lends::Nothing };
    let chosen = headsets_output(&outputs, sought.edid, sought.place);
    Ok(chosen.map(|index| outputs[index].clone()).map(|output| (output, std::mem::take(&mut outputs))))
}

// ----- through the driver --------------------------------------------------

type Display = c_void;
type OnError = Option<unsafe extern "C" fn(*mut Display, *mut c_void) -> c_int>;

/// The few calls of Xlib that are needed.
struct Xlib {
    open: unsafe extern "C" fn(*const c_char) -> *mut Display,
    close: unsafe extern "C" fn(*mut Display) -> c_int,
    on_error: unsafe extern "C" fn(OnError) -> OnError,
    sync: unsafe extern "C" fn(*mut Display, c_int) -> c_int,
    _library: libloading::Library,
}

/// Xlib ends the program at the first request that a server refuses.  The
/// driver's own answer says as much as is needed.
unsafe extern "C" fn stay_alive(_: *mut Display, _: *mut c_void) -> c_int {
    tracing::debug!("the X server refused something that the graphics driver asked for");
    0
}

impl Xlib {
    fn get() -> Option<&'static Self> {
        static LOADED: OnceLock<Option<Xlib>> = OnceLock::new();
        let load = || {
            // SAFETY: the system's own library, and its documented calls.
            let loaded: Result<Xlib, libloading::Error> = unsafe {
                (|| {
                    let library = libloading::Library::new("libX11.so.6")?;
                    // Several threads can have connections of their own.
                    let threads = library.get::<unsafe extern "C" fn() -> c_int>(b"XInitThreads\0")?;
                    threads();
                    Ok(Xlib {
                        open: *library.get(b"XOpenDisplay\0")?,
                        close: *library.get(b"XCloseDisplay\0")?,
                        on_error: *library.get(b"XSetErrorHandler\0")?,
                        sync: *library.get(b"XSync\0")?,
                        _library: library,
                    })
                })()
            };
            loaded.inspect_err(|error| tracing::debug!(%error, "Xlib can't be loaded")).ok()
        };
        LOADED.get_or_init(load).as_ref()
    }
}

/// A connection through Xlib, which holds the display that was taken with it.
struct XlibLease {
    calls: &'static Xlib,
    display: *mut Display,
}

// SAFETY: Xlib locks its connections once it was told about threads, and only one
// thread at a time has this anyway.
unsafe impl Send for XlibLease {}

impl XlibLease {
    fn open() -> Option<Self> {
        let calls = Xlib::get()?;
        // SAFETY: plain call; the default name is the one in the environment.
        let display = unsafe { (calls.open)(std::ptr::null()) };
        (!display.is_null()).then_some(Self { calls, display })
    }

    /// Do something with the connection that a server may refuse.
    fn carefully<T>(&self, what: impl FnOnce(*mut vk::Display) -> T) -> T {
        // SAFETY: the connection is open, and the old handler is put back.
        unsafe {
            let before = (self.calls.on_error)(Some(stay_alive));
            let result = what(self.display.cast());
            (self.calls.sync)(self.display, 0);
            (self.calls.on_error)(before);
            result
        }
    }
}

impl Lease for XlibLease {
    /// The driver notices by itself: the next picture is refused.
    fn lost(&mut self) -> Option<String> {
        None
    }
}

impl Drop for XlibLease {
    fn drop(&mut self) {
        // SAFETY: it is this one's, and the display was released.
        unsafe { (self.calls.close)(self.display) };
    }
}

/// Have the driver take the headset's display from the X server.  `Ok(None)` when
/// it doesn't know which one it is.  Returns the display, its name for the log,
/// and the lease.
pub fn take_through_driver(gpu: &Gpu, sought: Sought<'_>) -> Result<Option<(Taken, String, Leased)>, Refused> {
    let instance = gpu.device.instance();
    needs(gpu, &[ext::acquire_xlib_display::NAME])?;
    let Some(connection) = XlibLease::open() else { return Ok(None) };
    let outputs = match Server::connect().map(|server| server.outputs()) {
        Ok(Ok(outputs)) => outputs.into_iter().map(|placed| placed.output).collect(),
        _ => Vec::new(),
    };
    let card = gpu.device.card().raw;
    let calls = ext::acquire_xlib_display::Instance::new(instance.entry(), instance.raw());
    let of_output = |output: &Output| {
        let mut display = vk::DisplayKHR::null();
        // SAFETY: the card belongs to the instance, and the connection is open.
        let result = connection.carefully(|x| unsafe {
            (calls.fp().get_rand_r_output_display_ext)(card, x, c_ulong::from(output.id) as _, &mut display).result()
        });
        result.ok().map(|()| display).filter(|display| *display != vk::DisplayKHR::null())
    };
    let by_server = headsets_output(&outputs, sought.edid, sought.place).and_then(|index| {
        let output = &outputs[index];
        of_output(output).map(|display| (display, output.name.clone()))
    });
    let found = match by_server {
        Some(found) => Some(found),
        None => {
            let displays = khr::display::Instance::new(instance.entry(), instance.raw());
            // SAFETY: as above.
            let listed = unsafe { displays.get_physical_device_display_properties(card) };
            let listed = listed.tried("asking for the displays of the graphics card")?;
            let on_desktop: Vec<_> = outputs.iter().filter(|output| output.crtc != 0).map(&of_output).collect();
            // A monitor that the driver can't name could be any of those listed.
            if on_desktop.contains(&None) {
                tracing::debug!("the driver doesn't say which of its displays are monitors");
                return Ok(None);
            }
            let known: Vec<_> = listed
                .iter()
                .map(|about| {
                    let size = about.physical_resolution;
                    ([size.width, size.height], on_desktop.contains(&Some(about.display)))
                })
                .collect();
            tracing::debug!(?known, "displays that the graphics driver lists");
            drivers_display(&known, sought.size).map(|index| (listed[index].display, "the graphics driver".to_owned()))
        }
    };
    let Some((display, name)) = found else { return Ok(None) };
    // SAFETY: as above; the display is one of the card's.
    let taken = connection.carefully(|x| unsafe { (calls.fp().acquire_xlib_display_ext)(card, x, display).result() });
    taken.map_err(|result| {
        Refused::for_now(format!(
            "The X server doesn't hand over the display of the {} ({result:?}). Another program may have it: close SteamVR, Monado and \
             everything else for headsets.",
            sought.headset
        ))
    })?;
    let lease: Leased = Arc::new(Mutex::new(connection));
    // SAFETY: it was just taken.
    let taken = unsafe { Taken::already(&gpu.device, display, Arc::clone(&lease)) };
    Ok(Some((taken, name, lease)))
}
