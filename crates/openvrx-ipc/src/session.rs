//! What applications ask of the runtime.
//!
//! An application (through the OpenVR or OpenXR library) talks to the daemon
//! on two levels:
//!
//! * the messages here, over the pipe: opening a session, allocating
//!   swapchains, reading device properties, vibrating a controller.  They are
//!   rare, so being JSON doesn't matter; and
//! * [`crate::shared`], shared memory, for what happens every frame: poses,
//!   input, frame timing and submitted layers.
//!
//! The compositor allocates every texture and hands out handles, so nothing
//! an application does can make the compositor lose an image it is showing,
//! and an application that crashes leaks nothing.

use serde::{Deserialize, Serialize};

use openvrx_core::components::ComponentInfo;
use openvrx_core::display::DisplayGeometry;
use openvrx_core::properties::PropertyStore;

pub use crate::overlay::*;
pub use crate::registered::{InstalledDriver, RegisteredApplication, SceneApplication, SceneState};
pub use crate::requests::{AppErrorCode, AppRequest, AppResponse};
pub use crate::room::{RoomDetail, RoomOrigin, Sky, SkyImage, SkyLayout};
pub use crate::setting::SettingValue;

/// The API a program uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AppApi {
    /// `openvr_api.dll`.
    OpenVr,
    /// The OpenXR loader.
    OpenXr,
    /// OpenVRX's own client library.
    Native,
}

/// What a program is in VR terms.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AppKind {
    /// Draws the world.  One at a time has the user's attention.
    Scene,
    /// Draws panels over whatever scene is running.
    Overlay,
    /// Reads devices, draws nothing, and doesn't start the runtime.
    Background,
    /// Configures things; draws nothing.
    Utility,
}

/// A program introducing itself.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SessionRequest {
    /// The API it uses.
    pub api: AppApi,
    /// What it is.
    pub kind: AppKind,
    /// Name to show the user.
    pub name: String,
    /// Full path of its executable.
    pub executable: String,
    /// Key its profile is stored under (`steam.app.620980`, or the
    /// executable's name).
    pub app_key: String,
}

/// The limits that apply to one program: its own profile's, else the global
/// settings'.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct AppLimits {
    /// Render resolution as a fraction of the recommended one.
    pub render_scale: f32,
    /// Size of the world; 1 is natural, 2 twice as large.
    pub world_scale: f32,
    /// Part of the lenses' view that is drawn, 0.3 to 1.
    pub field_of_view: f32,
    /// Most frames per second, 0 for no limit.
    pub frame_rate_cap: f32,
    /// Fill in missing frames from motion between the last two.
    pub motion_smoothing: bool,
    /// The program draws every second frame, and motion smoothing the others.
    #[serde(default)]
    pub smoothing_half_rate: bool,
    /// Turn late frames to the newest head rotation.
    pub asynchronous_reprojection: bool,
    /// Strength of fixed foveated rendering, 0 (off) to 1.
    #[serde(default)]
    pub fixed_foveated: f32,
}

impl Default for AppLimits {
    fn default() -> Self {
        Self {
            render_scale: 1.0,
            world_scale: 1.0,
            field_of_view: 1.0,
            frame_rate_cap: 0.0,
            motion_smoothing: false,
            smoothing_half_rate: false,
            asynchronous_reprojection: true,
            fixed_foveated: 0.0,
        }
    }
}

/// A handle of the system, and the process whose handle it is.
///
/// The daemon duplicates handles into the application where it may; if it
/// may not (the application runs as administrator), it names itself and the
/// application fetches the handle.
///
/// On Linux the process is always the daemon, and the number is one to fetch
/// a file descriptor with (`openvrx_ipc::descriptors`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteHandle {
    /// Process the handle is valid in.
    pub pid: u32,
    /// The handle.
    pub handle: u64,
}

/// An opened session.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SessionGrant {
    /// Number of the session, for later requests.
    pub session: u32,
    /// Name of the shared memory holding a [`crate::shared::SessionBlock`].
    pub block: String,
    /// Name of the event that is set when a new frame may start.
    pub frame_event: String,
    /// Name of the event that is set when the compositor has let go of
    /// images, so that they can be drawn into again.
    pub image_event: String,
    /// Limits in force when the session was opened.  Changes are published
    /// in the session block.
    pub limits: AppLimits,
    /// Shared GPU fence the application signals when a submitted frame is
    /// drawn.  `None` when there is no compositor (no display yet).
    pub fence: Option<RemoteHandle>,
}

