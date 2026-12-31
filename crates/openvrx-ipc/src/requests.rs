//! The requests of applications, and the answers to them.
//!
//! Everything is also reachable through [`crate::session`].

use serde::{Deserialize, Serialize};

use openvrx_core::components::HapticEvent;

use crate::overlay::{DashboardPage, KeyboardRequest, Notice, OpenKeyboard, OverlayDetail, OverlayInput, OverlayPurpose, OverlayState, PageOptions};
use crate::registered::{InstalledDriver, RegisteredApplication, SceneApplication};
use crate::room::{RoomDetail, Sky};
use crate::session::{AppLimits, DeviceDetail, DisplayDetail, RemoteHandle, SessionGrant, SessionRequest, SwapchainGrant, SwapchainRequest};
use crate::setting::SettingValue;

/// Requests of applications.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "op")]
pub enum AppRequest {
    /// Open this connection's session.  There can be one at a time; it ends
    /// with the connection.
    OpenSession(SessionRequest),
    /// Close this connection's session.  Afterwards another can be opened.
    CloseSession,
    /// Allocate textures.
    CreateSwapchain(SwapchainRequest),
    /// Free textures.  The compositor keeps showing a submitted image until
    /// another one replaces it.
    DestroySwapchain {
        /// Which.
        swapchain: u32,
    },
    /// Read a device's properties and component names.  Works without a
    /// session.
    GetDevice {
        /// OpenVR's device index.
        index: u32,
    },
    /// Read the headset's display.  Works without a session.
    GetDisplay,
    /// Read the limits a session of this program would have now.  Works
    /// without a session: OpenXR programs ask how large their images should
    /// be before they open one.
    GetLimits,
    /// Vibrate a device.
    TriggerHaptic {
        /// OpenVR's device index.
        index: u32,
        /// Index of the haptic component, `None` for the first one.
        component: Option<u32>,
        /// The vibration.
        event: HapticEvent,
    },
    /// Hand text to the driver of a device.  Only the two ends know what it
    /// means.  Works without a session.
    DebugRequest {
        /// OpenVR's device index.
        index: u32,
        /// The text.
        request: String,
    },
    /// List the drivers that are installed.  Works without a session.
    GetDrivers,

    /// Lay a colour over the world, under overlays and the dashboard.  That
    /// of a scene application counts while its world is shown, that of an
    /// overlay program always.
    SetFade {
        /// Red, green, blue and opacity, not multiplied with each other.
        color: [f32; 4],
        /// Time in which the present colour turns into this one.
        seconds: f32,
    },
    /// Show the surroundings instead of this program's picture, or its
    /// picture again.
    ShowSurroundings {
        /// Show them?
        visible: bool,
        /// Time the change takes.
        seconds: f32,
    },
    /// Give this program surroundings of its own, for as long as it is the
    /// one that draws the world.  The images may be freed once others have
    /// taken their place.
    SetSky {
        /// `None` for the user's surroundings.
        sky: Option<Sky>,
    },
    /// Ask for a texture that always holds what an eye sees.  It is kept up
    /// to date until the program closes its connection.  Works without a
    /// session.
    OpenMirror {
        /// 0 for the left eye, 1 for the right one.
        eye: u32,
    },

    /// Make the headset's current position the seated origin.
    ResetSeatedOrigin,
    /// Make the floor under the headset the standing origin, facing the way
    /// the user looks.  The boundary stays where it is.
    ResetStandingOrigin,
    /// Read the boundary of the play area.  Works without a session.
    GetBoundary,
    /// Read the whole room.  Works without a session.
    GetRoom,
    /// Change the room, for tools that calibrate it.
    SetRoom {
        /// The new one.
        room: RoomDetail,
        /// Keep it when OpenVRX ends.
        keep: bool,
    },

