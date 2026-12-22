//! A session: the time in which a program draws and gets input.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use openvrx_client::space::TrackingSpace;
use openvrx_client::{ClientError, RuntimeLink, ViewSetup};
use openvrx_core::display::Fov;
use openvrx_ipc::session::{AppApi, AppErrorCode, AppKind, DisplayDetail};
use openvrx_ipc::shared::{RoomOrigins, RUNTIME_HEADSET_WORN};

use crate::border::{guard, input, Out};
use crate::error::{Failure, Outcome};
use crate::events::Event;
use crate::extensions::Extension;
use crate::frame::Frames;
use crate::graphics::{unusable, Graphics};
use crate::handles::{HAND_TRACKERS, SESSIONS, SPACES, SWAPCHAINS};
use crate::input::SessionInput;
use crate::instance::Instance;
use crate::space;
use crate::state::{Life, Wishes};
use crate::sys::*;
use crate::{lock, time};

/// How long after the end of the runtime calls still work, more or less.  In
/// this time the program should notice the event and clean up.
const LOSS_GRACE: Duration = Duration::from_secs(1);

/// How long the runtime may still hold on to the program's last session.
const OLD_SESSION_PATIENCE: Duration = Duration::from_secs(2);

/// A session.
pub struct Session {
    /// Its own handle.
    pub handle: XrSession,
    /// The instance it belongs to.
    pub instance: Arc<Instance>,
    /// The runtime's side of it.
    pub client: Arc<openvrx_client::Session>,
    /// The program's graphics device, if it draws.
    pub graphics: Option<Graphics>,
    /// Its frame loop.
    pub frames: Frames,
    /// Its actions.
    pub input: SessionInput,
    life: Mutex<Life>,
    told: Mutex<Told>,
    /// When the connection was found dead.
    lost: OnceLock<Instant>,
    /// The program destroyed it.
    closed: AtomicBool,
}

/// What the program knows about things that change on their own.
#[derive(Default)]
struct Told {
    room: Option<RoomOrigins>,
    /// What the eyes see, and the display that says what is hidden of it.
    views: Option<([Fov; 2], Arc<DisplayDetail>)>,
    refresh_hz: Option<f32>,
    worn: Option<bool>,
}

impl Session {
    /// The connection it uses.  Unlike the instance's it never changes.
    pub fn link(&self) -> &Arc<RuntimeLink> {
        self.client.link()
    }

    /// The program doesn't draw (`XR_MND_headless`).
    pub fn is_headless(&self) -> bool {
        self.graphics.is_none()
    }

    /// Where the session is in its life.
    pub fn life(&self) -> Life {
        *lock(&self.life)
    }

    /// What a call returns that works: the session may be about to be lost.
    /// Fails when it is.
    pub fn code(&self) -> Outcome {
        if self.link().is_alive() {
            return Ok(XrResult::SUCCESS);
        }
        if self.lost.get_or_init(Instant::now).elapsed() < LOSS_GRACE {
            return Ok(XrResult::SESSION_LOSS_PENDING);
        }
        Err(Failure::expected(XrResult::ERROR_SESSION_LOST, "the OpenVRX runtime has ended"))
    }

    /// Whether the program has destroyed it while another thread still uses
    /// it.
    pub fn is_closed(&self) -> bool {
        self.closed.load(Ordering::Acquire)
    }

    /// Coordinates as the program sees them at the moment.
    pub fn tracking(&self) -> TrackingSpace {
        TrackingSpace::new(&self.link().block().room.load(), self.client.limits().world_scale)
    }

    /// What to draw at the moment.
    pub fn views(&self) -> Outcome<ViewSetup> {
        let display = self
            .instance
            .display()
            .ok_or_else(|| Failure::new(XrResult::ERROR_VIEW_CONFIGURATION_TYPE_UNSUPPORTED, "there is no headset, so there are no views"))?;
        Ok(ViewSetup::new(&display.geometry, &self.client.limits()))
    }

    /// Notice what the runtime has decided since the last time, and note
    /// down what the program has to be told.
    pub fn follow(&self) {
        let lost = !self.link().is_alive();
        if lost && self.lost.set(Instant::now()).is_ok() {
            tracing::warn!("the OpenVRX runtime has ended; the session will be lost");
        }
        {
            // Events are queued under the lock, so that another thread can't
            // queue later ones before them.
            let mut life = lock(&self.life);
            let wishes = Wishes { runtime: self.client.state(), quit: self.client.should_quit(), lost };
            for state in life.follow(wishes) {
                self.tell_state(state);
            }
        }
        if !lost {
            self.follow_room();
            self.follow_display();
        }
    }

