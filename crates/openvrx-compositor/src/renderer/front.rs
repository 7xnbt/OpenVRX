//! What the rest of the runtime sees of the compositor.
//!
//! Everything here runs on the caller's thread.  What has an answer is done
//! at once, with books of its own; the rest is passed on to the frame loop and
//! the workshop, which never share a lock with the caller for longer than it
//! takes to copy a few numbers.

use std::collections::{HashMap, HashSet};
use std::sync::mpsc::{channel, Sender};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

use openvrx_config::RuntimeConfig;
use openvrx_core::display::DisplayGeometry;
use openvrx_ipc::formats;
use openvrx_ipc::session::{AppErrorCode, AppLimits, OverlayState, Sky, SkyLayout, SwapchainRequest};
use openvrx_ipc::status::{CompositorStatus, RefreshTiming};

use super::backend::texture_of;
use super::command::{Change, Command, Link};
use super::frame_loop::{FrameLoop, Wiring};
use super::images::Chain;
use super::machine::Machine;
use super::mirror::{Courier, MirrorTarget};
use super::overlays::Overlay;
use super::paint::shaders::Compiled;
use super::picture::{Backdrop, Sampled};
use super::rank;
use super::reports::{lock, Notes, Reports};
use super::sessions::Session;
use super::settings::Settings;
use super::wait::Signal;
use super::workshop::{Device, Job, Tools, Workshop};
use super::{RendererOptions, StartError};
use crate::api::{
    ApiError, BoundaryShape, CompositorApi, CompositorServices, Headset, MirrorTexture, OverlayImage, OverlaySetup, SessionActivity, SessionSetup,
    SwapchainImages,
};
use crate::gpu::SharedTexture;

/// Size of the mirror textures without a headset.
const DEFAULT_MIRROR_SIZE: [u32; 2] = [640, 640];

/// A session, as far as its swapchains are concerned.
struct Books {
    /// The graphics device its fence is on.
    generation: u64,
    chains: HashMap<u32, Chain>,
}

/// Who has what.
#[derive(Default)]
struct Directory {
    sessions: HashMap<u32, Books>,
    /// The session of every overlay.
    overlays: HashMap<u32, u32>,
    mirrors: [Option<OpenMirror>; 2],
    /// The display of the headset.
    geometry: Option<Arc<DisplayGeometry>>,
    /// What was said already about settings that have no effect.
    said: HashSet<&'static str>,
}

struct OpenMirror {
    texture: SharedTexture,
    size: [u32; 2],
    generation: u64,
}

/// The threads, in the order they end.
struct Threads {
    frame_loop: JoinHandle<()>,
    workshop: JoinHandle<()>,
    notes: Notes,
}

/// The compositor that draws.
pub struct Renderer {
    link: Link,
    jobs: Sender<Job>,
    device: Arc<Mutex<Option<Device>>>,
    reports: Arc<Mutex<Reports>>,
    directory: Mutex<Directory>,
    threads: Mutex<Option<Threads>>,
}

fn no_session() -> ApiError {
    ApiError::new(AppErrorCode::NoSession, "the session is closed")
}

