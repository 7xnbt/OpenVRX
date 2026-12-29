//! A compositor without a display, for tests of everything around it.
//!
//! It allocates real shared textures and fences, issues real tickets at a
//! steady rate and takes over submissions by the same rules as the real
//! compositor, but draws nothing.  Tests look at what was submitted with
//! [`HeadlessCompositor::last_frame`] and at the pixels with
//! [`HeadlessCompositor::read_pixel`].

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

use openvrx_config::RuntimeConfig;
use openvrx_core::time::shared_now_ns;
use openvrx_ipc::formats;
use openvrx_ipc::session::{AppErrorCode, AppLimits, OverlayState, Sky, SwapchainRequest};
use openvrx_ipc::shared::{DisplayClock, FrameStats, FrameSubmission, ImageRef, RUNTIME_PRESENTING};
use openvrx_ipc::status::{CompositorStatus, RefreshTiming};
use windows::Win32::Graphics::Direct3D11::{
    ID3D11Texture2D, D3D11_BOX, D3D11_CPU_ACCESS_READ, D3D11_MAPPED_SUBRESOURCE, D3D11_MAP_READ, D3D11_TEXTURE2D_DESC, D3D11_USAGE_STAGING,
};

use crate::api::{
    ApiError, BoundaryShape, CompositorApi, CompositorEvent, CompositorServices, Headset, MirrorTexture, OverlayImage, OverlaySetup, SessionActivity,
    SessionSetup, SwapchainImages,
};
use crate::gpu::{AdapterChoice, FenceState, Gpu, SharedTexture};
use crate::ledger::Ledger;

/// Refresh rate while no headset says otherwise.
const DEFAULT_REFRESH_NS: u64 = 1_000_000_000 / 90;
/// Pretended time from vsync to light.
const VSYNC_TO_PHOTONS_NS: u64 = 11_000_000;
/// The refresh that last read an image, where nothing reads them.
const NEVER: u64 = 0;
/// Size of the mirror textures without a headset.
const DEFAULT_MIRROR_SIZE: [u32; 2] = [640, 640];
/// `DXGI_FORMAT_R8G8B8A8_UNORM_SRGB`.
const MIRROR_FORMAT: u32 = 29;

struct Session {
    ledger: Ledger,
    swapchains: HashMap<u32, Vec<SharedTexture>>,
    last: Option<FrameSubmission>,
    effects: SceneEffects,
}

/// What a program asked for besides its frames.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SceneEffects {
    /// The colour over its picture, and the time it takes to get there.
    pub fade: ([f32; 4], f32),
    /// The surroundings are to be shown instead of its picture, and the time
    /// the change takes.
    pub surroundings: (bool, f32),
    /// Surroundings of its own.
    pub sky: Option<Sky>,
}

/// How the programs get their tickets.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Tickets {
    /// One for every refresh, or as the program's limit says.
    #[default]
    Steady,
    /// Marked as those of a program that loads: their period is a part of a
    /// refresh.  They still come at refreshes.
    Hurried,
    /// None, as from a compositor that is stuck.
    Missing,
}

/// An overlay as the compositor knows it.
#[derive(Debug, Clone, PartialEq)]
pub struct OverlayRecord {
    /// What it was created with.
    pub setup: OverlaySetup,
    /// Its appearance.
    pub state: OverlayState,
    /// Its picture.
    pub image: Option<OverlayImage>,
    /// The one that replaces it when it is drawn.
    pub next_image: Option<OverlayImage>,
}

#[derive(Default)]
struct State {
    sessions: HashMap<u32, Session>,
    overlays: HashMap<u32, OverlayRecord>,
    scene: Option<u32>,
    headset: Option<Headset>,
    boundary: BoundaryShape,
    refresh: u64,
    tickets: Tickets,
    mirrors: [Option<SharedTexture>; 2],
}

struct Shared {
    gpu: Gpu,
    services: CompositorServices,
    state: Mutex<State>,
    stop: AtomicBool,
}