    fn tell_state(&self, state: XrSessionState) {
        tracing::info!(%state, "the session's state");
        self.instance.events.push(Event::SessionState { session: self.handle, state, time: time::now() });
    }

    /// Tell when the origins of the room have moved.
    fn follow_room(&self) {
        let room = self.link().block().room.load();
        let mut told = lock(&self.told);
        let Some(old) = told.room.replace(room).filter(|old| old.generation != room.generation) else { return };
        let scale = self.client.limits().world_scale;
        let (old, new) = (TrackingSpace::new(&old, scale), TrackingSpace::new(&room, scale));
        let time = time::now();
        for kind in space::reference_spaces(&self.instance) {
            let (Some(before), Some(after)) = (space::origin(&old, kind), space::origin(&new, kind)) else { continue };
            // A play area of another size is a change as well.
            if before != after || kind == XR_REFERENCE_SPACE_TYPE_STAGE {
                let pose = Some(space::to_xr(&before.inverse().then(&after)));
                self.instance.events.push(Event::ReferenceSpaceChange { session: self.handle, kind, time, pose });
            }
        }
    }

    /// Tell what extensions promise to tell about the headset.
    fn follow_display(&self) {
        let enabled = self.instance.enabled;
        let wants = |extension| enabled.has(extension);
        if !wants(Extension::VisibilityMask) && !wants(Extension::RefreshRate) && !wants(Extension::UserPresence) {
            return;
        }
        let (session, events) = (self.handle, &self.instance.events);
        let display = self.link().display();
        let block = self.link().block();
        let mut told = lock(&self.told);
        if let (true, Some(display)) = (wants(Extension::VisibilityMask), &display) {
            let fov = ViewSetup::new(&display.geometry, &self.client.limits()).fov;
            if let Some((old_fov, old)) = told.views.replace((fov, Arc::clone(display))) {
                let is_same = |eye: usize| old.geometry.eyes[eye].hidden_area == display.geometry.eyes[eye].hidden_area;
                // Most changes of a headset's data, such as its battery's,
                // leave the display as it is.
                if old_fov != fov || !(Arc::ptr_eq(&old, display) || (is_same(0) && is_same(1))) {
                    events.push(Event::VisibilityMaskChanged { session, view: 0 });
                    events.push(Event::VisibilityMaskChanged { session, view: 1 });
                }
            }
        }
        if let (true, Some(display)) = (wants(Extension::RefreshRate), &display) {
            let to = display.geometry.refresh_hz;
            if let Some(from) = told.refresh_hz.replace(to).filter(|from| (from - to).abs() > 0.1) {
                events.push(Event::RefreshRateChanged { session, from, to });
            }
        }
        if wants(Extension::UserPresence) && self.life().is_running() {
            let present = block.flags.load(Ordering::Acquire) & RUNTIME_HEADSET_WORN != 0;
            // The first answer after the beginning is always told.
            if told.worn.replace(present) != Some(present) {
                events.push(Event::UserPresenceChanged { session, present });
            }
        }
    }

    /// The program has ended a frame.
    pub fn frame_ended(&self) {
        lock(&self.life).frame_ended();
        self.follow();
    }

    /// End everything that belongs to it.  It is gone once no thread of the
    /// program uses it any more.
    pub fn close(&self) {
        self.closed.store(true, Ordering::Release);
        self.client.set_running(false);
        self.frames.reset(self);
        drop(HAND_TRACKERS.remove_where(|tracker| tracker.session.handle == self.handle));
        drop(SPACES.remove_where(|space| space.session.handle == self.handle));
        drop(SWAPCHAINS.remove_where(|swapchain| swapchain.session.handle == self.handle));
        self.instance.events.forget(self.handle);
        self.instance.names.forget_session(self.handle.0);
        tracing::info!("the session is closed");
    }
}