impl Renderer {
    /// Start the compositor.
    pub fn start(services: CompositorServices, options: RendererOptions) -> Result<Arc<Self>, StartError> {
        let shaders = Compiled::get().map_err(StartError::Shaders)?;
        let gpu = rank::open(options.adapter, options.debug).map_err(StartError::Device)?;
        let generation = 1;
        let machine = Box::new(Machine::new(&gpu, generation, &shaders).map_err(StartError::Device)?);
        tracing::info!("the compositor draws on: {}", gpu.name);
        rank::report_device(&gpu);

        // Which picture is all around is known when the settings come; until
        // then none is loaded, which takes a while, for nothing.
        let settings = Settings { panorama: None, ..Settings::from(&RuntimeConfig::default()) };
        let (commands, received) = channel();
        let (jobs, orders) = channel();
        let wake = Arc::new(Signal::new().map_err(StartError::Device)?);
        let link = Link::new(commands, Arc::clone(&wake));
        let reports = Arc::new(Mutex::new(Reports::default()));
        let device = Device { gpu, generation };
        let shared_device = Arc::new(Mutex::new(Some(device.clone())));
        let notes = Notes::start(&services).map_err(StartError::Thread)?;
        let courier = services.mirror.clone().map(Courier::start).transpose().map_err(StartError::Thread)?;

        let wiring = Wiring {
            services: services.clone(),
            commands: received,
            wake,
            jobs: jobs.clone(),
            notes: notes.sender(),
            reports: Arc::clone(&reports),
            courier,
        };
        let frame_loop = FrameLoop::new(wiring, machine, settings.clone());
        let tools =
            Tools { services, link: link.clone(), device: Arc::clone(&shared_device), assets: options.assets, shaders, debug: options.debug };
        let workshop = Workshop::new(tools, orders, settings, device, options.adapter);

        let frame_loop = std::thread::Builder::new().name("compositor".into()).spawn(move || frame_loop.run()).map_err(StartError::Thread)?;
        // If this fails, the loop ends by itself, because nobody is left who
        // could send it anything.
        let workshop = std::thread::Builder::new().name("compositor-workshop".into()).spawn(move || workshop.run()).map_err(StartError::Thread)?;
        Ok(Arc::new(Self {
            link,
            jobs,
            device: shared_device,
            reports,
            directory: Mutex::default(),
            threads: Mutex::new(Some(Threads { frame_loop, workshop, notes })),
        }))
    }

    /// Behave as if the graphics device was lost.
    #[cfg(any(test, feature = "testing"))]
    pub fn lose_device(&self) {
        self.link.send(Command::LoseDevice);
    }

    fn job(&self, job: Job) {
        // The workshop only goes away when the compositor is shut down, and
        // nothing works after that.
        let _ = self.jobs.send(job);
    }

    fn device(&self) -> Result<Device, ApiError> {
        const LOST: &str = "the compositor has no graphics device: it was lost, or the runtime is shutting down";
        lock(&self.device).clone().ok_or_else(|| ApiError::new(AppErrorCode::NoCompositor, LOST))
    }
}

impl Directory {
    /// The image of an overlay or of surroundings.
    fn image(&self, session: u32, swapchain: u32, image: u32, slice: u32) -> Option<Sampled> {
        let chain = self.sessions.get(&session)?.chains.get(&swapchain)?;
        chain.views.as_ref()?.get(image, slice, false).cloned()
    }
}

impl CompositorApi for Renderer {
    fn adapter_luid(&self) -> Option<u64> {
        lock(&self.device).as_ref().map(|d| d.gpu.luid)
    }

    fn shareable_formats(&self) -> Vec<u32> {
        // Not under the lock: the first time takes a moment.
        let gpu = lock(&self.device).as_ref().map(|d| d.gpu.clone());
        gpu.map(|gpu| gpu.shareable_formats().to_vec()).unwrap_or_default()
    }

    fn status(&self) -> CompositorStatus {
        lock(&self.reports).status.clone()
    }

    fn configure(&self, config: &RuntimeConfig) {
        let settings = Settings::from(config);
        let mut directory = lock(&self.directory);
        for text in &settings.unsupported {
            if directory.said.insert(text) {
                tracing::info!("{text}");
            }
        }
        drop(directory);
        self.job(Job::Configure(Box::new(settings)));
    }

    fn set_headset(&self, headset: Option<Headset>) {
        lock(&self.directory).geometry = headset.as_ref().map(|h| h.display.geometry());
        self.job(Job::Headset(headset));
    }

    fn set_boundary(&self, boundary: BoundaryShape) {
        self.job(Job::Boundary(boundary));
    }

