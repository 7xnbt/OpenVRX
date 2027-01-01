//! `IVRCompositor`: the frame loop, and everything around it.
//!
//! * [`frames`]: poses to draw with, and the pictures drawn for them.
//! * [`timing`]: what became of the pictures.
//! * [`mirror`]: textures with what the eyes see.

mod frames;
#[cfg(windows)]
mod mirror;
#[cfg(not(windows))]
#[path = "no_mirror.rs"]
mod mirror;
pub mod timing;

use std::ffi::{c_char, c_void, CStr};
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use openvrx_client::graphics::vulkan::Vulkan;
use openvrx_client::space::Space;
use openvrx_ipc::room::{Sky, SkyImage, SkyLayout};
use openvrx_ipc::session::{AppRequest, SceneState};
use openvrx_ipc::shared::{LAYER_FLIPPED, LIMIT_MOTION_SMOOTHING};

use crate::abi::{error_codes, method, method_returning_struct, In, Method, Out, Text};
use crate::interfaces::system;
use crate::program::{lock, ApplicationType, Program};
use crate::textures::{Canvas, Problem, Slice};
use crate::types::{Color, Matrix34, Texture, TextureBounds, TrackedPose};

/// The methods.
pub const METHODS: &[Method] = &[
    // The frame loop.
    method("SetTrackingSpace", set_tracking_space),
    method("GetTrackingSpace", get_tracking_space),
    method("WaitGetPoses", frames::wait_get_poses),
    method("GetLastPoses", frames::get_last_poses),
    method("GetLastPoseForTrackedDeviceIndex", frames::get_last_pose_for_tracked_device_index),
    method("GetLastPosePredictionIDs", frames::get_last_pose_prediction_ids),
    method("GetPosesForFrame", frames::get_poses_for_frame),
    method("Submit", frames::submit),
    method("SubmitWithArrayIndex", frames::submit_with_array_index),
    method("GetSubmitTexture", get_submit_texture),
    method("ClearLastSubmittedFrame", clear_last_submitted_frame),
    method("PostPresentHandoff", post_present_handoff),
    method("SetExplicitTimingMode", set_explicit_timing_mode),
    method("SubmitExplicitTimingData", submit_explicit_timing_data),
    method("SuspendRendering", suspend_rendering),
    method("ForceInterleavedReprojectionOn", force_interleaved_reprojection_on),
    // What became of the pictures.
    method("GetFrameTiming", timing::get_frame_timing),
    method("GetFrameTimings", timing::get_frame_timings),
    method("GetFrameTimeRemaining", timing::get_frame_time_remaining),
    method("GetCumulativeStats", timing::get_cumulative_stats),
    method("GetCompositorBenchmarkResults", get_compositor_benchmark_results),
    // What else is shown.
    method("FadeToColor", fade_to_color),
    method_returning_struct("GetCurrentFadeColor", get_current_fade_color),
    method("FadeGrid", fade_grid),
    method("GetCurrentGridAlpha", get_current_grid_alpha),
    method("SetSkyboxOverride", set_skybox_override),
    method("ClearSkyboxOverride", clear_skybox_override),
    method("SetStageOverride_Async", set_stage_override_async),
    method("ClearStageOverride", clear_stage_override),
    // Who is shown.
    method("GetCurrentSceneFocusProcess", get_current_scene_focus_process),
    method("GetLastFrameRenderer", get_last_frame_renderer),
    method("CanRenderScene", can_render_scene),
    method("IsCurrentSceneFocusAppLoading", is_current_scene_focus_app_loading),
    method("ShouldAppRenderWithLowResources", should_app_render_with_low_resources),
    // Textures with what the eyes see.
    method("GetMirrorTextureD3D11", mirror::get_mirror_texture_d3d11),
    method("ReleaseMirrorTextureD3D11", mirror::release_mirror_texture_d3d11),
    method("GetMirrorTextureGL", mirror::get_mirror_texture_gl),
    method("ReleaseSharedGLTexture", mirror::release_shared_gl_texture),
    method("LockGLSharedTextureForAccess", mirror::lock_gl_shared_texture_for_access),
    method("UnlockGLSharedTextureForAccess", mirror::unlock_gl_shared_texture_for_access),
    // What programs have to know about the compositor.
    method("GetVulkanInstanceExtensionsRequired", get_vulkan_instance_extensions_required),
    method("GetVulkanDeviceExtensionsRequired", get_vulkan_device_extensions_required),
    method("IsMotionSmoothingEnabled", is_motion_smoothing_enabled),
    method("IsMotionSmoothingSupported", is_motion_smoothing_supported),
    method("IsFullscreen", is_fullscreen),
    // Left over from the time when the compositor had a window.  They do
    // nothing in SteamVR either.
    method("CompositorBringToFront", nothing),
    method("CompositorGoToBack", nothing),
    method("CompositorQuit", nothing),
    method("ShowMirrorWindow", nothing),
    method("HideMirrorWindow", nothing),
    method("IsMirrorWindowVisible", is_mirror_window_visible),
    method("CompositorDumpImages", compositor_dump_images),
    method("ForceReconnectProcess", nothing),
];