/// The compositor without a display.
pub struct HeadlessCompositor {
    shared: Arc<Shared>,
    thread: Mutex<Option<JoinHandle<()>>>,
}

impl HeadlessCompositor {
    /// Start one on the given adapter.
    pub fn new(services: CompositorServices, adapter: AdapterChoice) -> windows::core::Result<Self> {
        let shared = Arc::new(Shared { gpu: Gpu::new(adapter, false)?, services, state: Mutex::default(), stop: AtomicBool::new(false) });
        let thread = std::thread::Builder::new()
            .name("headless-compositor".into())
            .spawn({
                let shared = Arc::clone(&shared);
                move || shared.run()
            })
            .map_err(|_| windows::core::Error::from(windows::Win32::Foundation::E_OUTOFMEMORY))?;
        Ok(Self { shared, thread: Mutex::new(Some(thread)) })
    }

    /// From the next refresh on, hand out tickets like this.
    pub fn set_tickets(&self, tickets: Tickets) {
        self.shared.state.lock().unwrap().tickets = tickets;
    }

    /// The newest frame taken over from a session.
    pub fn last_frame(&self, session: u32) -> Option<FrameSubmission> {
        self.shared.state.lock().unwrap().sessions.get(&session)?.last
    }

    /// What became of a session's frames.
    pub fn stats(&self, session: u32) -> Option<FrameStats> {
        Some(self.shared.state.lock().unwrap().sessions.get(&session)?.ledger.stats)
    }

    /// What a session asked for besides its frames.
    pub fn effects(&self, session: u32) -> Option<SceneEffects> {
        Some(self.shared.state.lock().unwrap().sessions.get(&session)?.effects.clone())
    }

    /// Whether the mirror textures are in use.
    pub fn has_mirrors(&self) -> [bool; 2] {
        let state = self.shared.state.lock().unwrap();
        [state.mirrors[0].is_some(), state.mirrors[1].is_some()]
    }

    /// The scene application being shown.
    pub fn scene(&self) -> Option<u32> {
        self.shared.state.lock().unwrap().scene
    }

    /// The boundary that was set.
    pub fn boundary(&self) -> BoundaryShape {
        self.shared.state.lock().unwrap().boundary.clone()
    }

    /// Every overlay, by number.
    pub fn overlays(&self) -> Vec<OverlayRecord> {
        let mut overlays: Vec<_> = self.shared.state.lock().unwrap().overlays.values().cloned().collect();
        overlays.sort_by_key(|o| o.setup.id);
        overlays
    }

    /// The bytes of one pixel of a session's image, as stored.
    pub fn read_pixel(&self, session: u32, image: ImageRef, x: u32, y: u32) -> Option<Vec<u8>> {
        let state = self.shared.state.lock().unwrap();
        let textures = state.sessions.get(&session)?.swapchains.get(&image.swapchain)?;
        self.shared.read_pixel(&textures.get(image.image as usize)?.texture, image.slice, x, y)
    }
}

