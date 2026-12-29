//! On a panel that NVIDIA's graphics driver hides from Windows.
//!
//! In what NVIDIA calls direct mode only programs that ask the driver see the
//! headset. The driver hands the panel to one of them, and that program makes
//! the images with it and shows them one by one.
//!
//! Everything that deals with the driver happens on one thread with a
//! Direct3D device of its own, the same way SteamVR's compositor uses the
//! interface from one device. The frame loop only draws into an image that
//! both devices share and says when it is done, so it never waits for the
//! driver, and the driver never touches the frame loop's context.
//!
//! It was tried on a Dell Visor and an HTC Vive with version 610.88 of the
//! driver, and the picture looked right to the person who wore them.
//! [`SWITCH`] turns it off, should another headset or version of the driver
//! have trouble with it.

mod interface;

use std::os::windows::io::{AsRawHandle, BorrowedHandle, FromRawHandle, OwnedHandle};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, TryRecvError};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use openvrx_core::display::DisplayGeometry;
use openvrx_core::time::{performance_counter_to_ns, shared_now_ns};
use openvrx_ipc::session::SwapchainRequest;
use windows::core::Interface as _;
use windows::Win32::Foundation::{HANDLE, WAIT_FAILED};
use windows::Win32::Graphics::Direct3D11::{
    ID3D11Fence, ID3D11RenderTargetView, ID3D11Texture2D, D3D11_BIND_RENDER_TARGET, D3D11_TEXTURE2D_DESC,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_R8G8B8A8_TYPELESS, DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_FORMAT_R8G8B8A8_UNORM_SRGB};
use windows::Win32::System::Threading::{CreateEventW, SetEvent, WaitForMultipleObjects};

use self::interface::{Failed, Interface, Missing, Mode, Taken};
use super::queue::{Longest, Queue};
use super::reserved::SILENCE_NS;
use super::{distinct_rates, Feedback, Moment, Output, Refused, Shown};
use crate::gpu::{handle, AdapterChoice, FenceState, Gpu, Rank, SharedFence, SharedTexture};
use crate::renderer::paint::tools::target_view;
use crate::renderer::paint::{Canvas, Painter};
use crate::renderer::wait::Precedence;

/// The environment variable that switches this output off, with the value 0.
const SWITCH: &str = "OPENVRX_NVIDIA_DIRECT";
/// Images of the display: one is on it, one waits for the next refresh, and
/// one is copied to.
const SURFACES: usize = 3;
/// Pictures that can be on their way at the same time: the display's images
/// but for the one that is on it.
const DEEPEST: u32 = SURFACES as u32 - 1;
/// Images the frame loop draws to: all but one wait to be copied or are, the
/// last one is drawn to.
const DRAWN: u32 = DEEPEST;
/// The longest the thread sleeps before it looks whether it has to stop.
const NAP_MS: u32 = 100;
/// Switching a panel on takes less than a second.
const PATIENCE: Duration = Duration::from_secs(10);
/// A display that runs at another rate than it was told to: how far off.
const WRONG_HZ: f64 = 5.0;
/// More refreshes than there can be between two looks at the driver's count:
/// after a second without one, the output is closed.
const MOST_AT_ONCE: u32 = 1000;
/// So many refreshes after a picture was given to the driver, it is on the
/// display, whatever the count says.
const LANDS_AFTER: u32 = 3;

/// The mode with the panel's size whose rate is nearest to the wanted one.
fn best(modes: &[Mode], size: [u32; 2], hz: f64) -> Option<&Mode> {
    let fitting = modes.iter().filter(|m| [m.width, m.height] == size && m.is_rgba8() && m.hz() > 1.0);
    fitting.min_by(|a, b| (a.hz() - hz).abs().total_cmp(&(b.hz() - hz).abs()))
}

/// What was found among the displays in direct mode.
#[derive(Debug, PartialEq)]
enum Found {
    Nothing,
    One(u32, Mode),
    /// Displays of the headset's maker, none of them in a mode that fits.
    WrongSize,
    /// Nobody knows which of them is the headset's.
    Several(usize),
}

