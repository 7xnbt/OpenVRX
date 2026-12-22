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
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use openvrx_core::display::{DisplayGeometry, EdidId};
use openvrx_core::time::shared_now_ns;
use windows::core::{IInspectable, Interface, HSTRING};
use windows::Devices::Display::Core::*;
use windows::Devices::Display::{DisplayMonitorDescriptorKind, DisplayMonitorUsageKind};
use windows::Foundation::Collections::IIterable;
use windows::Graphics::DirectX::Direct3D11::Direct3DMultisampleDescription;
use windows::Graphics::DirectX::{DirectXColorSpace, DirectXPixelFormat};
use windows::Win32::Foundation::{CloseHandle, E_NOINTERFACE, GENERIC_ALL, HANDLE};
use windows::Win32::Graphics::Direct3D11::{ID3D11Device1, ID3D11RenderTargetView, ID3D11Texture2D, D3D11_BIND_RENDER_TARGET, D3D11_TEXTURE2D_DESC};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_R8G8B8A8_UNORM_SRGB, DXGI_SAMPLE_DESC};
use windows::Win32::System::WinRT::Display::IDisplayDeviceInterop;

use super::{Feedback, Moment, Output, Refused, Shown};
use crate::gpu::{handle, Gpu, SharedFence};
use crate::renderer::paint::tools::target_view;
use crate::renderer::paint::{Canvas, Painter};

/// Images of the display: one is on it, one waits for the next refresh, and
/// one is drawn to.
const IMAGES: usize = 3;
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

/// Which of the displays is the headset's: the one with its identification,
/// else the only one that has its size or doesn't tell.
fn choose(panels: &[(Option<EdidId>, Option<[u32; 2]>)], geometry: &DisplayGeometry) -> Option<usize> {
    let wanted = [geometry.window.width, geometry.window.height];
    let fits = |size: &Option<[u32; 2]>| size.is_none_or(|s| s == wanted || s == [wanted[1], wanted[0]]);
    let only = |test: &dyn Fn(&Option<EdidId>) -> bool| {
        let mut like_it = panels.iter().enumerate().filter(|(_, (edid, size))| fits(size) && test(edid));
        like_it.next().map(|(i, _)| i).filter(|_| like_it.next().is_none())
    };
    only(&|edid| edid.is_some() && *edid == geometry.edid).or_else(|| only(&|_| true))
}

/// A way to run the panel.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Mode {
    size: [u32; 2],
    hz: f64,
    /// Every line at every refresh, one picture for both eyes, no scaling.
    plain: bool,
}

