//! A program that draws.
//!
//! The order of a frame, possibly spread over two threads:
//!
//! ```text
//! wait_frame ─► begin_frame ─► draw ─► submit
//!                    └► wait_frame (the next one) ...
//! ```
//!
//! The compositor hands out the next ticket once the last one was begun, so
//! a program can start thinking about a frame while the one before is still
//! being drawn.  It can't get further ahead than its swapchains have images.

use std::collections::HashMap;
use std::os::windows::io::OwnedHandle;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};

use openvrx_ipc::session::{
    AppApi, AppKind, AppRequest, AppResponse, OverlayInput, OverlayPurpose, OverlayState, PageOptions, RemoteHandle, SessionGrant, SessionRequest,
    SwapchainRequest,
};
use openvrx_ipc::shared::{FrameStats, FrameSubmission, FrameTicket, NamedEvent, SessionBlock, SessionState, SharedBlock, SharedLimits};

use crate::connection::lock;
use crate::graphics::GraphicsDevice;
use crate::handles;
use crate::power;
use crate::runtime::RuntimeLink;
use crate::swapchain::Swapchain;
use crate::ClientError;

/// How often a wait looks whether the runtime is still there.
const ALIVE_INTERVAL: Duration = Duration::from_millis(100);
/// Waits shorter than this end on time.  They are those of programs that load,
/// for which a tick of Windows' clock is longer than a refresh.
const BRIEF: Duration = Duration::from_millis(18);

/// A program's session with the runtime.  Dropping it closes it.
pub struct Session {
    link: Arc<RuntimeLink>,
    id: u32,
    kind: AppKind,
    block: SharedBlock<SessionBlock>,
    frame_event: NamedEvent,
    image_event: NamedEvent,
    fence: Mutex<Option<RemoteHandle>>,
    /// Newest ticket `wait_frame` returned.
    waited: Mutex<u64>,
    submitting: Mutex<Submitting>,
    opened: Instant,
}

#[derive(Default)]
struct Submitting {
    /// Last value the fence was told to reach.
    fence_value: u64,
    /// Last update of an overlay's image.
    overlay_update: u64,
    swapchains: HashMap<u32, Weak<Swapchain>>,
}

fn unexpected(response: AppResponse) -> ClientError {
    ClientError::Incompatible(format!("the runtime answered with {response:?}"))
}

fn lost(error: std::io::Error) -> ClientError {
    ClientError::Disconnected(format!("cannot open what the runtime shares: {error}"))
}

impl RuntimeLink {
    /// Open the program's session.  A program has one at a time.
    pub fn open_session(self: &Arc<Self>, api: AppApi, kind: AppKind, name: Option<&str>) -> Result<Arc<Session>, ClientError> {
        let identity = self.identity();
        let request = SessionRequest {
            api,
            kind,
            name: name.map(str::trim).filter(|n| !n.is_empty()).unwrap_or(&identity.name).to_owned(),
            executable: identity.executable.to_string_lossy().into_owned(),
            app_key: identity.app_key.clone(),
        };
        let grant = match self.app(AppRequest::OpenSession(request))? {
            AppResponse::Session(grant) => grant,
            other => return Err(unexpected(other)),
        };
        Session::new(Arc::clone(self), kind, grant).map(Arc::new).inspect_err(|error| {
            tracing::error!(%error, "cannot use the session the runtime opened");
            // Whatever went wrong, the program has no session now.
            let _ = self.tell(AppRequest::CloseSession);
        })
    }
}

impl Session {
    fn new(link: Arc<RuntimeLink>, kind: AppKind, grant: SessionGrant) -> Result<Self, ClientError> {
        tracing::info!(session = grant.session, ?kind, limits = ?grant.limits, "the session is open");
        if kind == AppKind::Scene {
            power::keep_full_speed();
        }
        Ok(Self {
            block: SharedBlock::open(&grant.block, true).map_err(lost)?,
            frame_event: NamedEvent::open(&grant.frame_event).map_err(lost)?,
            image_event: NamedEvent::open(&grant.image_event).map_err(lost)?,
            link,
            id: grant.session,
            kind,
            fence: Mutex::new(grant.fence),
            waited: Mutex::new(0),
            submitting: Mutex::default(),
            opened: Instant::now(),
        })
    }

    /// The connection it belongs to.
    pub fn link(&self) -> &Arc<RuntimeLink> {
        &self.link
    }

    /// Its number, for [`RuntimeLink::next_event`].
    pub fn id(&self) -> u32 {
        self.id
    }

    /// What the program is.
    pub fn kind(&self) -> AppKind {
        self.kind
    }

    /// What the program may do at the moment.
    pub fn state(&self) -> SessionState {
        if self.link.is_alive() {
            SessionState::from_raw(self.block.state.load(Ordering::Acquire))
        } else {
            SessionState::Stopping
        }
    }

