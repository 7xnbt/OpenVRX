//! What the rest of the runtime asks of a compositor.
//!
//! The session manager (`openvrx-sessions`) decides *which* programs take
//! part and what they may do; a compositor allocates their textures, hands
//! out frames and turns what they submit into pictures.  The two only know
//! each other through [`CompositorApi`], so the session logic is tested with
//! the [`crate::headless`] compositor and runs unchanged on the real one.
//!
//! Every method may be called from any thread and returns quickly; a
//! compositor draws on a thread of its own.

use std::sync::Arc;

use openvrx_config::RuntimeConfig;
use openvrx_core::display::HeadsetDisplay;
use openvrx_core::registry::DeviceRegistry;
use openvrx_ipc::session::{AppErrorCode, AppKind, AppLimits, OverlayState, Sky, SwapchainRequest};
use openvrx_ipc::shared::{MirrorBlock, NamedEvent, RuntimeBlock, SessionBlock, SharedBlock};
use openvrx_ipc::status::{CompositorStatus, RefreshTiming};

/// Where a handle belongs, that there is none.  On Windows handles are NT
/// handles of this process, and on Linux numbers of parcels
/// (`openvrx_ipc::descriptors`).
pub const NO_HANDLE: u64 = 0;

/// Why the compositor couldn't do something, with the code an application
/// gets to see.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{message}")]
pub struct ApiError {
    /// Kind of failure.
    pub code: AppErrorCode,
    /// What happened, for the log.
    pub message: String,
}

impl ApiError {
    /// An error.
    pub fn new(code: AppErrorCode, message: impl Into<String>) -> Self {
        Self { code, message: message.into() }
    }
}

/// What the compositor works with, given to it when it is created.
#[derive(Clone)]
pub struct CompositorServices {
    /// The block every application reads.  The compositor takes poses, the
    /// room and the dashboard flag from it, and writes the display's clock
    /// and [`openvrx_ipc::shared::RUNTIME_PRESENTING`].
    pub runtime: Arc<SharedBlock<RuntimeBlock>>,
    /// Where to put pictures for the VR View, while somebody looks.
    pub mirror: Option<Arc<SharedBlock<MirrorBlock>>>,
    /// The devices, for their render models.
    pub registry: Arc<DeviceRegistry>,
    /// Told about what happens.  Called from the compositor's thread, so it
    /// must not wait for the compositor.
    pub events: Arc<dyn Fn(CompositorEvent) + Send + Sync>,
}

/// Something the compositor noticed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CompositorEvent {
    /// [`CompositorApi::status`] returns something new.
    StatusChanged,
    /// The first frame of a session is on the display.
    FirstFrame {
        /// The session.
        session: u32,
    },
    /// The user waits for a scene application that is still loading and hasn't
    /// drawn steadily yet, or doesn't wait any more.
    Loading {
        /// Its session; `None` when there is nothing to wait for any more.
        session: Option<u32>,
    },
    /// A session can't go on: its program died, or the graphics device
    /// everything lived on was lost.
    SessionLost {
        /// The session.
        session: u32,
        /// Why, for the log.
        reason: String,
    },
}

/// The connected headset.
#[derive(Clone)]
pub struct Headset {
    /// Its name, for the user.
    pub name: String,
    /// Its display.
    pub display: Arc<dyn HeadsetDisplay>,
}

/// The play area's boundary: a closed polygon on the floor of the tracking
/// space.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct BoundaryShape {
    /// Height of the floor.
    pub floor: f32,
    /// Corners as x and z; empty when there is no boundary.
    pub corners: Vec<[f32; 2]>,
    /// The line of somebody who is drawing a new one.  Meanwhile the
    /// boundary only shows when their head comes close to it.
    pub drawing: Option<DrawnLine>,
}

/// A line on the floor that is being drawn.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct DrawnLine {
    /// Its points as x and z.
    pub points: Vec<[f32; 2]>,
    /// Height of the floor it is on, when that isn't the boundary's: it was
    /// just measured, and counts once the line is done.
    pub floor: Option<f32>,
    /// It can't be used the way it is, for example because it crosses
    /// itself.
    pub wrong: bool,
}

/// A program that takes part.
pub struct SessionSetup {
    /// Number of the session.
    pub id: u32,
    /// What the program is.
    pub kind: AppKind,
    /// Its name.
    pub name: String,
    /// Its process.
    pub pid: u32,
    /// Where frames are handed out and submitted.  The program writes to it
    /// too: nothing in it can be trusted.
    pub block: Arc<SharedBlock<SessionBlock>>,
    /// Set whenever a ticket was issued.
    pub frame_event: Arc<NamedEvent>,
    /// Set whenever [`SessionBlock::latched`] or
    /// [`SessionBlock::overlays_latched`] was raised.
    pub image_event: Arc<NamedEvent>,
    /// The limits in force.
    pub limits: AppLimits,
}

/// Textures allocated for a program.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SwapchainImages {
    /// NT handles in this process, one per image.  They belong to the
    /// compositor and are closed with the swapchain; whoever wants to keep
    /// or pass one on duplicates it.
    pub handles: Vec<u64>,
    /// `DXGI_FORMAT` the textures were created with.
    pub texture_format: u32,
}

/// Where an overlay belongs in the picture.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum OverlayLayer {
    /// Between the world and the dashboard, by
    /// [`OverlayState::sort_order`].
    #[default]
    Application,
    /// The dashboard and what belongs to it: on top of everything, and not
    /// darkened while the dashboard is open.
    Dashboard,
}