/// Which of the displays of the headset's maker is the headset's: the only
/// one that can show pictures of its size.
fn choose(displays: &[(u32, Vec<Mode>)], size: [u32; 2], hz: f64) -> Found {
    let fitting: Vec<_> = displays.iter().filter_map(|(id, modes)| Some((*id, *best(modes, size, hz)?))).collect();
    match fitting[..] {
        [] if displays.is_empty() => Found::Nothing,
        [] => Found::WrongSize,
        [(id, mode)] => Found::One(id, mode),
        _ => Found::Several(fitting.len()),
    }
}

/// An event that wakes one waiting thread.
struct Alarm(OwnedHandle);

impl Alarm {
    fn new() -> windows::core::Result<Self> {
        // SAFETY: the handle is new and ours.
        unsafe { Ok(Self(OwnedHandle::from_raw_handle(CreateEventW(None, false, false, None)?.0))) }
    }

    fn handle(&self) -> HANDLE {
        HANDLE(self.0.as_raw_handle())
    }

    fn ring(&self) -> windows::core::Result<()> {
        // SAFETY: the event exists as long as `self`.
        unsafe { SetEvent(self.handle()) }
    }
}

/// A picture that is ready to go to the display.
#[derive(Debug, Clone, Copy)]
struct Parcel {
    number: u64,
    /// The drawn image it is in.
    image: usize,
    /// When it was handed over.
    handed_ns: u64,
}

/// A picture that goes into one of the display's images.
struct Filling {
    parcel: Parcel,
    surface: u32,
    /// The graphics card is done with it.
    filled: bool,
}

/// Refreshes since the driver's count was `last`.  `None` when it has begun
/// to count anew.
fn passed(last: u32, now: u32) -> Option<u32> {
    // After 2^32 it goes on with 0, which is something else.
    Some(now.wrapping_sub(last)).filter(|count| *count <= MOST_AT_ONCE)
}

/// A picture the driver has been given.
#[derive(Debug, Clone, Copy)]
struct Flight {
    number: u64,
    /// The last refresh there had been when the driver had it for certain.
    after: u32,
    /// Refreshes that were noticed since.
    noticed: u32,
}

impl Flight {
    /// There was a refresh, and the driver's count is this now, which is so
    /// many more than before ([`passed`]).  Says whether the picture is on the
    /// display since then, or since one before.
    ///
    /// If it never were, no other picture would get there any more.  So a count
    /// that makes no sense isn't waited for.
    fn has_landed(&mut self, refresh: u32, passed: Option<u32>) -> bool {
        self.noticed += 1;
        passed.is_none() || (refresh.wrapping_sub(self.after) as i32) > 0 || self.noticed >= LANDS_AFTER
    }
}

/// What the frame loop and the display's thread share.
struct Counter {
    queue: Mutex<Queue>,
    parcels: Mutex<VecDeque<Parcel>>,
    /// From handing a picture over until the driver had it.
    way: Longest,
    stop: AtomicBool,
    /// There is a parcel, or it is time to stop.
    alarm: Alarm,
}

impl Counter {
    /// The next picture, without keeping the others locked.
    fn next_parcel(&self) -> Option<Parcel> {
        locked(&self.parcels).pop_front()
    }
}

fn locked<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// What the thread needs to begin.
struct Order {
    headset: String,
    interface: Interface,
    maker: u16,
    display: u32,
    mode: Mode,
    /// The graphics card OpenVRX draws with.
    adapter: u64,
    // Handles of its own, so that it doesn't matter how long it takes.
    drawn: Vec<OwnedHandle>,
    fence: OwnedHandle,
}

/// The panel, on the thread that has it.
struct Panel {
    headset: String,
    // Images go before the display is given back.
    surfaces: Vec<(u32, ID3D11Texture2D)>,
    next: usize,
    drawn: Vec<ID3D11Texture2D>,
    /// The frame loop has drawn a picture.
    ready: ID3D11Fence,
    /// The display's image is filled.
    copied: SharedFence,
    copied_alarm: Alarm,
    /// The pictures that are being copied or wait until the one before is on
    /// the display.
    filling: VecDeque<Filling>,
    flight: Option<Flight>,
    /// How long the driver took for the last picture.
    showing_ns: u64,
    /// The last picture that has been on the display.
    landed: u64,
    refresh_event: HANDLE,
    taken: Taken,
    gpu: Gpu,
}