    /// The program was asked to quit, or the runtime ended.
    pub fn should_quit(&self) -> bool {
        self.block.quit.load(Ordering::Acquire) != 0 || !self.link.is_alive()
    }

    /// The limits in force.  The user may change them at any time; their
    /// generation goes up then.
    pub fn limits(&self) -> SharedLimits {
        self.block.limits.load()
    }

    /// What became of the frames.
    pub fn stats(&self) -> FrameStats {
        self.block.stats.load()
    }

    /// Tell whether the program runs its frame loop.
    pub fn set_running(&self, running: bool) {
        self.block.running.store(u32::from(running), Ordering::Release);
    }

    /// The handle of the fence that tells the compositor when a frame is
    /// drawn, for [`GraphicsDevice::import_fence`].  Only the first caller
    /// gets it.
    pub fn take_fence(&self) -> Result<OwnedHandle, ClientError> {
        let fence = lock(&self.fence).take().ok_or_else(|| ClientError::Graphics("the session's fence is in use already".into()))?;
        handles::take(fence).map_err(lost)
    }

    /// Wait until the program should start the next frame.  Fails with
    /// [`ClientError::Timeout`] when none is due within `timeout` and with
    /// [`ClientError::Disconnected`] when the runtime has ended.
    pub fn wait_frame(&self, timeout: Duration) -> Result<FrameTicket, ClientError> {
        let mut waited = lock(&self.waited);
        let deadline = Instant::now() + timeout;
        loop {
            let ticket = self.block.ticket.load();
            if ticket.index > *waited {
                *waited = ticket.index;
                self.block.taken.store(ticket.index as u32, Ordering::Release);
                return Ok(ticket);
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(ClientError::Timeout);
            }
            let woken = if left < BRIEF { self.frame_event.wait_briefly(left) } else { self.frame_event.wait(left.min(ALIVE_INTERVAL)) };
            if !woken && !self.link.is_alive() {
                return Err(ClientError::Disconnected("the runtime has ended".into()));
            }
        }
    }

    /// The program starts to draw the frame of ticket `index`.  The next
    /// [`Session::wait_frame`] returns only after this.
    pub fn begin_frame(&self, index: u64) {
        self.block.begun.fetch_max(index, Ordering::AcqRel);
    }

    /// Whether a ticket is one of a program that loads: nobody sees its frames, so
    /// it gets them faster than the display refreshes.
    pub fn is_hurried(&self, ticket: &FrameTicket) -> bool {
        // The refresh interval is measured, so it isn't always exactly the same.
        ticket.period_ns < self.link.block().display.load().refresh_ns / 4 * 3
    }

    /// Have the GPU tell the compositor when it has done everything the
    /// program asked of it so far.  Returns the value for
    /// [`FrameSubmission::fence_value`].
    pub fn signal(&self, device: &dyn GraphicsDevice) -> Result<u64, ClientError> {
        let mut submitting = lock(&self.submitting);
        let value = submitting.fence_value + 1;
        device.signal(value)?;
        submitting.fence_value = value;
        Ok(value)
    }

    /// Hand a finished frame to the compositor.  Returns its number.  The
    /// images it uses stay busy until a newer frame is on the display.
    pub fn submit(&self, submission: FrameSubmission) -> u64 {
        let submitting = lock(&self.submitting);
        // Marked before the compositor can see the frame.
        let number = self.block.submitted.load(Ordering::Acquire) + 1;
        if number == 1 {
            tracing::info!(after_ms = self.opened.elapsed().as_millis() as u64, "the program hands over its first picture");
        }
        for image in submission.images() {
            if let Some(swapchain) = submitting.swapchains.get(&image.swapchain).and_then(Weak::upgrade) {
                swapchain.used_by_frame(image.image, number);
            }
        }
        self.block.submit(submission)
    }

    /// Allocate textures.  Returns the handles of the images as well, which
    /// [`GraphicsDevice::import_images`] opens.
    pub fn create_swapchain(self: &Arc<Self>, request: SwapchainRequest) -> Result<(Arc<Swapchain>, Vec<OwnedHandle>, u32), ClientError> {
        let grant = match self.link.app(AppRequest::CreateSwapchain(request))? {
            AppResponse::Swapchain(grant) => grant,
            other => return Err(unexpected(other)),
        };
        // First of all take every handle, so that none is left behind.
        let images: Vec<_> = grant.images.iter().map(|image| handles::take(*image)).collect();
        let swapchain = Arc::new(Swapchain::new(Arc::clone(self), grant.swapchain, request, images.len() as u32));
        let images = images.into_iter().collect::<Result<Vec<_>, _>>().map_err(lost)?;
        if images.len() != request.images as usize {
            return Err(ClientError::Incompatible(format!("the runtime made {} images instead of {}", images.len(), request.images)));
        }
        let mut submitting = lock(&self.submitting);
        submitting.swapchains.retain(|_, s| s.strong_count() > 0);
        submitting.swapchains.insert(grant.swapchain, Arc::downgrade(&swapchain));
        Ok((swapchain, images, grant.texture_format))
    }