impl Shared {
    /// Copy one pixel to the CPU.  Needs the context, so the caller holds
    /// the state's lock, as the thread does while it works.
    fn read_pixel(&self, texture: &ID3D11Texture2D, slice: u32, x: u32, y: u32) -> Option<Vec<u8>> {
        // SAFETY: plain COM calls; the mapped row is read within the pixel
        // that was copied into it.
        unsafe {
            let mut desc = D3D11_TEXTURE2D_DESC::default();
            texture.GetDesc(&mut desc);
            let bytes = formats::FORMATS.iter().find(|f| f.texture == desc.Format.0 as u32)?.bytes as usize;
            let mips = desc.MipLevels;
            if x >= desc.Width || y >= desc.Height || slice >= desc.ArraySize {
                return None;
            }
            desc.Width = 1;
            desc.Height = 1;
            desc.MipLevels = 1;
            desc.ArraySize = 1;
            desc.Usage = D3D11_USAGE_STAGING;
            desc.BindFlags = 0;
            desc.MiscFlags = 0;
            desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ.0 as u32;
            let mut staging = None;
            self.gpu.device.CreateTexture2D(&desc, None, Some(&mut staging)).ok()?;
            let staging = staging?;
            let region = D3D11_BOX { left: x, top: y, front: 0, right: x + 1, bottom: y + 1, back: 1 };
            self.gpu.context.CopySubresourceRegion(&staging, 0, 0, 0, 0, texture, slice * mips, Some(&region));
            let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
            self.gpu.context.Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped)).ok()?;
            let pixel = std::slice::from_raw_parts(mapped.pData.cast::<u8>(), bytes).to_vec();
            self.gpu.context.Unmap(&staging, 0);
            Some(pixel)
        }
    }

    fn run(&self) {
        let start = shared_now_ns();
        let mut index = 0u64;
        let mut vsync = start;
        while !self.stop.load(Ordering::Acquire) {
            let refresh_ns = {
                let state = self.state.lock().unwrap();
                state.headset.as_ref().map_or(DEFAULT_REFRESH_NS, |h| h.display.geometry().frame_interval().as_nanos() as u64)
            };
            vsync += refresh_ns;
            let now = shared_now_ns();
            if vsync > now {
                std::thread::sleep(Duration::from_nanos(vsync - now));
            } else {
                vsync = now;
            }
            index += 1;
            let events = self.refresh(index, vsync, refresh_ns);
            for event in events {
                (self.services.events)(event);
            }
        }
        self.services.runtime.flags.fetch_and(!RUNTIME_PRESENTING, Ordering::AcqRel);
        self.services.runtime.display.store(DisplayClock::default());
    }

    /// One refresh: take over finished frames, then hand out new tickets.
    fn refresh(&self, index: u64, vsync_ns: u64, refresh_ns: u64) -> Vec<CompositorEvent> {
        let mut events = Vec::new();
        let mut guard = self.state.lock().unwrap();
        let state = &mut *guard;
        state.refresh = index;
        let presenting = state.headset.is_some();
        if presenting {
            self.services.runtime.display.store(DisplayClock {
                refresh_ns,
                vsync_ns,
                vsync_index: index,
                vsync_to_photons_ns: VSYNC_TO_PHOTONS_NS,
            });
            self.services.runtime.flags.fetch_or(RUNTIME_PRESENTING, Ordering::AcqRel);
        } else {
            self.services.runtime.flags.fetch_and(!RUNTIME_PRESENTING, Ordering::AcqRel);
        }
        let (scene, tickets) = (state.scene, state.tickets);
        let overlays = &mut state.overlays;
        for (id, session) in &mut state.sessions {
            let ledger = &mut session.ledger;
            if ledger.died() {
                events.push(CompositorEvent::SessionLost { session: *id, reason: "its program ended".into() });
            }
            if ledger.is_lost() {
                continue;
            }
            match ledger.newest_frame(|_| true) {
                Some(submission) => {
                    if session.last.is_none() {
                        events.push(CompositorEvent::FirstFrame { session: *id });
                    }
                    ledger.took_over(submission.number, vsync_ns + VSYNC_TO_PHOTONS_NS, NEVER);
                    session.last = Some(submission);
                }
                None if session.last.is_some() => ledger.repeated(),
                None => {}
            }
            ledger.publish_stats();
            for overlay in overlays.values_mut().filter(|o| o.setup.session == *id) {
                if overlay.next_image.is_some_and(|next| ledger.fence.state(next.fence_value) == FenceState::Reached) {
                    overlay.image = overlay.next_image.take();
                    ledger.updates.took_effect(overlay.setup.id, NEVER);
                }
            }
            // Nothing is drawn, so the older images are free at once.
            ledger.let_go(index);

            if tickets != Tickets::Missing && ledger.ticket_is_due(vsync_ns, refresh_ns) {
                let should_render = ledger.is_seen(presenting, scene);
                let period_ns = if tickets == Tickets::Hurried { refresh_ns / 4 } else { ledger.period_ns(refresh_ns) };
                ledger.put_ticket(false, vsync_ns, period_ns, vsync_ns + refresh_ns + VSYNC_TO_PHOTONS_NS, should_render);
            }
        }
        events
    }
}