impl Panel {
    fn open(order: Order) -> Result<(Self, f64), Refused> {
        let Order { headset, interface, maker, display, mode, adapter, drawn, fence } = order;
        let refused = |error: Failed| {
            Refused::for_now(format!(
                "NVIDIA's driver doesn't let OpenVRX draw on the display of the {headset}: {error}. \
                 If SteamVR or another program for headsets is running, close it."
            ))
        };
        let gpu = Gpu::new(AdapterChoice::Luid(adapter), false)?;
        // The copy waits for the card as well as the drawing does.
        if let Err(error) = gpu.go_first() {
            tracing::warn!("the pictures' way to the headset may wait behind other work on the graphics card: {error}");
        }
        let mut taken = Taken::take(interface, maker, display, gpu.device.cast()?).map_err(refused)?;
        let mut surfaces = Vec::new();
        for _ in 0..SURFACES {
            let (number, shared) = taken.create_surface(&mode).map_err(refused)?;
            let mut opened: Option<ID3D11Texture2D> = None;
            // SAFETY: the handle comes from the driver and is for this call;
            // the result is checked.
            unsafe { gpu.device.OpenSharedResource(shared, &mut opened)? };
            let texture = opened.filter(|t| shows(t, &mode)).ok_or_else(|| {
                Refused::for_good(format!(
                    "NVIDIA's driver made images for the display of the {headset} that OpenVRX doesn't know how to fill. \
                     This version of the driver may work differently."
                ))
            })?;
            // Nothing of somebody's last picture is to be seen.
            let view = target_view(&gpu, &texture, DXGI_FORMAT_R8G8B8A8_UNORM_SRGB, 1)?;
            // SAFETY: plain COM call on the thread that has the context.
            unsafe { gpu.context.ClearRenderTargetView(&view, &[0.0, 0.0, 0.0, 1.0]) };
            surfaces.push((number, texture));
        }
        // SAFETY: the handles are valid, and the results are checked.
        let (drawn, ready) = unsafe {
            gpu.context.Flush();
            let open = |image: &OwnedHandle| gpu.device.OpenSharedResource1::<_, ID3D11Texture2D>(HANDLE(image.as_raw_handle()));
            let images = drawn.iter().map(open).collect::<windows::core::Result<Vec<_>>>()?;
            let mut ready: Option<ID3D11Fence> = None;
            gpu.device.OpenSharedFence(HANDLE(fence.as_raw_handle()), &mut ready)?;
            (images, ready.ok_or_else(|| Refused::for_now("the graphics driver shares no fence"))?)
        };
        let copied = gpu.create_shared_fence()?;
        taken.set_mode(&mode).map_err(refused)?;
        let now = taken.mode().map_err(refused)?;
        if [now.width, now.height] != [mode.width, mode.height] || (now.hz() - mode.hz()).abs() > WRONG_HZ {
            return Err(Refused::for_now(format!(
                "The display of the {headset} runs with {} x {} pixels at {:.0} Hz instead of {} x {} at {:.0} Hz.",
                now.width,
                now.height,
                now.hz(),
                mode.width,
                mode.height,
                mode.hz()
            )));
        }
        let refresh_event = taken.refresh_event().map_err(refused)?;
        let copied_alarm = Alarm::new()?;
        let panel = Self {
            headset,
            surfaces,
            next: 0,
            drawn,
            ready,
            copied,
            copied_alarm,
            filling: VecDeque::with_capacity(SURFACES),
            flight: None,
            showing_ns: 0,
            landed: 0,
            refresh_event,
            taken,
            gpu,
        };
        Ok((panel, now.hz()))
    }

    fn lost(&self, error: impl std::fmt::Display) -> Refused {
        Refused::for_now(format!("The display of the {} takes no more pictures: {error}", self.headset))
    }