error_codes! {
    /// Why something doesn't work (`EVRCompositorError`).
    pub struct CompositorError, failed = REQUEST_FAILED {
        /// It does.
        NONE = 0,
        /// It doesn't; the log says why.
        REQUEST_FAILED = 1,
        /// Another program draws the world.
        DO_NOT_HAVE_FOCUS = 101,
        /// The texture isn't one.
        INVALID_TEXTURE = 102,
        /// Only scene applications may do that.
        IS_NOT_SCENE_APPLICATION = 103,
        /// The texture is on another graphics card.
        TEXTURE_IS_ON_WRONG_DEVICE = 104,
        /// The compositor has no textures of this format.
        TEXTURE_USES_UNSUPPORTED_FORMAT = 105,
        /// The texture can't be passed on.
        SHARED_TEXTURES_NOT_SUPPORTED = 106,
        /// There is no such device.
        INDEX_OUT_OF_RANGE = 107,
        /// This eye has a picture already.
        ALREADY_SUBMITTED = 108,
        /// They leave nothing of the texture.
        INVALID_BOUNDS = 109,
    }
}

impl From<&Problem> for CompositorError {
    fn from(problem: &Problem) -> Self {
        match problem {
            Problem::Missing(_) => Self::INVALID_TEXTURE,
            Problem::WrongDevice => Self::TEXTURE_IS_ON_WRONG_DEVICE,
            Problem::Format(_) => Self::TEXTURE_USES_UNSUPPORTED_FORMAT,
            #[cfg(target_os = "linux")]
            Problem::VulkanFormat(_) => Self::TEXTURE_USES_UNSUPPORTED_FORMAT,
            Problem::NotShared(_) => Self::SHARED_TEXTURES_NOT_SUPPORTED,
            Problem::Unsupported(_) | Problem::Busy => Self::REQUEST_FAILED,
        }
    }
}

/// What has to be remembered.
pub struct State {
    origin: AtomicI32,
    timing_mode: AtomicI32,
    /// The program wants to draw nothing for now.
    suspended: AtomicBool,
    /// It wants the compositor to fill in every other picture.
    every_other: AtomicBool,
    /// Its last picture was taken away, until there is a new one.
    cleared: AtomicBool,
    frames: frames::Frames,
    fade: Mutex<Change<4>>,
    background: Mutex<Change<4>>,
    /// Whether it covers its picture with the surroundings.
    cover: Mutex<Change<1>>,
    /// Its own surroundings.
    sky: Mutex<Vec<Canvas>>,
    #[cfg(windows)]
    mirrors: mirror::Mirrors,
}

impl Default for State {
    fn default() -> Self {
        Self {
            // Standing.
            origin: AtomicI32::new(1),
            timing_mode: AtomicI32::new(0),
            suspended: AtomicBool::new(false),
            every_other: AtomicBool::new(false),
            cleared: AtomicBool::new(false),
            frames: frames::Frames::default(),
            fade: Mutex::default(),
            background: Mutex::default(),
            cover: Mutex::default(),
            sky: Mutex::default(),
            #[cfg(windows)]
            mirrors: mirror::Mirrors::default(),
        }
    }
}