    fn open_session(&self, setup: SessionSetup) -> Result<u64, ApiError> {
        let Device { gpu, generation } = self.device()?;
        let fence = gpu.create_shared_fence().map_err(|e| ApiError::new(AppErrorCode::Internal, format!("a fence can't be created: {e}")))?;
        let handle = fence.handle();
        let id = setup.id;
        lock(&self.directory).sessions.insert(id, Books { generation, chains: HashMap::new() });
        self.link.send(Change::Open(generation, Box::new(Session::new(setup, fence))));
        Ok(handle)
    }

    fn close_session(&self, session: u32) {
        let books = {
            let mut directory = lock(&self.directory);
            directory.overlays.retain(|_, owner| *owner != session);
            directory.sessions.remove(&session)
        };
        self.link.send(Change::Close(session));
        // Its textures are freed here, where it doesn't matter how long that
        // takes.
        drop(books);
    }

    fn set_limits(&self, session: u32, limits: AppLimits) {
        self.link.send(Change::Limits(session, limits));
    }

    fn show_scene(&self, session: Option<u32>) {
        self.link.send(Change::Scene(session));
    }

    fn set_fade(&self, session: u32, color: [f32; 4], seconds: f32) {
        self.link.send(Change::Fade { session, color, seconds });
    }

    fn show_surroundings(&self, session: u32, visible: bool, seconds: f32) {
        self.link.send(Change::Surroundings { session, visible, seconds });
    }

    fn set_sky(&self, session: u32, sky: Option<Sky>) -> Result<(), ApiError> {
        let directory = lock(&self.directory);
        if !directory.sessions.contains_key(&session) {
            return Err(no_session());
        }
        let Some(sky) = sky else {
            self.link.send(Change::Sky(session, None));
            return Ok(());
        };
        let images: Vec<Sampled> = sky
            .images
            .iter()
            .map(|i| {
                let missing = || ApiError::new(AppErrorCode::NotFound, format!("swapchain {} has no image {}", i.swapchain, i.image));
                directory.image(session, i.swapchain, i.image, i.slice).ok_or_else(missing)
            })
            .collect::<Result<_, _>>()?;
        let wrong = |images: Vec<Sampled>| ApiError::new(AppErrorCode::Invalid, format!("{} images don't make surroundings", images.len()));
        let backdrop = match sky.layout {
            SkyLayout::Panorama => Backdrop::Panorama(<[Sampled; 1]>::try_from(images).map(|[both]| [both.clone(), both]).map_err(wrong)?),
            SkyLayout::StereoPanorama => Backdrop::Panorama(images.try_into().map_err(wrong)?),
            SkyLayout::Cube => Backdrop::Cube(images.try_into().map_err(wrong)?),
        };
        self.link.send(Change::Sky(session, Some((backdrop, sky.fence_value))));
        Ok(())
    }

    fn open_mirror(&self, eye: u32) -> Result<MirrorTexture, ApiError> {
        let Device { gpu, generation } = self.device()?;
        let mut guard = lock(&self.directory);
        let directory = &mut *guard;
        let size = directory.geometry.as_ref().map_or(DEFAULT_MIRROR_SIZE, |g| g.recommended_size);
        let no_eye = || ApiError::new(AppErrorCode::Invalid, format!("there is no eye {eye}"));
        let slot = directory.mirrors.get_mut(eye as usize).ok_or_else(no_eye)?;
        if slot.as_ref().is_none_or(|m| m.generation != generation || m.size != size) {
            let request = SwapchainRequest { images: 1, ..SwapchainRequest::new(size[0], size[1], 1, formats::RGBA8_SRGB) };
            let failed = |why: String| ApiError::new(AppErrorCode::Internal, why);
            let texture = gpu.create_shared_images(&request)?.pop().ok_or_else(|| failed("no texture was made".into()))?;
            let target = MirrorTarget::new(&gpu, texture_of(&texture), size).map_err(|e| failed(format!("a texture can't be drawn to: {e}")))?;
            self.link.send(Command::Mirror(eye as usize, Some(target)));
            *slot = Some(OpenMirror { texture, size, generation });
        }
        let mirror = slot.as_ref().ok_or_else(no_eye)?;
        let texture_format = formats::find(formats::RGBA8_SRGB).map_or(formats::RGBA8_SRGB, |f| f.texture);
        Ok(MirrorTexture { handle: mirror.texture.handle(), texture_format, size })
    }

