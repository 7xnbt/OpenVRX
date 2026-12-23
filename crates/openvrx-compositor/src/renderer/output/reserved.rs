//! On a panel that Windows keeps for headsets.
//!
//! Windows knows some headsets by their identification and never makes them
//! part of the desktop.  Programs take such a display for themselves with
//! `Windows.Devices.Display.Core`: they choose the mode, make the images and
//! put them on the display one by one.  Nothing here touches a display of the
//! desktop; Windows wouldn't allow it.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use openvrx_core::display::{DisplayGeometry, EdidId};
use openvrx_core::time::shared_now_ns;
use windows::core::{IInspectable, Interface, HSTRING};
use windows::Devices::Display::Core::*;
use windows::Devices::Display::{DisplayMonitorDescriptorKind, DisplayMonitorUsageKind};
use windows::Foundation::Collections::IIterable;
use windows::Graphics::DirectX::Direct3D11::Direct3DMultisampleDescription;
use windows::Graphics::DirectX::DirectXColorSpace;
use windows::Win32::Foundation::{CloseHandle, E_NOINTERFACE, GENERIC_ALL, HANDLE};
use windows::Win32::Graphics::Direct3D11::{
    ID3D11Device1, ID3D11RenderTargetView, ID3D11Texture2D, D3D11_BIND_RENDER_TARGET, D3D11_TEXTURE2D_DESC,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC;
use windows::Win32::System::WinRT::Display::IDisplayDeviceInterop;

use super::queue::{Queue, Stopwatch};
use super::scanout::{self, Mode, Pixels};
use super::{distinct_rates, Feedback, Moment, Output, Refused, Shown};
use crate::gpu::{handle, Gpu, Rank, SharedFence};
use crate::renderer::paint::tools::target_view;
use crate::renderer::paint::{Canvas, Painter};
use crate::renderer::wait::Precedence;

/// Images of the display: one is on it, one waits for the next refresh, and
/// one is drawn to.
const IMAGES: usize = 3;
/// Pictures that can be on their way at the same time: all images but the one
/// on the display.
const DEEPEST: u32 = IMAGES as u32 - 1;
/// Without a refresh for this long, the panel is off or gone.
pub(super) const SILENCE_NS: u64 = 1_000_000_000;

/// A display that Windows keeps for headsets.
struct Panel {
    target: DisplayTarget,
    edid: Option<EdidId>,
    size: Option<[u32; 2]>,
    /// The graphics card its cable is in.
    adapter: u64,
}

fn identification(edid: &[u8]) -> Option<EdidId> {
    let id = |at: usize| Some(u16::from_le_bytes([*edid.get(at)?, *edid.get(at + 1)?]));
    Some(EdidId { vendor: id(8)?, product: id(10)? })
}

fn luid(adapter: &DisplayAdapter) -> windows::core::Result<u64> {
    let id = adapter.Id()?;
    Ok(u64::from(id.HighPart as u32) << 32 | u64::from(id.LowPart))
}

/// Every connected display that isn't for the desktop.
fn panels(manager: &DisplayManager) -> windows::core::Result<Vec<Panel>> {
    let mut found = Vec::new();
    for target in manager.GetCurrentTargets()? {
        // One that is unplugged right now fails these calls; the others
        // are still of interest.
        if !target.IsConnected().unwrap_or(false) || target.UsageKind().is_ok_and(|kind| kind == DisplayMonitorUsageKind::Standard) {
            continue;
        }
        let Ok(adapter) = target.Adapter().and_then(|a| luid(&a)) else { continue };
        let monitor = target.TryGetMonitor().ok();
        let edid = monitor.as_ref().and_then(|m| m.GetDescriptor(DisplayMonitorDescriptorKind::Edid).ok());
        let size = monitor.as_ref().and_then(|m| m.NativeResolutionInRawPixels().ok());
        found.push(Panel {
            target,
            edid: edid.and_then(|bytes| identification(&bytes)),
            size: size.map(|s| [s.Width.max(0) as u32, s.Height.max(0) as u32]),
            adapter,
        });
    }
    Ok(found)
}

/// Which of the displays is the headset's: the only one with its
/// identification, else the only one that has its size or doesn't tell.
///
/// The size of a display is the one it prefers.  A headset can prefer another
/// one than its driver asks for, so it only counts between displays that the
/// identification doesn't tell apart; [`scanout::best`] looks for the mode.
fn choose(panels: &[(Option<EdidId>, Option<[u32; 2]>)], geometry: &DisplayGeometry) -> Option<usize> {
    let wanted = [geometry.window.width, geometry.window.height];
    let fits = |size: &Option<[u32; 2]>| size.is_none_or(|s| s == wanted || s == [wanted[1], wanted[0]]);
    type Panel = (Option<EdidId>, Option<[u32; 2]>);
    let only = |test: &dyn Fn(&Panel) -> bool| {
        let mut like_it = panels.iter().enumerate().filter(|(_, panel)| test(panel));
        like_it.next().map(|(i, _)| i).filter(|_| like_it.next().is_none())
    };
    let its_own = |(edid, _): &Panel| edid.is_some() && *edid == geometry.edid;
    only(&its_own).or_else(|| only(&|panel| its_own(panel) && fits(&panel.1))).or_else(|| only(&|panel| fits(&panel.1)))
}

fn read_mode(mode: &DisplayModeInfo) -> windows::core::Result<Mode> {
    let (source, target) = (mode.SourceResolution()?, mode.TargetResolution()?);
    let rate = mode.PresentationRate()?;
    let hz = f64::from(rate.VerticalSyncRate.Numerator) / f64::from(rate.VerticalSyncRate.Denominator.max(1));
    Ok(Mode {
        size: [target.Width.max(0) as u32, target.Height.max(0) as u32],
        hz,
        plain: source == target && !mode.IsInterlaced()? && !mode.IsStereo()? && rate.VerticalSyncsPerPresentation == 1,
    })
}

/// What the frame loop and the thread that waits for the refreshes share.
#[derive(Default)]
struct Traffic {
    queue: Queue,
    /// Pictures that go to the display once the one before is on it, which
    /// they would replace otherwise, and the next refresh is theirs: the number,
    /// and what shows them.
    held: VecDeque<(u64, DisplayTask)>,
    /// The last picture that was given to the display.
    given: u64,
}

/// Gives the display its tasks.
#[derive(Clone)]
struct Giver {
    headset: String,
    tasks: DisplayTaskPool,
}

impl Giver {
    /// Give the display its task.  Windows 10 doesn't say what became of it.
    fn execute(&self, task: &DisplayTask) -> Result<(), Refused> {
        let result = match self.tasks.TryExecuteTask(task) {
            Err(error) if error.code() == E_NOINTERFACE => return Ok(self.tasks.ExecuteTask(task)?),
            result => result?,
        };
        let (present, source) = (result.PresentStatus()?, result.SourceStatus()?);
        if present == DisplayPresentStatus::Success {
            return Ok(());
        }
        Err(Refused::for_now(match source {
            DisplaySourceStatus::PoweredOff => format!("The display of the {} is off.", self.headset),
            DisplaySourceStatus::OwnedByAnotherDevice => format!("Another program has taken the display of the {}.", self.headset),
            _ => format!("The display of the {} took no picture (results {} and {}).", self.headset, present.0, source.0),
        }))
    }
}

/// The thread that waits for the panel's refreshes.
struct Watch {
    traffic: Arc<Mutex<Traffic>>,
    stop: Arc<AtomicBool>,
    /// Says why, when the display has gone; closed when the thread ends.
    gone: Receiver<Refused>,
}

fn locked(traffic: &Mutex<Traffic>) -> MutexGuard<'_, Traffic> {
    traffic.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Watch {
    fn start(device: DisplayDevice, source: DisplaySource, fence: &SharedFence, giver: Giver) -> std::io::Result<Self> {
        let traffic = Arc::new(Mutex::new(Traffic::default()));
        let stop = Arc::new(AtomicBool::new(false));
        let (tell, gone) = channel();
        let (shared, stopped, fence) = (traffic.clone(), stop.clone(), fence.fence.clone());
        std::thread::Builder::new().name("headset-refreshes".into()).spawn(move || {
            let _precedence = Precedence::take();
            // Nobody listens any more once the output is closed.
            while !stopped.load(Ordering::Relaxed) {
                if let Err(error) = device.WaitForVBlank(&source) {
                    let _ = tell.send(Refused::for_now(format!("The display of the {} has gone: {error}", giver.headset)));
                    return;
                }
                let now_ns = shared_now_ns();
                // SAFETY: plain COM call; fences may be asked by any thread.
                let finished = unsafe { fence.GetCompletedValue() };
                let mut traffic = locked(&shared);
                let landed = finished.min(traffic.given);
                traffic.queue.refresh(now_ns, 1, landed);
                if let Some((number, _)) = traffic.held.front() {
                    if traffic.queue.is_due(*number, now_ns) {
                        let Some((number, task)) = traffic.held.pop_front() else { continue };
                        if let Err(refused) = giver.execute(&task) {
                            let _ = tell.send(refused);
                            return;
                        }
                        traffic.given = number;
                    }
                }
            }
        })?;
        Ok(Self { traffic, stop, gone })
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        // It ends at the next refresh.  A panel that is off has none; the
        // thread holds everything it uses, so it may stay behind.
        while self.gone.recv_timeout(Duration::from_millis(200)).is_ok() {}
    }
}

/// An image the display can show.
struct Image {
    texture: ID3D11Texture2D,
    scanout: DisplayScanout,
}

/// The panel, switched on, with what shows pictures on it.
struct Lit {
    pixels: Pixels,
    hz: f64,
    rates: Vec<f32>,
    device: DisplayDevice,
    source: DisplaySource,
    images: Vec<Image>,
}

/// Holds the display.  Windows gets it back when this is dropped.
struct Held {
    manager: DisplayManager,
    target: DisplayTarget,
}

impl Drop for Held {
    fn drop(&mut self) {
        if let Err(error) = self.manager.ReleaseTarget(&self.target).and_then(|()| self.manager.Close()) {
            tracing::warn!("the headset's display wasn't given back properly: {error}");
        }
    }
}

/// The headset's panel.
pub struct Reserved {
    headset: String,
    size: [u32; 2],
    hz: f64,
    rates: Vec<f32>,
    // In the order in which things have to go.
    watch: Watch,
    images: Vec<Image>,
    /// The picture is drawn here first: images of a display can't be drawn
    /// to with the right brightness curve.
    drawn: ID3D11Texture2D,
    view: ID3D11RenderTargetView,
    next: usize,
    /// The picture that was drawn last is in there.
    has_drawn: bool,
    number: u64,
    started_ns: u64,
    giver: Giver,
    stopwatch: Stopwatch,
    ready: DisplayFence,
    fence: SharedFence,
    gpu: Gpu,
    _held: Held,
}

fn state_problem(status: DisplayStateOperationStatus) -> &'static str {
    match status {
        DisplayStateOperationStatus::TargetOwnershipLost => "another program has taken it",
        DisplayStateOperationStatus::SystemStateChanged => "the displays have just changed",
        DisplayStateOperationStatus::TooManyPathsForAdapter => "the graphics card can't run any more displays",
        DisplayStateOperationStatus::ModesNotSupported => "the graphics card can't run it in this mode",
        DisplayStateOperationStatus::RemoteSessionNotSupported => "it doesn't work over a remote connection",
        DisplayStateOperationStatus::PartialFailure => "a part of it failed",
        _ => "Windows doesn't say why",
    }
}