/// Where a device is in the picture that the program draws now: the moment
/// that `WaitGetPoses` told it about last.
pub(crate) fn pose_for_next_frame(program: &Program, device: u32, space: Space) -> TrackedPose {
    program.states.compositor.frames.pose(program, device, space)
}

impl State {
    /// The origin the program wants its poses from.
    pub fn space(&self) -> Space {
        system::space(self.origin.load(Ordering::Acquire))
    }

    /// The program has the surroundings shown instead of its picture.
    fn covers_itself(&self) -> bool {
        lock(&self.cover).to[0] > 0.0
    }
}

/// Numbers that turn into others evenly.
#[derive(Debug, Clone, Copy)]
struct Change<const N: usize> {
    from: [f32; N],
    to: [f32; N],
    since: Option<Instant>,
    time: Duration,
}

impl<const N: usize> Default for Change<N> {
    fn default() -> Self {
        Self { from: [0.0; N], to: [0.0; N], since: None, time: Duration::ZERO }
    }
}

impl<const N: usize> Change<N> {
    /// How far it is.
    fn present(&self) -> [f32; N] {
        let part = match self.since {
            Some(since) if !self.time.is_zero() => (since.elapsed().as_secs_f32() / self.time.as_secs_f32()).min(1.0),
            _ => 1.0,
        };
        std::array::from_fn(|i| self.from[i] + (self.to[i] - self.from[i]) * part)
    }

    /// From now on it goes somewhere else.
    fn head_for(&mut self, to: [f32; N], seconds: f32) {
        *self = Self { from: self.present(), to, since: Some(Instant::now()), time: Duration::from_secs_f32(seconds) };
    }
}

/// Longest time a fade may take; the runtime refuses longer ones.
const LONGEST_FADE_S: f32 = 600.0;

/// A time that a program passes; nonsense is no time at all.
fn sensible(seconds: f32) -> f32 {
    if seconds.is_finite() { seconds.clamp(0.0, LONGEST_FADE_S) } else { 0.0 }
}

/// Ask the runtime for something whose outcome doesn't matter to the program.
fn tell(program: &Program, request: AppRequest) {
    if let Err(error) = program.link().tell(request) {
        tracing::warn!("the runtime didn't do what the program wants: {error}");
    }
}

// ------------------------------------------------------------- The frame loop

fn set_tracking_space(program: &Program, origin: i32) {
    if (0..=2).contains(&origin) {
        program.states.compositor.origin.store(origin, Ordering::Release);
    } else {
        tracing::warn!(origin, "the program wants its poses from an origin that OpenVR doesn't have");
    }
}

fn get_tracking_space(program: &Program) -> i32 {
    program.states.compositor.origin.load(Ordering::Acquire)
}

/// A texture of the compositor's to draw into.  Programs that don't get one
/// use `Submit`, which copies.
fn get_submit_texture(
    _: &Program,
    _out: *mut Texture,
    needs_flush: Out<bool>,
    _usage: i32,
    _texture: In<Texture>,
    _bounds: In<TextureBounds>,
    _flags: i32,
) -> CompositorError {
    tracing::debug!("the program wants a texture of the compositor's, which it can't have");
    needs_flush.write(false);
    CompositorError::REQUEST_FAILED
}

fn clear_last_submitted_frame(program: &Program) {
    if program.application_type() == ApplicationType::Scene {
        program.states.compositor.cleared.store(true, Ordering::Release);
        tell(program, AppRequest::ShowSurroundings { visible: true, seconds: 0.0 });
    }
}

/// Pictures are on their way with the second `Submit` already.
fn post_present_handoff(_: &Program) {}

/// There is nothing to wait for that depends on it: OpenVRX touches the
/// program's graphics device in `Submit` only, whatever the mode.
fn set_explicit_timing_mode(program: &Program, mode: i32) {
    program.states.compositor.timing_mode.store(mode, Ordering::Release);
}

fn submit_explicit_timing_data(program: &Program) -> CompositorError {
    match program.states.compositor.timing_mode.load(Ordering::Acquire) {
        0 => CompositorError::REQUEST_FAILED,
        _ => CompositorError::NONE,
    }
}