    /// Show pictures until it is time to stop.
    fn run(&mut self, counter: &Counter) -> Result<(), Refused> {
        // Waking up late here costs a whole refresh.
        let _precedence = Precedence::take();
        let events = [self.refresh_event, counter.alarm.handle(), self.copied_alarm.handle()];
        let mut last = self.taken.refreshes().map_err(|e| self.lost(e))?.number;
        while !counter.stop.load(Ordering::Relaxed) {
            // SAFETY: the events exist as long as the display is taken,
            // `counter` is there and `self` is.
            if unsafe { WaitForMultipleObjects(&events, false, NAP_MS) } == WAIT_FAILED {
                return Err(self.lost(windows::core::Error::from_win32()));
            }
            let refreshes = self.taken.refreshes().map_err(|e| self.lost(e))?;
            if refreshes.number != last {
                let count = passed(last, refreshes.number);
                if count.is_none() {
                    tracing::debug!(last, now = refreshes.number, "NVIDIA's driver counts the refreshes anew");
                }
                last = refreshes.number;
                if let Some(flight) = self.flight.take_if(|f| f.has_landed(last, count)) {
                    self.landed = flight.number;
                }
                locked(&counter.queue).refresh(performance_counter_to_ns(refreshes.time), count.unwrap_or(1), self.landed);
            }
            while let Some(parcel) = counter.next_parcel() {
                self.fill(parcel)?;
            }
            self.look_at_filled(counter)?;
            self.show(counter)?;
        }
        Ok(())
    }

    /// Copy a picture into the next of the display's images.
    fn fill(&mut self, parcel: Parcel) -> Result<(), Refused> {
        let (surface, texture) = &self.surfaces[self.next];
        // SAFETY: plain COM calls on the thread that has the context. Both
        // images have the same size and kind of pixels; the card waits with
        // the copy until the picture is drawn. The alarm lives as long as
        // the fence.
        unsafe {
            self.gpu.context.Wait(&self.ready, parcel.number)?;
            self.gpu.context.CopyResource(texture, &self.drawn[parcel.image]);
            self.gpu.context.Signal(&self.copied.fence, parcel.number)?;
            self.gpu.context.Flush();
            self.copied.fence.SetEventOnCompletion(parcel.number, self.copied_alarm.handle())?;
        }
        self.filling.push_back(Filling { parcel, surface: *surface, filled: false });
        self.next = (self.next + 1) % self.surfaces.len();
        Ok(())
    }

    /// Notice which pictures the graphics card is done with.
    fn look_at_filled(&mut self, counter: &Counter) -> Result<(), Refused> {
        for index in 0..self.filling.len() {
            let Filling { parcel, filled, .. } = &self.filling[index];
            if *filled {
                continue;
            }
            match self.copied.state(parcel.number) {
                FenceState::Pending => break,
                FenceState::Lost => return Err(self.lost("the graphics driver has started over")),
                FenceState::Reached => {}
            }
            // One that has to wait for its turn could have been shown that
            // much later.
            let now_ns = shared_now_ns();
            if index > 0 || !locked(&counter.queue).is_due(parcel.number, now_ns) {
                counter.way.note(now_ns.saturating_sub(parcel.handed_ns) + self.showing_ns);
                self.filling[index].filled = true;
            }
        }
        Ok(())
    }

    /// Give the driver the first picture if the graphics card is done with it
    /// and it is meant for the next refresh, which is when the driver shows what
    /// it is given.  The one before has to be on the display by then.
    fn show(&mut self, counter: &Counter) -> Result<(), Refused> {
        let Some(&Filling { parcel, surface, filled }) = self.filling.front() else { return Ok(()) };
        if self.copied.state(parcel.number) != FenceState::Reached || !locked(&counter.queue).is_due(parcel.number, shared_now_ns()) {
            return Ok(());
        }
        self.filling.pop_front();
        let before_ns = shared_now_ns();
        self.taken.present(surface).map_err(|e| self.lost(e))?;
        let now_ns = shared_now_ns();
        self.showing_ns = now_ns - before_ns;
        if !filled {
            counter.way.note(now_ns.saturating_sub(parcel.handed_ns));
        }
        // Whether it came before a refresh that happened meanwhile, nobody
        // knows. So it counts from the next one.
        let after = self.taken.refreshes().map_err(|e| self.lost(e))?.number;
        // Asking may have taken until after the refresh as well. Then being late
        // says nothing about the driver.
        locked(&counter.queue).given(parcel.number, before_ns, now_ns, shared_now_ns());
        self.flight = Some(Flight { number: parcel.number, after, noticed: 0 });
        Ok(())
    }
}