    /// Create an overlay.  Its key must be unique among all programs.
    CreateOverlay {
        /// Unique key.
        key: String,
        /// Name shown to the user.
        name: String,
        /// What it is for.
        #[serde(default)]
        purpose: OverlayPurpose,
    },
    /// Remove an overlay.
    DestroyOverlay {
        /// Which.
        overlay: u32,
    },
    /// Give an overlay another name.
    RenameOverlay {
        /// Which.
        overlay: u32,
        /// Name shown to the user.
        name: String,
    },
    /// Change an overlay's appearance.  The dashboard may place the pages and
    /// icons of other programs with it.
    SetOverlay {
        /// Which.
        overlay: u32,
        /// New appearance.
        state: OverlayState,
    },
    /// Show an image of a swapchain on an overlay.
    SetOverlayImage {
        /// Which overlay.
        overlay: u32,
        /// Swapchain of this session.
        swapchain: u32,
        /// Image number.
        image: u32,
        /// Array slice.
        slice: u32,
        /// Fence value that says the image is drawn (0: it already is).
        fence_value: u64,
        /// Running number of this request within the session, from 1; see
        /// [`crate::shared::SessionBlock::overlays_latched`].
        update: u64,
    },
    /// Tell what size an overlay has in the units of its mouse events.
    SetOverlayMouseScale {
        /// Which overlay.
        overlay: u32,
        /// Width and height.
        scale: [f32; 2],
    },
    /// Tell what an overlay wants of the pointer.
    SetOverlayInput {
        /// Which overlay.
        overlay: u32,
        /// What it wants.
        input: OverlayInput,
    },
    /// Tell what the dashboard should show around a page.
    SetPageOptions {
        /// The page.
        overlay: u32,
        /// What to show.
        options: PageOptions,
    },
    /// Find an overlay of any program by its key.  Works without a session.
    FindOverlay {
        /// Its key.
        key: String,
    },
    /// Read what is known about an overlay of any program.  Works without a
    /// session.
    GetOverlay {
        /// Which.
        overlay: u32,
    },
    /// List the overlays in the world that want the pointer and can be seen.
    /// Only OpenVRX's own programs may.
    GetPointerTargets,
    /// Pass an event to the program an overlay belongs to.  Only OpenVRX's
    /// own programs may; it is how the dashboard hands on the mouse.
    SendOverlayEvent {
        /// Which overlay.
        overlay: u32,
        /// `EVREventType`.
        kind: u32,
        /// Event-specific data.
        data: [u32; 8],
    },

    /// List the pages other programs add to the dashboard.
    GetDashboardPages,
    /// Open or close the dashboard.
    ShowDashboard {
        /// Open it?
        visible: bool,
        /// Page to show, an overlay of any program.
        #[serde(default)]
        page: Option<u32>,
    },
    /// The dashboard needs the controllers although it is closed, for
    /// overlays in the world: the scene application gets no input meanwhile.
    /// Only OpenVRX's own programs may.
    CaptureInput {
        /// It does.
        captured: bool,
    },
    /// The dashboard needs single inputs of the controllers for something in
    /// the world, while the scene application goes on: to that they are at
    /// rest meanwhile.  Replaces what this program has said before; a device
    /// that isn't named is given back whole.
    ///
    /// It ends by itself when the dashboard opens, when a device goes and with
    /// this program's connection.  While the dashboard is open nothing can be
    /// taken: no input is for the scene application then.  What is taken of
    /// the other devices counts even when one isn't there, which is an error.
    /// Only OpenVRX's own programs may.
    TakeInputs {
        /// OpenVR's device indices, and a bit for each of the components to
        /// take ([`crate::shared::component_bit`]).
        taken: Vec<(u32, u64)>,
    },
    /// Ask the user for text.  There is one keyboard for all programs, and
    /// while it is open the scene application gets no input.
    ShowKeyboard(KeyboardRequest),
    /// Put this program's keyboard somewhere else.
    PlaceKeyboard {
        /// Row-major 3x4 in the standing space.
        transform: [[f32; 4]; 3],
    },
    /// Close this program's keyboard.
    HideKeyboard,
    /// Read what was typed on this program's keyboard, also after it closed.
    GetKeyboardText,
    /// Which keyboard to show.  Only OpenVRX's own programs may ask, type on
    /// it and close it.
    GetKeyboard,
    /// The user typed.
    TypeOnKeyboard {
        /// What the key stands for.
        typed: String,
        /// The whole text now.
        text: String,
    },
    /// The user closed the keyboard.
    CloseKeyboard {
        /// The text is finished, not given up.
        done: bool,
    },
    /// Show the user a short message.
    Notify {
        /// The message.
        text: String,
        /// Overlay of this program it is about.
        #[serde(default)]
        overlay: Option<u32>,
        /// It stays until it is removed.
        #[serde(default)]
        lasting: bool,
        /// Number that goes with every event about it.
        #[serde(default)]
        user_value: u64,
    },
    /// Remove a notice: the program its own, the dashboard any.
    RemoveNotice {
        /// Which.
        notice: u32,
    },
    /// List the notices.  Only OpenVRX's own programs may.
    GetNotices,