/// [`SwapchainRequest::usage`]: unordered access from shaders.
pub const USAGE_UNORDERED: u32 = 1;
/// [`SwapchainRequest::usage`]: allocate the whole chain of mip levels.  Only
/// the first `mip_count` of them are used; the others hold nothing and must
/// not be sampled.
///
/// Vulkan and OpenGL need this for textures with several slices.  Where a
/// slice begins depends on the levels of the one before it, and for a chain
/// that ends early NVIDIA's drivers disagree about that with Direct3D 11: a
/// program would draw into the wrong place (measured with driver 610.88).
pub const USAGE_ALL_MIPS: u32 = 2;

/// Images for what an application draws at every refresh.  One is on the
/// display, one or two are finished or being drawn by the graphics card, and
/// one is free, so that the application never waits for one while its frames
/// are planned up to three refreshes ahead.
pub const FRAME_IMAGES: u32 = 4;

/// Textures an application wants.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct SwapchainRequest {
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
    /// Array slices (2 to keep both eyes in one texture).
    pub array_size: u32,
    /// Mip levels, at least 1.
    pub mip_count: u32,
    /// `DXGI_FORMAT` number, one of [`crate::formats::FORMATS`].  Colour
    /// formats may be given with or without `_SRGB`; the textures are made so
    /// that both views work.
    pub format: u32,
    /// `USAGE_*` flags beyond drawing and sampling.
    pub usage: u32,
    /// Number of images: [`FRAME_IMAGES`] for frames, 1 for what never
    /// changes, 3 for the rest.
    pub images: u32,
}

impl SwapchainRequest {
    /// Three images without anything special.
    pub fn new(width: u32, height: u32, array_size: u32, format: u32) -> Self {
        Self { width, height, array_size, mip_count: 1, format, usage: 0, images: 3 }
    }
}

/// Textures the compositor allocated.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SwapchainGrant {
    /// Number of the swapchain within the session; never reused.
    pub swapchain: u32,
    /// The images, as NT handles of shared Direct3D 11 textures.
    pub images: Vec<RemoteHandle>,
    /// `DXGI_FORMAT` the textures were created with (often typeless).
    pub texture_format: u32,
}

/// Everything about a device that doesn't change every frame.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DeviceDetail {
    /// OpenVR's device index.
    pub index: u32,
    /// Value of the device's property generation these were read at.
    pub property_generation: u32,
    /// Properties.
    pub properties: PropertyStore,
    /// Components in the order of their values in shared memory.
    pub components: Vec<ComponentInfo>,
}

/// The headset's display, for applications.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DisplayDetail {
    /// OpenVR's index of the headset.
    pub index: u32,
    /// Geometry of the display.
    pub geometry: DisplayGeometry,
    /// LUID of the graphics adapter the compositor runs on; applications
    /// must use the same one.
    pub adapter_luid: Option<u64>,
    /// The formats of [`FORMATS`](crate::formats::FORMATS) that this adapter
    /// shares between programs.  Empty: nobody knows.
    #[serde(default)]
    pub formats: Vec<u32>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn messages_survive_json() {
        let request = AppRequest::OpenSession(SessionRequest {
            api: AppApi::OpenXr,
            kind: AppKind::Scene,
            name: "hello_xr".into(),
            executable: r"C:\xr\hello_xr.exe".into(),
            app_key: "hello_xr.exe".into(),
        });
        let text = serde_json::to_string(&request).unwrap();
        assert!(text.contains(r#""op":"open_session""#), "{text}");
        assert_eq!(serde_json::from_str::<AppRequest>(&text).unwrap(), request);

        let overlay = AppRequest::SetOverlay { overlay: 3, state: OverlayState::default() };
        let text = serde_json::to_string(&overlay).unwrap();
        assert_eq!(serde_json::from_str::<AppRequest>(&text).unwrap(), overlay);

        let failed = AppResponse::failed(AppErrorCode::NoHeadset, "no headset is connected");
        let text = serde_json::to_string(&failed).unwrap();
        assert!(text.contains("no_headset"), "{text}");
        assert_eq!(serde_json::from_str::<AppResponse>(&text).unwrap(), failed);
    }
}