    /// Create an overlay.  It is invisible until [`Overlay::set_state`].
    pub fn create_overlay(self: &Arc<Self>, key: &str, name: &str, purpose: OverlayPurpose) -> Result<Overlay, ClientError> {
        match self.link.app(AppRequest::CreateOverlay { key: key.to_owned(), name: name.to_owned(), purpose })? {
            AppResponse::Overlay { overlay } => Ok(Overlay { session: Arc::clone(self), id: overlay, shown: Mutex::new(None) }),
            other => Err(unexpected(other)),
        }
    }

    pub(crate) fn latched(&self) -> &AtomicU64 {
        &self.block.latched
    }

    pub(crate) fn overlays_latched(&self) -> &AtomicU64 {
        &self.block.overlays_latched
    }

    /// Wait until the compositor let go of images, or `timeout` passed.
    pub(crate) fn wait_images(&self, timeout: Duration) {
        // Two threads may wait for images of two swapchains, and only one
        // of them is woken.
        self.image_event.wait(timeout.min(Duration::from_millis(4)));
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        if self.link.is_alive() {
            if let Err(error) = self.link.tell(AppRequest::CloseSession) {
                tracing::warn!(%error, "the session could not be closed");
            }
        }
    }
}

impl std::fmt::Debug for Session {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Session").field("id", &self.id).field("kind", &self.kind).field("state", &self.state()).finish_non_exhaustive()
    }
}

/// A panel over the world.  Dropping it removes it.
pub struct Overlay {
    session: Arc<Session>,
    id: u32,
    /// What is on it.
    shown: Mutex<Option<(Arc<Swapchain>, u32)>>,
}

impl Overlay {
    /// Its number.
    pub fn id(&self) -> u32 {
        self.id
    }

    /// The session it belongs to.
    pub fn session(&self) -> &Arc<Session> {
        &self.session
    }

    /// Change its appearance.
    pub fn set_state(&self, state: &OverlayState) -> Result<(), ClientError> {
        self.session.link.tell(AppRequest::SetOverlay { overlay: self.id, state: state.clone() })
    }

    /// Give it another name.
    pub fn rename(&self, name: &str) -> Result<(), ClientError> {
        self.session.link.tell(AppRequest::RenameOverlay { overlay: self.id, name: name.to_owned() })
    }

    /// Tell what it wants of the pointer.
    pub fn set_input(&self, input: OverlayInput) -> Result<(), ClientError> {
        self.session.link.tell(AppRequest::SetOverlayInput { overlay: self.id, input })
    }

    /// Tell its size in the units of its mouse events.
    pub fn set_mouse_scale(&self, scale: [f32; 2]) -> Result<(), ClientError> {
        self.session.link.tell(AppRequest::SetOverlayMouseScale { overlay: self.id, scale })
    }

    /// Tell what the dashboard should show around it, if it is a page.
    pub fn set_page_options(&self, options: PageOptions) -> Result<(), ClientError> {
        self.session.link.tell(AppRequest::SetPageOptions { overlay: self.id, options })
    }

    /// Show an image.  `fence_value` comes from [`Session::signal`].  An
    /// image can be on one overlay at a time; it is busy until another one
    /// has taken its place.
    pub fn set_image(&self, swapchain: &Arc<Swapchain>, image: u32, slice: u32, fence_value: u64) -> Result<(), ClientError> {
        let mut shown = lock(&self.shown);
        let update = {
            let mut submitting = lock(&self.session.submitting);
            submitting.overlay_update += 1;
            submitting.overlay_update
        };
        swapchain.shown_on_overlay(image);
        let result = self.session.link.tell(AppRequest::SetOverlayImage {
            overlay: self.id,
            swapchain: swapchain.id(),
            image,
            slice,
            fence_value,
            update,
        });
        let same = shown.as_ref().is_some_and(|(s, i)| Arc::ptr_eq(s, swapchain) && *i == image);
        match result {
            Ok(()) => {
                if let Some((old, old_image)) = shown.replace((Arc::clone(swapchain), image)).filter(|_| !same) {
                    old.replaced_on_overlay(old_image, update);
                }
            }
            Err(_) if !same => swapchain.replaced_on_overlay(image, 0),
            Err(_) => {}
        }
        result
    }
}

impl std::fmt::Debug for Overlay {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Overlay").field("id", &self.id).field("session", &self.session.id).finish_non_exhaustive()
    }
}

impl Drop for Overlay {
    fn drop(&mut self) {
        if self.session.link.is_alive() {
            if let Err(error) = self.session.link.tell(AppRequest::DestroyOverlay { overlay: self.id }) {
                tracing::warn!(%error, overlay = self.id, "an overlay could not be removed");
            }
        }
        if let Some((swapchain, image)) = lock(&self.shown).take() {
            swapchain.replaced_on_overlay(image, 0);
        }
    }
}