/// `xrCreateSession`
pub unsafe extern "system" fn create(instance: XrInstance, info: *const XrSessionCreateInfo, session: *mut XrSession) -> XrResult {
    guard("xrCreateSession", || {
        let instance = instance.get()?;
        // SAFETY: the program passes pointers as the specification says.
        let (info, out) = unsafe { (input(info, "createInfo")?, Out::new(session, "session")?) };
        if info.create_flags != 0 {
            return Err(Failure::invalid(format!("createFlags is {:#x}; no flag is defined", info.create_flags)));
        }
        instance.check_system(info.system_id)?;
        if !instance.sessions().is_empty() {
            return Err(Failure::new(XrResult::ERROR_LIMIT_REACHED, "the program has a session already, and can have only one"));
        }
        // SAFETY: as above.
        let graphics = unsafe { Graphics::from_chain(info.next, &instance) }?;
        if graphics.is_none() && !instance.enabled.has(Extension::Headless) {
            let text = "the program passed no graphics device of an extension it has enabled";
            return Err(Failure::new(XrResult::ERROR_GRAPHICS_DEVICE_INVALID, text));
        }
        let client = open(&instance, graphics.is_none())?;
        if let Some(graphics) = &graphics {
            let fence = client.take_fence().and_then(|fence| graphics.device.import_fence(fence));
            fence.map_err(|error| unusable("the program's graphics device can't share a fence with the compositor", &error))?;
        }
        let headless = graphics.is_none();
        let (handle, session) = SESSIONS.insert_with(|handle| Session {
            handle: XrSession(handle),
            instance,
            client,
            graphics,
            frames: Frames::default(),
            input: SessionInput::default(),
            life: Mutex::new(Life::new(headless)),
            told: Mutex::default(),
            lost: OnceLock::new(),
            closed: AtomicBool::new(false),
        })?;
        out.set(XrSession(handle));
        session.follow();
        Ok(XrResult::SUCCESS)
    })
}

/// Open a session at the runtime.
fn open(instance: &Instance, headless: bool) -> Outcome<Arc<openvrx_client::Session>> {
    let failure = |error| Failure::runtime("cannot open a session", &error).with_code(XrResult::ERROR_INITIALIZATION_FAILED);
    let link = instance.living_link().map_err(failure)?;
    let kind = if headless { AppKind::Background } else { AppKind::Scene };
    let deadline = Instant::now() + OLD_SESSION_PATIENCE;
    loop {
        match link.open_session(AppApi::OpenXr, kind, Some(&instance.name)) {
            Ok(session) => return Ok(session),
            // The program has destroyed its last one, but a thread of it is
            // still in xrWaitFrame, or the runtime hasn't noticed yet.
            Err(ClientError::Refused { code: AppErrorCode::AlreadyExists, .. }) if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(error) => return Err(failure(error)),
        }
    }
}

/// `xrDestroySession`
pub unsafe extern "system" fn destroy(session: XrSession) -> XrResult {
    guard("xrDestroySession", || {
        SESSIONS.remove(session.0)?.close();
        Ok(XrResult::SUCCESS)
    })
}

/// `xrBeginSession`
pub unsafe extern "system" fn begin(session: XrSession, info: *const XrSessionBeginInfo) -> XrResult {
    guard("xrBeginSession", || {
        let session = session.get()?;
        // SAFETY: the program passes pointers as the specification says.
        let info = unsafe { input(info, "beginInfo") }?;
        let code = session.code()?;
        let kind = info.primary_view_configuration_type;
        if kind != XR_VIEW_CONFIGURATION_TYPE_PRIMARY_STEREO && !session.is_headless() {
            let text = format!("a session can't begin with the view configuration {kind}");
            return Err(Failure::new(XrResult::ERROR_VIEW_CONFIGURATION_TYPE_UNSUPPORTED, text));
        }
        session.follow();
        lock(&session.life).begin()?;
        session.frames.reset(&session);
        session.client.set_running(true);
        lock(&session.told).worn = None;
        session.follow();
        Ok(code)
    })
}

/// `xrEndSession`
pub unsafe extern "system" fn end(session: XrSession) -> XrResult {
    guard("xrEndSession", || {
        let session = session.get()?;
        let code = session.code()?;
        session.follow();
        {
            let mut life = lock(&session.life);
            let state = life.end()?;
            session.tell_state(state);
        }
        session.client.set_running(false);
        session.frames.reset(&session);
        session.follow();
        Ok(code)
    })
}

/// `xrRequestExitSession`
pub unsafe extern "system" fn request_exit(session: XrSession) -> XrResult {
    guard("xrRequestExitSession", || {
        let session = session.get()?;
        let code = session.code()?;
        lock(&session.life).request_exit()?;
        session.follow();
        Ok(code)
    })
}