impl Reserved {
    /// Use the headset's panel if Windows keeps it for headsets.  `Ok(None)`
    /// when there is none like that.
    pub fn open_for(gpu: &Gpu, headset: &str, geometry: &DisplayGeometry) -> Result<Option<Self>, Refused> {
        let manager = DisplayManager::Create(DisplayManagerOptions::None)?;
        let mut panels = panels(&manager)?;
        let known: Vec<_> = panels.iter().map(|p| (p.edid, p.size)).collect();
        let Some(chosen) = choose(&known, geometry) else { return Ok(None) };
        Self::open(gpu, headset, geometry, manager, panels.swap_remove(chosen)).map(Some)
    }

    /// The graphics card of the headset's panel, if Windows keeps it for
    /// headsets.  Only looks.
    pub fn adapter_of(geometry: &DisplayGeometry) -> Result<Option<u64>, Refused> {
        let manager = DisplayManager::Create(DisplayManagerOptions::None)?;
        let panels = panels(&manager);
        if let Err(error) = manager.Close() {
            tracing::debug!("Windows' list of displays wasn't closed properly: {error}");
        }
        let panels = panels?;
        let known: Vec<_> = panels.iter().map(|p| (p.edid, p.size)).collect();
        Ok(choose(&known, geometry).map(|chosen| panels[chosen].adapter))
    }