impl CompositorApi for HeadlessCompositor {
    fn adapter_luid(&self) -> Option<u64> {
        Some(self.shared.gpu.luid)
    }

    fn status(&self) -> CompositorStatus {
        let state = self.shared.state.lock().unwrap();
        let geometry = state.headset.as_ref().map(|h| h.display.geometry());
        CompositorStatus {
            presenting: geometry.is_some(),
            output: "nowhere (test)".into(),
            adapter: self.shared.gpu.name.clone(),
            refresh_hz: geometry.as_ref().map_or(0.0, |g| g.refresh_hz),
            render_size: geometry.as_ref().map_or([0; 2], |g| g.recommended_size),
            problem: geometry.is_none().then(|| "no headset is connected".to_owned()),
        }
    }

    fn configure(&self, _config: &RuntimeConfig) {}

    fn set_headset(&self, headset: Option<Headset>) {
        self.shared.state.lock().unwrap().headset = headset;
        (self.shared.services.events)(CompositorEvent::StatusChanged);
    }

    fn set_boundary(&self, boundary: BoundaryShape) {
        self.shared.state.lock().unwrap().boundary = boundary;
    }

    fn open_session(&self, setup: SessionSetup) -> Result<u64, ApiError> {
        let fence = self.shared.gpu.create_shared_fence().map_err(|e| ApiError::new(AppErrorCode::Internal, format!("cannot create a fence: {e}")))?;
        let handle = fence.handle();
        let session = Session { ledger: Ledger::new(setup, fence), swapchains: HashMap::new(), last: None, effects: SceneEffects::default() };
        self.shared.state.lock().unwrap().sessions.insert(session.ledger.setup.id, session);
        Ok(handle)
    }

    fn close_session(&self, session: u32) {
        let mut state = self.shared.state.lock().unwrap();
        state.sessions.remove(&session);
        state.overlays.retain(|_, o| o.setup.session != session);
        if state.scene == Some(session) {
            state.scene = None;
        }
    }

    fn set_limits(&self, session: u32, limits: AppLimits) {
        if let Some(session) = self.shared.state.lock().unwrap().sessions.get_mut(&session) {
            session.ledger.limits = limits;
        }
    }

    fn show_scene(&self, session: Option<u32>) {
        self.shared.state.lock().unwrap().scene = session;
    }

    fn set_fade(&self, session: u32, color: [f32; 4], seconds: f32) {
        if let Some(session) = self.shared.state.lock().unwrap().sessions.get_mut(&session) {
            session.effects.fade = (color, seconds);
        }
    }

    fn show_surroundings(&self, session: u32, visible: bool, seconds: f32) {
        if let Some(session) = self.shared.state.lock().unwrap().sessions.get_mut(&session) {
            session.effects.surroundings = (visible, seconds);
        }
    }

    fn set_sky(&self, session: u32, sky: Option<Sky>) -> Result<(), ApiError> {
        let mut state = self.shared.state.lock().unwrap();
        let session = state.sessions.get_mut(&session).ok_or_else(|| ApiError::new(AppErrorCode::NoSession, "the session is closed"))?;
        for image in sky.iter().flat_map(|s| &s.images) {
            let known = session.swapchains.get(&image.swapchain).is_some_and(|images| (image.image as usize) < images.len());
            if !known {
                return Err(ApiError::new(AppErrorCode::NotFound, format!("swapchain {} has no image {}", image.swapchain, image.image)));
            }
        }
        session.effects.sky = sky;
        Ok(())
    }