fn suspend_rendering(program: &Program, suspend: bool) {
    program.states.compositor.suspended.store(suspend, Ordering::Release);
}

fn force_interleaved_reprojection_on(program: &Program, force: bool) {
    program.states.compositor.every_other.store(force, Ordering::Release);
}

fn get_compositor_benchmark_results(_: &Program, _results: *mut c_void, _size: u32) -> bool {
    false
}

// -------------------------------------------------------- What else is shown

fn fade_to_color(program: &Program, seconds: f32, red: f32, green: f32, blue: f32, alpha: f32, background: bool) {
    let state = &program.states.compositor;
    let (seconds, color) = (sensible(seconds), [red, green, blue, alpha].map(|c| if c.is_finite() { c.clamp(0.0, 1.0) } else { 0.0 }));
    if background {
        tracing::info!(?color, "the program fades only the background, which OpenVRX doesn't show");
        lock(&state.background).head_for(color, seconds);
        return;
    }
    lock(&state.fade).head_for(color, seconds);
    tell(program, AppRequest::SetFade { color, seconds });
}

fn get_current_fade_color(program: &Program, background: bool) -> Color {
    let state = &program.states.compositor;
    Color(lock(if background { &state.background } else { &state.fade }).present())
}

fn fade_grid(program: &Program, seconds: f32, visible: bool) {
    let seconds = sensible(seconds);
    lock(&program.states.compositor.cover).head_for([f32::from(u8::from(visible))], seconds);
    tell(program, AppRequest::ShowSurroundings { visible, seconds });
}

/// How much of the surroundings can be seen.
fn get_current_grid_alpha(program: &Program) -> f32 {
    let state = &program.states.compositor;
    let draws = match program.application_type() {
        ApplicationType::Scene => state.frames.has_shown_something() && !state.cleared.load(Ordering::Acquire),
        _ => program.scene_application().state == SceneState::Running,
    };
    if draws { lock(&state.cover).present()[0] } else { 1.0 }
}

fn set_skybox_override(program: &Program, textures: In<Texture>, count: u32) -> CompositorError {
    if program.application_type() != ApplicationType::Scene {
        return CompositorError::IS_NOT_SCENE_APPLICATION;
    }
    let layout = match count {
        1 => SkyLayout::Panorama,
        2 => SkyLayout::StereoPanorama,
        6 => SkyLayout::Cube,
        _ => return CompositorError::REQUEST_FAILED,
    };
    match show_sky(program, layout, &textures.read_all(count as usize)) {
        Ok(()) => CompositorError::NONE,
        Err(problem) => {
            tracing::error!(?layout, "the program's surroundings can't be shown: {problem}");
            CompositorError::from(&problem)
        }
    }
}

fn show_sky(program: &Program, layout: SkyLayout, textures: &[Texture]) -> Result<(), Problem> {
    let shared = |error: openvrx_client::ClientError| Problem::NotShared(error.to_string());
    let session = program.session().ok_or_else(|| Problem::NotShared("the program has no session".into()))?;
    let (mut canvases, mut sky) = (Vec::new(), Sky { layout, images: Vec::new(), fence_value: 0 });
    let mut device = None;
    for texture in textures {
        // SAFETY: that is what the program promises.
        let given = unsafe { program.textures.look_at(program, &session, texture, 0, Slice::Number(0)) }?;
        let mut canvas = Canvas::still();
        let painted = canvas.paint(&session, &given, &TextureBounds::default())?;
        if painted.layer_flags & LAYER_FLIPPED != 0 {
            tracing::warn!("surroundings from OpenGL are shown upside down");
        }
        sky.images.push(SkyImage { swapchain: painted.image.swapchain, image: painted.image.image, slice: painted.image.slice });
        device = Some(painted.device);
        canvases.push(canvas);
    }
    let device = device.ok_or_else(|| Problem::Missing("the program passed nothing".into()))?;
    sky.fence_value = session.signal(device.graphics()).map_err(shared)?;
    program.link().app(AppRequest::SetSky { sky: Some(sky) }).map_err(shared)?;
    // Only now the old ones may go.
    *lock(&program.states.compositor.sky) = canvases;
    Ok(())
}