    fn open(gpu: &Gpu, headset: &str, geometry: &DisplayGeometry, manager: DisplayManager, panel: Panel) -> Result<Self, Refused> {
        let target = panel.target;
        if panel.adapter != gpu.luid {
            return Err(Refused::for_now(format!(
                "The {headset} is connected to another graphics card than the one OpenVRX draws with ({}). Plug it into that card.",
                gpu.name
            )));
        }
        match manager.TryAcquireTarget(&target)? {
            DisplayManagerResult::Success => {}
            DisplayManagerResult::TargetAccessDenied => {
                return Err(Refused::for_now(format!(
                    "Windows doesn't let OpenVRX use the display of the {headset}. Another program may have it: close SteamVR and everything else for headsets."
                )))
            }
            DisplayManagerResult::RemoteSessionNotSupported => {
                return Err(Refused::for_now("A headset's display can't be used over a remote connection."))
            }
            other => return Err(Refused::for_now(format!("Windows doesn't hand over the display of the {headset} (result {})", other.0))),
        }
        let held = Held { manager, target };
        let wanted = [geometry.window.width, geometry.window.height];
        let lit = scanout::first_that_runs(|pixels| Self::light_up(gpu, headset, &held, wanted, geometry.mode_hz().into(), pixels))?;
        let Lit { pixels, hz, rates, device, source, images } = lit;
        let desc = D3D11_TEXTURE2D_DESC {
            Width: wanted[0],
            Height: wanted[1],
            MipLevels: 1,
            ArraySize: 1,
            Format: pixels.drawn,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            BindFlags: D3D11_BIND_RENDER_TARGET.0 as u32,
            ..Default::default()
        };
        let mut drawn = None;
        // SAFETY: plain COM call that fills in `drawn`.
        unsafe { gpu.device.CreateTexture2D(&desc, None, Some(&mut drawn))? };
        let drawn = drawn.ok_or_else(|| Refused::for_now("the graphics driver made no image"))?;
        let view = target_view(gpu, &drawn, pixels.drawn, 1)?;

        let fence = gpu.create_shared_fence()?;
        let interop: IDisplayDeviceInterop = device.cast()?;
        // SAFETY: the handle belongs to `fence` and stays open; the call
        // returns a reference that is ours.
        let ready: DisplayFence = unsafe {
            let opened = interop.OpenSharedHandle(HANDLE(handle(fence.handle()).0), IInspectable::IID)?;
            IInspectable::from_raw(opened).cast()?
        };
        let giver = Giver { headset: headset.to_owned(), tasks: device.CreateTaskPool()? };
        let no_thread = |e: std::io::Error| Refused::for_now(format!("no thread can be started: {e}"));
        let stopwatch = Stopwatch::new(fence.fence.clone()).map_err(no_thread)?;
        let watch = Watch::start(device, source, &fence, giver.clone()).map_err(no_thread)?;
        tracing::info!(headset, hz, size = ?wanted, "drawing on the headset's own panel");
        Ok(Self {
            headset: headset.to_owned(),
            size: wanted,
            hz,
            rates,
            watch,
            images,
            drawn,
            view,
            next: 0,
            has_drawn: false,
            number: 0,
            started_ns: shared_now_ns(),
            giver,
            stopwatch,
            ready,
            fence,
            gpu: gpu.clone(),
            _held: held,
        })
    }