    /// Read a setting.  Works without a session, like everything below.
    GetSetting {
        /// Its section.
        section: String,
        /// Its name.
        key: String,
    },
    /// Change a setting.
    SetSetting {
        /// Its section.
        section: String,
        /// Its name.
        key: String,
        /// The new value.
        value: SettingValue,
    },
    /// Take changes back, so that defaults count again.
    RemoveSetting {
        /// The section.
        section: String,
        /// The setting; `None` for the whole section.
        key: Option<String>,
    },
    /// List the applications that are registered.
    GetRegisteredApplications,
    /// Register the applications a manifest describes.
    AddManifest {
        /// Full path of the `.vrmanifest`.
        path: String,
        /// Only until OpenVRX ends.
        temporary: bool,
    },
    /// Forget the applications of a manifest.
    RemoveManifest {
        /// Full path of the `.vrmanifest`.
        path: String,
    },
    /// Say which application a process is.
    IdentifyApplication {
        /// The process.
        pid: u32,
        /// The application's key.
        key: String,
    },
    /// Start an application with OpenVRX, or don't any more.
    SetAutoLaunch {
        /// The application's key.
        key: String,
        /// Start it?
        enabled: bool,
    },
    /// Start a registered application.
    LaunchRegistered {
        /// Its key, or that of a template.
        key: String,
        /// For a template: the key of what is started.
        #[serde(default)]
        instance: Option<String>,
        /// Properties that replace those of the manifest, by the names a
        /// manifest has for them.
        #[serde(default)]
        overrides: Vec<(String, String)>,
        /// Arguments after the manifest's.
        #[serde(default)]
        arguments: String,
    },
    /// Which program draws the world.
    GetSceneApplication,
    /// The program knows that it is to quit and needs time for it (OpenVR's
    /// `AcknowledgeQuit_*`).
    QuitAcknowledged {
        /// It asks the user something first.
        asks_user: bool,
    },
}