impl Drop for Panel {
    fn drop(&mut self) {
        self.surfaces.clear();
        self.drawn.clear();
        // Direct3D lets go of images only once it has nothing to do with
        // them any more.
        // SAFETY: plain COM calls on the thread that has the context.
        unsafe {
            self.gpu.context.ClearState();
            self.gpu.context.Flush();
        }
    }
}

/// The driver's image is one OpenVRX can copy its picture into.
fn shows(texture: &ID3D11Texture2D, mode: &Mode) -> bool {
    let mut desc = D3D11_TEXTURE2D_DESC::default();
    // SAFETY: plain COM call that fills in `desc`.
    unsafe { texture.GetDesc(&mut desc) };
    let pixels = [DXGI_FORMAT_R8G8B8A8_TYPELESS, DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_FORMAT_R8G8B8A8_UNORM_SRGB];
    [desc.Width, desc.Height] == [mode.width, mode.height]
        && pixels.contains(&desc.Format)
        && (desc.MipLevels, desc.ArraySize, desc.SampleDesc.Count) == (1, 1, 1)
        && desc.BindFlags & D3D11_BIND_RENDER_TARGET.0 as u32 != 0
}

/// Ends the display's thread when dropped.
struct Thread {
    counter: Arc<Counter>,
    /// Says why, when the display has gone; closed when the thread ends.
    gone: Receiver<Refused>,
}

impl Drop for Thread {
    fn drop(&mut self) {
        self.counter.stop.store(true, Ordering::Relaxed);
        if let Err(error) = self.counter.alarm.ring() {
            tracing::debug!("the display's thread will notice a little later that it has to stop: {error}");
        }
        // Until the panel has been given back, nobody can take it again.
        loop {
            match self.gone.recv_timeout(Duration::from_secs(2)) {
                Ok(_) => {}
                Err(RecvTimeoutError::Disconnected) => return,
                Err(RecvTimeoutError::Timeout) => {
                    tracing::warn!("NVIDIA's driver takes long to take the headset's display back");
                    return;
                }
            }
        }
    }
}

/// The headset's panel, through NVIDIA's driver.
pub struct NvidiaDirect {
    headset: String,
    size: [u32; 2],
    hz: f64,
    rates: Vec<f32>,
    thread: Thread,
    drawn: Vec<(SharedTexture, ID3D11RenderTargetView)>,
    next: usize,
    /// The picture that was drawn last is in there.
    has_drawn: bool,
    number: u64,
    started_ns: u64,
    fence: SharedFence,
    gpu: Gpu,
}

impl NvidiaDirect {
    /// Nobody has switched it off.
    fn is_allowed() -> bool {
        std::env::var(SWITCH).map_or(true, |value| value != "0")
    }

    /// Use the headset's panel if NVIDIA's driver keeps it. `Ok(None)` when
    /// it has none like that, or when this output is switched off.
    pub fn open_for(gpu: &Gpu, headset: &str, geometry: &DisplayGeometry) -> Result<Option<Self>, Refused> {
        if !Self::is_allowed() {
            tracing::info!("NVIDIA's direct mode isn't used, because {SWITCH} is 0");
            return Ok(None);
        }
        Self::find(gpu, headset, geometry, Interface::load)
    }

    /// Whether NVIDIA's driver keeps the headset's panel, so that the
    /// compositor has to draw on one of NVIDIA's cards.  Only looks; the same
    /// as [`Self::find`] up to where that takes the display.
    pub fn keeps(geometry: &DisplayGeometry) -> bool {
        let Some(edid) = geometry.edid.filter(|_| Self::is_allowed()) else { return false };
        let Ok(interface) = Interface::load() else { return false };
        let listed = || {
            let displays = interface.displays(edid.vendor)?.into_iter();
            displays.map(|id| Ok((id, interface.modes(id)?))).collect::<Result<Vec<_>, Failed>>()
        };
        let size = [geometry.window.width, geometry.window.height];
        listed().is_ok_and(|displays| matches!(choose(&displays, size, f64::from(geometry.mode_hz())), Found::One(..)))
    }