    /// Switch the panel on and make its images, with this kind of pixels.
    fn light_up(gpu: &Gpu, headset: &str, held: &Held, wanted: [u32; 2], hz: f64, pixels: Pixels) -> Result<Lit, Refused> {
        let (manager, target) = (&held.manager, &held.target);
        let only: IIterable<DisplayTarget> = vec![Some(target.clone())].try_into()?;
        let asked = manager.TryAcquireTargetsAndCreateEmptyState(&only)?;
        if asked.ErrorCode()? != DisplayManagerResult::Success {
            return Err(Refused::for_now(format!("Windows doesn't hand over the display of the {headset} (result {})", asked.ErrorCode()?.0)));
        }

        // The mode.
        let state = asked.State()?;
        let path = state.ConnectTarget(target)?;
        path.SetScaling(DisplayPathScaling::Identity)?;
        path.SetSourcePixelFormat(pixels.shown)?;
        let offered: Vec<DisplayModeInfo> = path.FindModes(DisplayModeQueryOptions::None)?.into_iter().collect();
        let modes = offered.iter().map(read_mode).collect::<windows::core::Result<Vec<_>>>()?;
        let Some(chosen) = scanout::best(&modes, wanted, hz) else {
            tracing::debug!(?modes, ?pixels, "modes of the headset's display");
            return Err(Refused::no_mode(headset, wanted));
        };
        let (mode, hz) = (&offered[chosen], modes[chosen].hz);
        let rates = distinct_rates(modes.iter().filter(|m| m.plain && m.size == wanted).map(|m| m.hz));
        path.ApplyPropertiesFromMode(mode)?;
        let applied = state.TryApply(DisplayStateApplyOptions::None)?;
        if applied.Status()? != DisplayStateOperationStatus::Success {
            return Err(Refused::for_now(format!("The display of the {headset} can't be switched on: {}.", state_problem(applied.Status()?))));
        }

        // The images.
        let device = manager.CreateDisplayDevice(&target.Adapter()?)?;
        let source = device.CreateScanoutSource(target)?;
        let interop: IDisplayDeviceInterop = device.cast()?;
        let kind = DisplayPrimaryDescription::CreateInstance(
            wanted[0],
            wanted[1],
            pixels.shown,
            DirectXColorSpace::RgbFullG22NoneP709,
            false,
            Direct3DMultisampleDescription { Count: 1, Quality: 0 },
        )?;
        let d3d: ID3D11Device1 = gpu.device.cast()?;
        let mut images = Vec::new();
        for _ in 0..IMAGES {
            let surface = device.CreatePrimary(target, &kind)?;
            // SAFETY: the calls' results are checked, and the handle, which
            // is ours, is closed once the texture exists.
            let texture = unsafe {
                let shared = interop.CreateSharedHandle(&surface, std::ptr::null(), GENERIC_ALL.0, &HSTRING::new())?;
                let opened = d3d.OpenSharedResource1(shared);
                CloseHandle(shared)?;
                opened?
            };
            images.push(Image { texture, scanout: device.CreateSimpleScanout(&source, &surface, 0, 1)? });
        }
        Ok(Lit { pixels, hz, rates, device, source, images })
    }
}