    fn open_mirror(&self, eye: u32) -> Result<MirrorTexture, ApiError> {
        let mut state = self.shared.state.lock().unwrap();
        let size = state.headset.as_ref().map_or(DEFAULT_MIRROR_SIZE, |h| h.display.geometry().recommended_size);
        let slot = state.mirrors.get_mut(eye as usize).ok_or_else(|| ApiError::new(AppErrorCode::Invalid, format!("there is no eye {eye}")))?;
        if slot.is_none() {
            let request = SwapchainRequest { images: 1, ..SwapchainRequest::new(size[0], size[1], 1, MIRROR_FORMAT) };
            *slot = self.shared.gpu.create_shared_images(&request)?.pop();
        }
        let texture = slot.as_ref().ok_or_else(|| ApiError::new(AppErrorCode::Internal, "no texture was made"))?;
        let texture_format = formats::find(MIRROR_FORMAT).map_or(MIRROR_FORMAT, |f| f.texture);
        Ok(MirrorTexture { handle: texture.handle(), texture_format, size })
    }

    fn close_mirrors(&self) {
        self.shared.state.lock().unwrap().mirrors = [None, None];
    }

    fn create_swapchain(&self, session: u32, swapchain: u32, request: &SwapchainRequest) -> Result<SwapchainImages, ApiError> {
        let images = self.shared.gpu.create_shared_images(request)?;
        let mut state = self.shared.state.lock().unwrap();
        let session = state.sessions.get_mut(&session).ok_or_else(|| ApiError::new(AppErrorCode::NoSession, "the session is closed"))?;
        let result = SwapchainImages {
            handles: images.iter().map(SharedTexture::handle).collect(),
            texture_format: formats::find(request.format).map_or(request.format, |f| f.texture),
        };
        session.swapchains.insert(swapchain, images);
        Ok(result)
    }

    fn destroy_swapchain(&self, session: u32, swapchain: u32) {
        if let Some(session) = self.shared.state.lock().unwrap().sessions.get_mut(&session) {
            session.swapchains.remove(&swapchain);
        }
    }

    fn create_overlay(&self, setup: OverlaySetup) {
        let record = OverlayRecord { state: OverlayState::default(), image: None, next_image: None, setup };
        self.shared.state.lock().unwrap().overlays.insert(record.setup.id, record);
    }

    fn set_overlay(&self, overlay: u32, new: OverlayState) {
        if let Some(record) = self.shared.state.lock().unwrap().overlays.get_mut(&overlay) {
            record.state = new;
        }
    }

    fn set_overlay_image(&self, overlay: u32, image: OverlayImage) -> Result<(), ApiError> {
        let mut state = self.shared.state.lock().unwrap();
        let not_found = || ApiError::new(AppErrorCode::NotFound, format!("overlay {overlay} or swapchain {} doesn't exist", image.swapchain));
        let session = state.overlays.get(&overlay).ok_or_else(not_found)?.setup.session;
        let session = state.sessions.get_mut(&session).ok_or_else(not_found)?;
        let images = session.swapchains.get(&image.swapchain).ok_or_else(not_found)?;
        if image.image as usize >= images.len() {
            return Err(not_found());
        }
        session.ledger.updates.requested(overlay, image.update);
        if let Some(record) = state.overlays.get_mut(&overlay) {
            record.next_image = Some(image);
        }
        Ok(())
    }

    fn destroy_overlay(&self, overlay: u32) {
        let mut guard = self.shared.state.lock().unwrap();
        let state = &mut *guard;
        let Some(record) = state.overlays.remove(&overlay) else { return };
        if let Some(session) = state.sessions.get_mut(&record.setup.session) {
            session.ledger.updates.took_effect(overlay, NEVER);
        }
    }

    fn activity(&self, _session: u32) -> SessionActivity {
        SessionActivity::default()
    }

    fn frame_timing(&self, since: u64) -> (Vec<RefreshTiming>, u64) {
        (Vec::new(), since)
    }

    fn shutdown(&self) {
        self.shared.stop.store(true, Ordering::Release);
        if let Some(thread) = self.thread.lock().unwrap().take() {
            // Fails only if the thread panicked, which it has logged.
            let _ = thread.join();
        }
        self.shared.state.lock().unwrap().sessions.clear();
    }
}

impl Drop for HeadlessCompositor {
    fn drop(&mut self) {
        self.shutdown();
    }
}