/// A new overlay.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OverlaySetup {
    /// Number of the overlay, unique among all sessions.
    pub id: u32,
    /// Session it belongs to.  It goes when the session does.
    pub session: u32,
    /// Unique key.
    pub key: String,
    /// Name for the user.
    pub name: String,
    /// Where it belongs.
    pub layer: OverlayLayer,
}

/// The picture on an overlay.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OverlayImage {
    /// Swapchain of the overlay's session.
    pub swapchain: u32,
    /// Image number.
    pub image: u32,
    /// Array slice.
    pub slice: u32,
    /// Value the session's fence reaches when it is drawn; 0 when it is.
    pub fence_value: u64,
    /// Number of the change, to be announced in
    /// [`SessionBlock::overlays_latched`] once it has taken effect and the
    /// image it replaced isn't read any more.
    pub update: u64,
}

/// A texture that always holds what an eye sees.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MirrorTexture {
    /// NT handle in this process.  It belongs to the compositor.
    pub handle: u64,
    /// `DXGI_FORMAT` the texture was created with.
    pub texture_format: u32,
    /// Width and height.
    pub size: [u32; 2],
}

/// How a session is doing.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct SessionActivity {
    /// New frames per second over the last second.
    pub fps: f32,
    /// Size of one eye's image as submitted, 0 until the first frame.
    pub render_size: [u32; 2],
}

/// A compositor.
pub trait CompositorApi: Send + Sync {
    /// LUID of the graphics adapter the textures are on, or what takes its place
    /// on Linux (`openvrx_vulkan::Card::number`).  `None` while there is no
    /// working graphics device.
    fn adapter_luid(&self) -> Option<u64>;

    /// The formats of [`openvrx_ipc::formats::FORMATS`] that the adapter
    /// shares with programs.  Empty while nobody knows.
    fn shareable_formats(&self) -> Vec<u32> {
        Vec::new()
    }

    /// What it is doing.
    fn status(&self) -> CompositorStatus;

    /// Apply the user's settings.
    fn configure(&self, config: &RuntimeConfig);

    /// A headset was connected, replaced, or is gone.  Also called when the
    /// geometry of its display changed.
    fn set_headset(&self, headset: Option<Headset>);

    /// Change the play area's boundary.
    fn set_boundary(&self, boundary: BoundaryShape);

    /// Admit a program.  Returns the NT handle (in this process) of the
    /// shared fence it signals; it is closed with the session.  [`NO_HANDLE`]
    /// when there is none for it.
    ///
    /// Tickets are issued from then on, whether or not there is a display,
    /// so that programs never hang; without one, or while the program isn't
    /// shown, they say that nothing needs to be rendered.
    fn open_session(&self, session: SessionSetup) -> Result<u64, ApiError>;

    /// A program left: forget its swapchains, overlays and frames.
    fn close_session(&self, session: u32);

    /// Change a session's limits.
    fn set_limits(&self, session: u32, limits: AppLimits);

    /// Which scene application is shown.  With none, the user stands in the
    /// default environment.
    fn show_scene(&self, session: Option<u32>);

    /// Lay a colour (red, green, blue and opacity, not multiplied with each
    /// other) over the world.  The session's present one turns into it over
    /// `seconds`, evenly.  That of a scene application counts while it is
    /// the one shown, that of an overlay program always.  Overlays and the
    /// dashboard are drawn on top.
    fn set_fade(&self, session: u32, color: [f32; 4], seconds: f32);

    /// Show the surroundings instead of a session's picture, or the picture
    /// again; the change takes `seconds`.
    fn show_surroundings(&self, session: u32, visible: bool, seconds: f32);

    /// Give a session surroundings of its own, shown wherever the user's
    /// would be while it is the scene application.  Images that were
    /// replaced may be destroyed at once; they are kept as long as they are
    /// shown.
    fn set_sky(&self, session: u32, sky: Option<Sky>) -> Result<(), ApiError>;

    /// The texture with what an eye (0 left, 1 right) sees: everything that
    /// is drawn, before the correction for the lenses.  From now on it is
    /// brought up to date at every refresh.
    fn open_mirror(&self, eye: u32) -> Result<MirrorTexture, ApiError>;

    /// Nobody looks at the mirror textures any more.
    fn close_mirrors(&self);

    /// Allocate textures for a session, under a number the caller chose.
    fn create_swapchain(&self, session: u32, swapchain: u32, request: &SwapchainRequest) -> Result<SwapchainImages, ApiError>;

    /// Free textures.  Images still being shown are kept until replaced.
    fn destroy_swapchain(&self, session: u32, swapchain: u32);

    /// Create an overlay.  It is invisible until [`Self::set_overlay`].
    fn create_overlay(&self, overlay: OverlaySetup);

    /// Change an overlay's appearance.
    fn set_overlay(&self, overlay: u32, state: OverlayState);

    /// Change the picture on an overlay.  The old one stays until the new
    /// one is drawn.
    fn set_overlay_image(&self, overlay: u32, image: OverlayImage) -> Result<(), ApiError>;

    /// Remove an overlay.  That also completes the changes of its picture.
    fn destroy_overlay(&self, overlay: u32);

    /// Frame rate and size of a session's frames.
    fn activity(&self, session: u32) -> SessionActivity;

    /// Display refreshes with `seq >= since`, oldest first, and the number
    /// to ask for next time.
    fn frame_timing(&self, since: u64) -> (Vec<RefreshTiming>, u64);

    /// Stop drawing and give the display back.  Nothing works afterwards.
    fn shutdown(&self);
}