    fn close_mirrors(&self) {
        let closed = std::mem::take(&mut lock(&self.directory).mirrors);
        for eye in 0..closed.len() {
            self.link.send(Command::Mirror(eye, None));
        }
    }

    fn create_swapchain(&self, session: u32, swapchain: u32, request: &SwapchainRequest) -> Result<SwapchainImages, ApiError> {
        let Device { gpu, generation } = self.device()?;
        let known = lock(&self.directory).sessions.get(&session).map(|s| s.generation);
        if known.ok_or_else(no_session)? != generation {
            return Err(ApiError::new(AppErrorCode::NoSession, "the session was lost together with the graphics device"));
        }
        // Allocating can take a while, so nobody is kept waiting for it.
        let chain = Chain::new(&gpu, request)?;
        let (images, views) = (chain.images(), chain.views.clone());
        lock(&self.directory).sessions.get_mut(&session).ok_or_else(no_session)?.chains.insert(swapchain, chain);
        if let Some(views) = views {
            self.link.send(Change::AddChain { session, number: swapchain, views });
        }
        Ok(images)
    }

    fn destroy_swapchain(&self, session: u32, swapchain: u32) {
        let chain = lock(&self.directory).sessions.get_mut(&session).and_then(|s| s.chains.remove(&swapchain));
        self.link.send(Change::RemoveChain { session, number: swapchain });
        drop(chain);
    }

    fn create_overlay(&self, setup: OverlaySetup) {
        lock(&self.directory).overlays.insert(setup.id, setup.session);
        self.link.send(Change::AddOverlay(Box::new(Overlay::new(&setup))));
    }

    fn set_overlay(&self, overlay: u32, state: OverlayState) {
        self.link.send(Change::SetOverlay(overlay, Box::new(state)));
    }

    fn set_overlay_image(&self, overlay: u32, image: OverlayImage) -> Result<(), ApiError> {
        let OverlayImage { swapchain, image, slice, fence_value, update } = image;
        let found = {
            let directory = lock(&self.directory);
            directory.overlays.get(&overlay).and_then(|session| directory.image(*session, swapchain, image, slice))
        };
        let missing = || {
            let text = format!("there is no overlay {overlay}, or no image {image} in swapchain {swapchain}");
            ApiError::new(AppErrorCode::NotFound, text)
        };
        let image = found.ok_or_else(missing)?;
        self.link.send(Change::OverlayImage { overlay, image, fence_value, update });
        Ok(())
    }

    fn destroy_overlay(&self, overlay: u32) {
        lock(&self.directory).overlays.remove(&overlay);
        self.link.send(Change::RemoveOverlay(overlay));
    }

    fn activity(&self, session: u32) -> SessionActivity {
        lock(&self.reports).activities.get(&session).copied().unwrap_or_default()
    }

    fn frame_timing(&self, since: u64) -> (Vec<RefreshTiming>, u64) {
        lock(&self.reports).since(since)
    }

    fn shutdown(&self) {
        let Some(Threads { frame_loop, workshop, notes }) = lock(&self.threads).take() else { return };
        self.job(Job::Stop);
        self.link.send(Command::Stop);
        for (thread, what) in [(frame_loop, "frame loop"), (workshop, "workshop")] {
            if thread.join().is_err() {
                tracing::error!("the compositor's {what} had failed");
            }
        }
        // Says what is left to say; everybody who had something is gone.
        notes.finish();
        *lock(&self.device) = None;
        *lock(&self.directory) = Directory::default();
        lock(&self.reports).status =
            CompositorStatus { output: "Nowhere".into(), problem: Some("The compositor was shut down.".into()), ..CompositorStatus::default() };
    }
}

impl Drop for Renderer {
    fn drop(&mut self) {
        self.shutdown();
    }
}

#[cfg(test)]
mod tests;