/// The mode with the panel's size whose rate is nearest to the wanted one.
fn best(modes: &[Mode], size: [u32; 2], hz: f64) -> Option<usize> {
    let fitting = modes.iter().enumerate().filter(|(_, m)| m.plain && m.size == size && m.hz > 1.0);
    fitting.min_by(|(_, a), (_, b)| (a.hz - hz).abs().total_cmp(&(b.hz - hz).abs())).map(|(i, _)| i)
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

/// What is known about the refreshes and the pictures that wait for one.
#[derive(Default)]
pub(super) struct Queue {
    refreshes: u64,
    last_ns: u64,
    reported: u64,
    /// The picture that waits: its number and the refresh it is meant for.
    waiting: VecDeque<(u64, u64)>,
    late: bool,
}

impl Queue {
    /// The display starts over.  `finished` is the last picture the graphics
    /// card has completed.
    pub(super) fn refresh(&mut self, now_ns: u64, finished: u64) {
        let period = now_ns.saturating_sub(self.last_ns);
        self.refreshes += 1;
        self.last_ns = now_ns;
        match self.waiting.front() {
            Some((number, _)) if *number <= finished => {
                self.waiting.pop_front();
            }
            // Not ready at the refresh it was drawn for.
            Some((_, planned_ns)) if *planned_ns < now_ns + period.min(50_000_000) / 2 => self.late = true,
            _ => {}
        }
    }

    /// The last refresh, 0 before the first one.
    pub(super) fn last_ns(&self) -> u64 {
        self.last_ns
    }

    pub(super) fn has_room(&self) -> bool {
        self.waiting.is_empty()
    }

    pub(super) fn hand_over(&mut self, number: u64, planned_ns: u64) {
        self.waiting.push_back((number, planned_ns));
    }

    pub(super) fn feedback(&mut self) -> Option<Feedback> {
        if self.refreshes == self.reported {
            return None;
        }
        self.reported = self.refreshes;
        Some(Feedback { vsync_ns: Some(self.last_ns), late: std::mem::take(&mut self.late), behind: 0 })
    }
}

/// The thread that waits for the panel's refreshes.
struct Watch {
    queue: Arc<Mutex<Queue>>,
    stop: Arc<AtomicBool>,
    /// Says why, when the display has gone; closed when the thread ends.
    gone: Receiver<windows::core::Error>,
}

impl Watch {
    fn start(device: DisplayDevice, source: DisplaySource, fence: &SharedFence) -> std::io::Result<Self> {
        let queue = Arc::new(Mutex::new(Queue::default()));
        let stop = Arc::new(AtomicBool::new(false));
        let (tell, gone) = channel();
        let (shared, stopped, fence) = (queue.clone(), stop.clone(), fence.fence.clone());
        std::thread::Builder::new().name("headset-refreshes".into()).spawn(move || {
            while !stopped.load(Ordering::Relaxed) {
                if let Err(error) = device.WaitForVBlank(&source) {
                    // Nobody listens any more once the output is closed.
                    let _ = tell.send(error);
                    return;
                }
                let now_ns = shared_now_ns();
                // SAFETY: plain COM call; fences may be asked by any thread.
                let finished = unsafe { fence.GetCompletedValue() };
                shared.lock().unwrap_or_else(PoisonError::into_inner).refresh(now_ns, finished);
            }
        })?;
        Ok(Self { queue, stop, gone })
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
    // In the order in which things have to go.
    watch: Watch,
    images: Vec<Image>,
    /// The picture is drawn here first: images of a display can't be drawn
    /// to with the right brightness curve.
    drawn: ID3D11Texture2D,
    view: ID3D11RenderTargetView,
    next: usize,
    number: u64,
    started_ns: u64,
    tasks: DisplayTaskPool,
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
        path.SetSourcePixelFormat(DirectXPixelFormat::R8G8B8A8UIntNormalized)?;
        let offered: Vec<DisplayModeInfo> = path.FindModes(DisplayModeQueryOptions::None)?.into_iter().collect();
        let modes = offered.iter().map(read_mode).collect::<windows::core::Result<Vec<_>>>()?;
        let wanted = [geometry.window.width, geometry.window.height];
        let Some(chosen) = best(&modes, wanted, f64::from(geometry.refresh_hz)) else {
            tracing::debug!(?modes, "modes of the headset's display");
            return Err(Refused::no_mode(headset, wanted));
        };
        let (mode, hz) = (&offered[chosen], modes[chosen].hz);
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
            DirectXPixelFormat::R8G8B8A8UIntNormalized,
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
        let desc = D3D11_TEXTURE2D_DESC {
            Width: wanted[0],
            Height: wanted[1],
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_R8G8B8A8_UNORM_SRGB,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            BindFlags: D3D11_BIND_RENDER_TARGET.0 as u32,
            ..Default::default()
        };
        let mut drawn = None;
        // SAFETY: plain COM call that fills in `drawn`.
        unsafe { gpu.device.CreateTexture2D(&desc, None, Some(&mut drawn))? };
        let drawn = drawn.ok_or_else(|| Refused::for_now("the graphics driver made no image"))?;
        let view = target_view(gpu, &drawn, DXGI_FORMAT_R8G8B8A8_UNORM_SRGB, 1)?;

        let fence = gpu.create_shared_fence()?;
        // SAFETY: the handle belongs to `fence` and stays open; the call
        // returns a reference that is ours.
        let ready: DisplayFence = unsafe {
            let opened = interop.OpenSharedHandle(HANDLE(handle(fence.handle()).0), IInspectable::IID)?;
            IInspectable::from_raw(opened).cast()?
        };
        let tasks = device.CreateTaskPool()?;
        let watch = Watch::start(device, source, &fence).map_err(|e| Refused::for_now(format!("no thread can be started: {e}")))?;
        tracing::info!(headset, hz, size = ?wanted, "drawing on the headset's own panel");
        Ok(Self {
            headset: headset.to_owned(),
            size: wanted,
            hz,
            watch,
            images,
            drawn,
            view,
            next: 0,
            number: 0,
            started_ns: shared_now_ns(),
            tasks,
            ready,
            fence,
            gpu: gpu.clone(),
            _held: held,
        })
    }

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

impl Output for Reserved {
    fn name(&self) -> String {
        format!("Panel of the {}", self.headset)
    }

    fn refresh_ns(&self) -> Option<u64> {
        Some((1e9 / self.hz) as u64)
    }

    fn draw(&mut self, painter: &Painter, canvas: &Canvas, _: &Moment) -> Result<(), Refused> {
        painter.show(canvas, &self.view, self.size)?;
        // SAFETY: both are images of the same size and the same kind of
        // pixels, and this is the thread that draws.
        unsafe { self.gpu.context.CopyResource(&self.images[self.next].texture, &self.drawn) };
        Ok(())
    }

    fn present(&mut self, moment: &Moment) -> Result<Shown, Refused> {
        if let Ok(error) = self.watch.gone.try_recv() {
            return Err(Refused::for_now(format!("The display of the {} has gone: {error}", self.headset)));
        }
        {
            let queue = self.watch.queue.lock().unwrap_or_else(PoisonError::into_inner);
            if shared_now_ns().saturating_sub(queue.last_ns.max(self.started_ns)) > SILENCE_NS {
                return Err(Refused::for_now(format!("The display of the {} doesn't refresh any more.", self.headset)));
            }
            if !queue.has_room() {
                return Ok(Shown::Busy);
            }
        }
        self.number += 1;
        // SAFETY: plain COM calls on the thread that draws.
        unsafe {
            self.gpu.context.Signal(&self.fence.fence, self.number)?;
            self.gpu.context.Flush();
        }
        let task = self.tasks.CreateTask()?;
        task.SetScanout(&self.images[self.next].scanout)?;
        task.SetWait(&self.ready, self.number)?;
        self.execute(&task)?;
        self.watch.queue.lock().unwrap_or_else(PoisonError::into_inner).hand_over(self.number, moment.vsync.time_ns);
        self.next = (self.next + 1) % self.images.len();
        Ok(Shown::Yes)
    }

    fn feedback(&mut self, _: u64) -> Option<Feedback> {
        self.watch.queue.lock().unwrap_or_else(PoisonError::into_inner).feedback()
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
        assert_eq!(choose(&[(Some(ITS_OWN), Some([1920, 1080]))], &geometry), None);
    }

    #[test]
    fn the_mode_fits_the_panel_and_the_wanted_rate() {
        let mode = |size, hz, plain| Mode { size, hz, plain };
        let modes = [mode([2880, 1440], 89.95, true), mode([2880, 1440], 60.0, true), mode([1440, 1440], 90.0, true), mode([2880, 1440], 90.0, false)];
        assert_eq!(best(&modes, [2880, 1440], 90.0), Some(0));
        assert_eq!(best(&modes, [2880, 1440], 60.0), Some(1));
        assert_eq!(best(&modes, [2160, 1200], 90.0), None);
        assert_eq!(best(&modes[3..], [2880, 1440], 90.0), None);
    }

    #[test]
    fn the_identification_is_read() {
        let mut edid = [0; 128];
        edid[8..12].copy_from_slice(&[0x22, 0xD2, 0x01, 0xAA]);
        let id = identification(&edid).expect("there is one");
        assert_eq!((id, id.vendor), (EdidId { vendor: 0xD222, product: 0xAA01 }, 0xD222));
        assert_eq!(identification(&edid[..9]), None);
    }

    #[test]
    fn one_picture_waits_at_most_and_late_ones_are_noticed() {
        const MS: u64 = 1_000_000;
        let mut queue = Queue::default();
        assert!(queue.has_room() && queue.feedback().is_none());
        queue.refresh(100 * MS, 0);
        queue.hand_over(1, 110 * MS);
        assert!(!queue.has_room());
        // Finished in time.
        queue.refresh(110 * MS, 1);
        assert!(queue.has_room());
        assert_eq!(queue.feedback(), Some(Feedback { vsync_ns: Some(110 * MS), late: false, behind: 0 }));
        assert_eq!(queue.feedback(), None);
        // Meant for the next but one, so the next may pass without it.
        queue.hand_over(2, 130 * MS);
        queue.refresh(120 * MS, 1);
        assert_eq!(queue.feedback().map(|f| f.late), Some(false));
        // The card is too slow.
        queue.refresh(130 * MS, 1);
        assert_eq!(queue.feedback().map(|f| f.late), Some(true));
        assert!(!queue.has_room());
        queue.refresh(140 * MS, 2);
        assert_eq!((queue.has_room(), queue.feedback().map(|f| f.late)), (true, Some(false)));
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