fn clear_skybox_override(program: &Program) {
    if let Err(error) = program.link().app(AppRequest::SetSky { sky: None }) {
        tracing::debug!("the user's surroundings didn't come back: {error}");
    }
    lock(&program.states.compositor.sky).clear();
}

/// A model as the surroundings.
fn set_stage_override_async(_: &Program, model: Text, _transform: In<Matrix34>) -> CompositorError {
    tracing::warn!(model = model.or_empty(), "models as surroundings aren't supported");
    CompositorError::REQUEST_FAILED
}

fn clear_stage_override(_: &Program) {}

// -------------------------------------------------------------- Who is shown

fn get_current_scene_focus_process(program: &Program) -> u32 {
    program.scene_application().pid
}

/// The compositor draws itself when there is nobody.
fn get_last_frame_renderer(program: &Program) -> u32 {
    let scene = program.scene_application();
    if scene.state == SceneState::Running { scene.pid } else { 0 }
}

/// Nobody else draws the world.  Some programs ask before every picture.
fn can_render_scene(program: &Program) -> bool {
    match program.session().filter(|_| program.application_type() == ApplicationType::Scene) {
        Some(session) => frames::has_focus(program, &session),
        None => program.scene_application().pid == 0,
    }
}

fn is_current_scene_focus_app_loading(program: &Program) -> bool {
    let state = &program.states.compositor;
    match program.application_type() {
        // SteamVR takes covering itself as the sign of it, too.
        ApplicationType::Scene => state.covers_itself() || !state.frames.has_shown_something(),
        _ => program.scene_application().state == SceneState::Starting,
    }
}

/// Nobody sees what it draws.
fn should_app_render_with_low_resources(program: &Program) -> bool {
    program.session().is_some_and(|session| program.application_type() == ApplicationType::Scene && !frames::has_focus(program, &session))
}

// --------------------------------------------- What programs have to know

fn list(names: &[&CStr], out: Out<c_char>, room: u32) -> u32 {
    let names: Vec<_> = names.iter().map(|name| name.to_string_lossy()).collect();
    out.write_text(&names.join(" "), room)
}

fn get_vulkan_instance_extensions_required(_: &Program, out: Out<c_char>, room: u32) -> u32 {
    list(Vulkan::instance_extensions(), out, room)
}

fn get_vulkan_device_extensions_required(_: &Program, _card: *mut c_void, out: Out<c_char>, room: u32) -> u32 {
    list(Vulkan::device_extensions(), out, room)
}

/// Whether the compositor guesses how what is in this program's frames moves on.
fn is_motion_smoothing_enabled(program: &Program) -> bool {
    program.limits().flags & LIMIT_MOTION_SMOOTHING != 0
}

/// It can do that on every graphics card.
fn is_motion_smoothing_supported(_: &Program) -> bool {
    true
}

fn is_fullscreen(_: &Program) -> bool {
    true
}

fn nothing(_: &Program) {}

fn is_mirror_window_visible(_: &Program) -> bool {
    false
}

fn compositor_dump_images(_: &Program) {
    tracing::info!("the program wants the compositor to save its pictures, which it doesn't do");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_change_begins_where_the_last_one_was() {
        let mut change = Change::<1>::default();
        assert_eq!(change.present(), [0.0]);
        change.head_for([1.0], 0.0);
        assert_eq!(change.present(), [1.0], "no time means at once");
        change.head_for([0.0], 1000.0);
        let present = change.present()[0];
        assert!(present > 0.99, "{present}");
        change.since = change.since.map(|since| since - Duration::from_secs(500));
        assert!((change.present()[0] - 0.5).abs() < 0.01);
        change.head_for([1.0], 1000.0);
        assert!((change.present()[0] - 0.5).abs() < 0.01, "it doesn't jump");
    }

    #[test]
    fn nonsense_is_no_time() {
        assert_eq!([f32::NAN, f32::INFINITY, -1.0, 0.5, 1e9].map(sensible), [0.0, 0.0, 0.0, 0.5, LONGEST_FADE_S]);
    }
}