/// Answers to [`AppRequest`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "op")]
pub enum AppResponse {
    /// The session is open.
    Session(SessionGrant),
    /// The textures exist.
    Swapchain(SwapchainGrant),
    /// The device, if the index is in use.
    Device {
        /// What is known about it.
        device: Option<DeviceDetail>,
    },
    /// The display, if a headset is connected.
    Display {
        /// What is known about it.
        display: Option<DisplayDetail>,
    },
    /// The limits.
    Limits(AppLimits),
    /// The texture with what an eye sees.
    Mirror {
        /// NT handle of a shared Direct3D 11 texture.
        image: RemoteHandle,
        /// `DXGI_FORMAT` it was created with.
        texture_format: u32,
        /// Width and height.
        size: [u32; 2],
    },
    /// The overlay exists.
    Overlay {
        /// Its number.
        overlay: u32,
    },
    /// What is known about an overlay.
    OverlayDetail(OverlayDetail),
    /// Overlays the pointer can be used on.
    PointerTargets {
        /// One entry per overlay, the topmost last.
        overlays: Vec<OverlayDetail>,
    },
    /// Pages of the dashboard.
    DashboardPages {
        /// One entry per page, in the order they were made.
        pages: Vec<DashboardPage>,
    },
    /// The keyboard that is to be shown.
    Keyboard {
        /// `None` when nobody wants one.
        keyboard: Option<OpenKeyboard>,
    },
    /// Text.
    Text {
        /// The text.
        text: String,
    },
    /// The notice exists.
    Notice {
        /// Its number.
        notice: u32,
    },
    /// The notices.
    Notices {
        /// Oldest first.
        notices: Vec<Notice>,
    },
    /// The boundary.
    Boundary {
        /// Its corners on the floor, as x and z from the standing origin,
        /// counter-clockwise; empty when none was drawn.
        corners: Vec<[f32; 2]>,
    },
    /// The room.
    Room {
        /// The room.
        room: RoomDetail,
    },
    /// A setting.
    Setting {
        /// Its value; `None` when it has none and no default either.
        value: Option<SettingValue>,
    },
    /// The applications that are registered.
    RegisteredApplications {
        /// One entry per application.
        applications: Vec<RegisteredApplication>,
    },
    /// The drivers that are installed.
    Drivers {
        /// One entry per driver.
        drivers: Vec<InstalledDriver>,
    },
    /// An application was started.
    Launched {
        /// Its process, when there is one already.
        pid: Option<u32>,
    },
    /// The program that draws the world.
    SceneApplication(SceneApplication),
    /// Done.
    Done,
    /// It could not be done.
    Failed {
        /// Which kind of failure.
        code: AppErrorCode,
        /// For the log.
        message: String,
    },
}

/// Why a request of an application failed, for the API's own error codes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AppErrorCode {
    /// There is no session on this connection.
    NoSession,
    /// No headset is connected.
    NoHeadset,
    /// The compositor isn't running.
    NoCompositor,
    /// The compositor can't share textures of this kind.
    UnsupportedFormat,
    /// Something named in the request doesn't exist.
    NotFound,
    /// The name is taken, or somebody else has it.
    AlreadyExists,
    /// The request makes no sense.
    Invalid,
    /// The program may not do that.
    NotAllowed,
    /// This runtime doesn't implement it.
    NotImplemented,
    /// Something broke; the message says what.
    Internal,
}

impl AppResponse {
    /// A failure.
    pub fn failed(code: AppErrorCode, message: impl Into<String>) -> Self {
        AppResponse::Failed { code, message: message.into() }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn survives(request: AppRequest) -> String {
        let text = serde_json::to_string(&request).unwrap();
        assert_eq!(serde_json::from_str::<AppRequest>(&text).unwrap(), request, "{text}");
        text
    }

    #[test]
    fn messages_survive_json() {
        assert_eq!(survives(AppRequest::GetKeyboardText), r#"{"op":"get_keyboard_text"}"#);
        survives(AppRequest::ShowKeyboard(KeyboardRequest { text: "Grüße \"x\"".into(), user_value: u64::MAX, ..Default::default() }));
        survives(AppRequest::SetSetting { section: "steamvr".into(), key: "supersampleScale".into(), value: SettingValue::Float(1.0) });
        survives(AppRequest::LaunchRegistered {
            key: "template".into(),
            instance: Some("instance".into()),
            overrides: vec![("binary_path_windows".into(), r"C:\a b\c.exe".into())],
            arguments: "-x \"y\"".into(),
        });
        survives(AppRequest::SetRoom { room: RoomDetail { boundary: vec![[1.0, 2.0]], ..Default::default() }, keep: true });
        survives(AppRequest::TakeInputs { taken: vec![(1, u64::MAX), (2, 1 << 63)] });

        let answer = AppResponse::SceneApplication(SceneApplication::default());
        let text = serde_json::to_string(&answer).unwrap();
        assert_eq!(serde_json::from_str::<AppResponse>(&text).unwrap(), answer, "{text}");
        let answer = AppResponse::Setting { value: None };
        let text = serde_json::to_string(&answer).unwrap();
        assert_eq!(serde_json::from_str::<AppResponse>(&text).unwrap(), answer, "{text}");
    }
}