    fn find(gpu: &Gpu, headset: &str, geometry: &DisplayGeometry, load: fn() -> Result<Interface, Missing>) -> Result<Option<Self>, Refused> {
        // Without its identification nobody could tell whose it is.  What
        // the driver says about the desktop doesn't count: SteamVR's driver
        // for the Vive says "on the desktop" also in direct mode.  NVIDIA's
        // driver lists only displays that are in direct mode now.
        let Some(edid) = geometry.edid else { return Ok(None) };
        let interface = match load() {
            Ok(interface) => interface,
            Err(missing) => {
                tracing::debug!("no direct mode: {missing}");
                return Ok(None);
            }
        };
        let size = [geometry.window.width, geometry.window.height];
        let hz = f64::from(geometry.mode_hz());
        let listed = || {
            let displays = interface.displays(edid.vendor)?.into_iter();
            displays.map(|id| Ok((id, interface.modes(id)?))).collect::<Result<Vec<_>, Failed>>()
        };
        let silent = |e: Failed| Refused::for_now(format!("NVIDIA's driver doesn't say whether it keeps the display of the {headset}: {e}"));
        let displays = listed().map_err(silent)?;
        let (display, mode) = match choose(&displays, size, hz) {
            Found::Nothing => return Ok(None),
            Found::One(display, mode) => (display, mode),
            Found::WrongSize => {
                tracing::debug!(?displays, "modes of the displays in direct mode");
                return Err(Refused::no_mode(headset, size));
            }
            Found::Several(count) => {
                return Err(Refused::for_now(format!(
                    "{count} displays could be the one of the {headset}, and OpenVRX can't tell which. Unplug the other headset."
                )))
            }
        };
        let fits = |mode: &&Mode| [mode.width, mode.height] == size && mode.is_rgba8();
        let rates = distinct_rates(displays.iter().filter(|(id, _)| *id == display).flat_map(|(_, modes)| modes.iter().filter(fits).map(Mode::hz)));
        // A panel that expects the picture compressed stays dark without it.
        let mode = geometry.dsc.map_or(mode, |dsc| mode.compressed(dsc));

        let request = SwapchainRequest { images: DRAWN, ..SwapchainRequest::new(size[0], size[1], 1, DXGI_FORMAT_R8G8B8A8_UNORM_SRGB.0 as u32) };
        let images = gpu.create_shared_images(&request).map_err(|e| Refused::for_now(format!("no image for the display: {}", e.message)))?;
        let viewed = |image: SharedTexture| {
            let view = target_view(gpu, &image.texture, DXGI_FORMAT_R8G8B8A8_UNORM_SRGB, 1)?;
            Ok::<_, Refused>((image, view))
        };
        let drawn = images.into_iter().map(viewed).collect::<Result<Vec<_>, _>>()?;
        let fence = gpu.create_shared_fence()?;
        let counter = Arc::new(Counter {
            queue: Mutex::default(),
            parcels: Mutex::default(),
            way: Longest::default(),
            stop: AtomicBool::new(false),
            alarm: Alarm::new()?,
        });
        // SAFETY: the handles are those of `drawn` and `fence`, which are here.
        let copy = |number: u64| unsafe { BorrowedHandle::borrow_raw(handle(number).0) }.try_clone_to_owned();
        let cant_share = |e: std::io::Error| Refused::for_now(format!("Windows shares no images between two parts of OpenVRX: {e}"));
        let order = Order {
            headset: headset.to_owned(),
            interface,
            maker: edid.vendor,
            display,
            mode,
            adapter: gpu.luid,
            drawn: drawn.iter().map(|(image, _)| copy(image.handle())).collect::<std::io::Result<_>>().map_err(cant_share)?,
            fence: copy(fence.handle()).map_err(cant_share)?,
        };
        let (tell, gone) = channel();
        let (begin, begun) = channel();
        let shared = counter.clone();
        // Made before the thread starts, so that it ends on every way out.
        let thread = Thread { counter, gone };
        std::thread::Builder::new()
            .name("headset-panel".into())
            .spawn(move || {
                // Where nobody listens any more, the output has been closed.
                let mut panel = match Panel::open(order) {
                    Ok((panel, hz)) => {
                        let _ = begin.send(Ok(hz));
                        panel
                    }
                    Err(refused) => {
                        let _ = begin.send(Err(refused));
                        return;
                    }
                };
                if let Err(refused) = panel.run(&shared) {
                    let _ = tell.send(refused);
                }
                // `tell` closes after the panel is given back.
                drop(panel);
                drop(tell);
            })
            .map_err(|e| Refused::for_now(format!("no thread can be started: {e}")))?;
        let hz = begun.recv_timeout(PATIENCE).map_err(|error| {
            Refused::for_now(match error {
                RecvTimeoutError::Timeout => format!("NVIDIA's driver doesn't switch on the display of the {headset}."),
                RecvTimeoutError::Disconnected => format!("OpenVRX couldn't switch on the display of the {headset}."),
            })
        })??;
        tracing::info!(headset, hz, ?size, dsc = ?geometry.dsc, "drawing on the headset's own panel through NVIDIA's direct mode");
        Ok(Some(Self {
            headset: headset.to_owned(),
            size,
            hz,
            rates,
            thread,
            drawn,
            next: 0,
            has_drawn: false,
            number: 0,
            started_ns: shared_now_ns(),
            fence,
            gpu: gpu.clone(),
        }))
    }
}