impl Output for Reserved {
    fn name(&self) -> String {
        format!("Panel of the {}", self.headset)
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
        // Without room for it, its image may still be on the display.
        self.has_drawn = locked(&self.watch.traffic).queue.has_room(moment.under_way, moment.vsync.time_ns);
        if !self.has_drawn {
            return Ok(());
        }
        painter.show(canvas, &self.view, self.size)?;
        // SAFETY: both are images of the same size and the same kind of
        // pixels, and this is the thread that draws.
        unsafe { self.gpu.context.CopyResource(&self.images[self.next].texture, &self.drawn) };
        Ok(())
    }

    fn present(&mut self, moment: &Moment) -> Result<Shown, Refused> {
        if let Ok(refused) = self.watch.gone.try_recv() {
            return Err(refused);
        }
        let last_ns = locked(&self.watch.traffic).queue.last_ns();
        if shared_now_ns().saturating_sub(last_ns.max(self.started_ns)) > SILENCE_NS {
            return Err(Refused::for_now(format!("The display of the {} doesn't refresh any more.", self.headset)));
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
        let task = self.giver.tasks.CreateTask()?;
        task.SetScanout(&self.images[self.next].scanout)?;
        task.SetWait(&self.ready, self.number)?;
        {
            let mut traffic = locked(&self.watch.traffic);
            traffic.queue.hand_over(self.number, moment.vsync.time_ns);
            if traffic.queue.is_due(self.number, shared_now_ns()) {
                self.giver.execute(&task)?;
                traffic.given = self.number;
            } else {
                traffic.held.push_back((self.number, task));
            }
        }
        self.stopwatch.start(self.number);
        self.next = (self.next + 1) % self.images.len();
        Ok(Shown::Yes)
    }

    fn feedback(&mut self, _: u64) -> Option<Feedback> {
        let way_ns = self.stopwatch.take();
        locked(&self.watch.traffic).queue.feedback(way_ns)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gpu::AdapterChoice;
    use crate::renderer::output::monitor::tests::panel;

    const ITS_OWN: EdidId = EdidId { vendor: 0x1234, product: 1 };
    const ANOTHER: EdidId = EdidId { vendor: 0x4321, product: 2 };

    #[test]
    fn the_headsets_panel_is_found_among_others() {
        let geometry = panel(0, Some(ITS_OWN), false);
        let size = Some([2160, 1200]);
        assert_eq!(choose(&[], &geometry), None);
        assert_eq!(choose(&[(Some(ANOTHER), size), (Some(ITS_OWN), size)], &geometry), Some(1));
        // Its identification was replaced, but there is only one.
        assert_eq!(choose(&[(Some(ANOTHER), size)], &geometry), Some(0));
        assert_eq!(choose(&[(Some(ANOTHER), Some([1920, 1080])), (None, None)], &geometry), Some(1));
        // Mounted sideways.
        assert_eq!(choose(&[(None, Some([1200, 2160]))], &geometry), Some(0));
        // Two that could be it: nobody knows, so none is taken.
        assert_eq!(choose(&[(Some(ANOTHER), size), (None, size)], &geometry), None);
        // It prefers another size than its driver asks for.
        let prefers = Some([1920, 1080]);
        assert_eq!(choose(&[(Some(ANOTHER), size), (Some(ITS_OWN), prefers)], &geometry), Some(1));
        assert_eq!(choose(&[(Some(ITS_OWN), prefers), (Some(ITS_OWN), size)], &geometry), Some(1));
        assert_eq!(choose(&[(Some(ANOTHER), prefers)], &geometry), None);
    }

    #[test]
    fn the_identification_is_read() {
        let mut edid = [0; 128];
        edid[8..12].copy_from_slice(&[0x22, 0xD2, 0x01, 0xAA]);
        let id = identification(&edid).expect("there is one");
        assert_eq!((id, id.vendor), (EdidId { vendor: 0xD222, product: 0xAA01 }, 0xD222));
        assert_eq!(identification(&edid[..9]), None);
    }

    /// Only looks; takes nothing.
    #[test]
    fn windows_lists_its_displays() {
        let manager = DisplayManager::Create(DisplayManagerOptions::None).expect("this Windows has the interface");
        let found = panels(&manager).expect("it can be asked");
        println!("{} displays are kept for headsets", found.len());
        for panel in &found {
            println!("  {:?}, {:?}", panel.edid, panel.size);
        }
    }

    #[test]
    fn a_panel_that_is_not_there_is_no_error() {
        let gpu = Gpu::new(AdapterChoice::Software, false).expect("Windows has a software device");
        // Nobody makes a panel of this size.
        let mut geometry = panel(0, Some(ITS_OWN), false);
        geometry.window.width = 17;
        geometry.window.height = 23;
        let manager = DisplayManager::Create(DisplayManagerOptions::None).expect("this Windows has the interface");
        // One that doesn't tell its size could be it.
        if panels(&manager).expect("it can be asked").iter().all(|p| p.size.is_some()) {
            assert!(matches!(Reserved::open_for(&gpu, "test headset", &geometry), Ok(None)));
        }
    }
}