impl Output for NvidiaDirect {
    fn name(&self) -> String {
        format!("Panel of the {} (NVIDIA direct mode)", self.headset)
    }

    fn refresh_ns(&self) -> Option<u64> {
        Some((1e9 / self.hz) as u64)
    }

    fn rates(&self) -> Vec<f32> {
        self.rates.clone()
    }

    fn deepest(&self) -> u32 {
        DEEPEST
    }

    fn rank(&self) -> Rank {
        Rank::Realtime
    }

    fn draw(&mut self, painter: &Painter, canvas: &Canvas, moment: &Moment) -> Result<(), Refused> {
        // Without room for it, its image may still be copied from.
        self.has_drawn = locked(&self.thread.counter.queue).has_room(moment.under_way, moment.vsync.time_ns);
        if self.has_drawn {
            painter.show(canvas, &self.drawn[self.next].1, self.size)?;
        }
        Ok(())
    }

    fn present(&mut self, moment: &Moment) -> Result<Shown, Refused> {
        match self.thread.gone.try_recv() {
            Ok(refused) => return Err(refused),
            Err(TryRecvError::Empty) => {}
            Err(TryRecvError::Disconnected) => {
                return Err(Refused::for_now(format!("The display of the {} has gone.", self.headset)));
            }
        }
        {
            let queue = locked(&self.thread.counter.queue);
            if shared_now_ns().saturating_sub(queue.last_ns().max(self.started_ns)) > SILENCE_NS {
                return Err(Refused::for_now(format!("The display of the {} doesn't refresh any more.", self.headset)));
            }
        }
        if !std::mem::take(&mut self.has_drawn) {
            return Ok(Shown::Busy);
        }
        self.number += 1;
        // SAFETY: plain COM calls on the thread that draws.
        unsafe {
            self.gpu.context.Signal(&self.fence.fence, self.number)?;
            self.gpu.context.Flush();
        }
        locked(&self.thread.counter.queue).hand_over(self.number, moment.vsync.time_ns);
        locked(&self.thread.counter.parcels).push_back(Parcel { number: self.number, image: self.next, handed_ns: shared_now_ns() });
        self.thread.counter.alarm.ring()?;
        self.next = (self.next + 1) % self.drawn.len();
        Ok(Shown::Yes)
    }

    fn feedback(&mut self, _: u64) -> Option<Feedback> {
        let way_ns = self.thread.counter.way.take();
        locked(&self.thread.counter.queue).feedback(way_ns)
    }
}

#[cfg(test)]
mod tests;
