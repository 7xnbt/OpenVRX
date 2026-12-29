//! What the runtime is doing, for the app window, the dashboard and the
//! command line: the compositor, the programs running and those that could.

use serde::{Deserialize, Serialize};

use crate::session::{AppApi, AppKind};
use crate::shared::SessionState;

/// State of the compositor.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct CompositorStatus {
    /// True while it presents frames.
    pub presenting: bool,
    /// Where the frames go, in words: `Monitor \\.\DISPLAY3`.
    pub output: String,
    /// Graphics adapter.
    pub adapter: String,
    /// Refresh rate in hertz, 0 when there is no display.
    pub refresh_hz: f32,
    /// Recommended size of one eye's image, with no limits applied.
    pub render_size: [u32; 2],
    /// Why it doesn't present, in words for the user.
    pub problem: Option<String>,
}

/// A program with a session.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SessionSummary {
    /// Number of the session.
    pub session: u32,
    /// API it uses.
    pub api: AppApi,
    /// What it is.
    pub kind: AppKind,
    /// Its name.
    pub name: String,
    /// Key of its profile.
    pub app_key: String,
    /// Process id.
    pub pid: u32,
    /// What it may do at the moment.
    pub state: SessionState,
    /// New frames per second over the last second.
    pub fps: f32,
    /// Size of one eye's image as submitted, 0 until the first frame.
    pub render_size: [u32; 2],
}

/// One refresh of the headset's display.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct RefreshTiming {
    /// Running number.
    pub seq: u64,
    /// When it started, in milliseconds since the runtime started.
    pub at_ms: f64,
    /// Session whose frame was shown, 0 for none.
    pub session: u32,
    /// A new frame of the application was shown, not an old one again.
    pub fresh: bool,
    /// Refreshes since the previous entry at which the display showed the
    /// compositor's last picture again, because the next one wasn't there yet.
    /// They have no entry of their own.
    pub missed: u32,
    /// Pictures since the previous entry that the display showed at another
    /// refresh than the one they were drawn for, so that the head was somewhere
    /// else.
    #[serde(default)]
    pub mistimed: u32,
    /// Time the application took from beginning its frame to submitting it.
    pub app_cpu_ms: f32,
    /// Time from submitting until its GPU work was done.
    pub app_gpu_ms: f32,
    /// Time the compositor's thread worked.
    pub compositor_cpu_ms: f32,
    /// Time the compositor's GPU work took.
    pub compositor_gpu_ms: f32,
    /// Time from reading the head pose to the light of the frame.
    pub pose_age_ms: f32,
}

/// Where an application is known from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ApplicationSource {
    /// Installed through Steam.
    Steam,
    /// Registered with a VR application manifest.
    Manifest,
    /// Added by the user.
    User,
}

/// A VR application on this PC.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ApplicationEntry {
    /// Key of its profile (`steam.app.620980`).
    pub key: String,
    /// Name to show.
    pub name: String,
    /// Where it is known from.
    pub source: ApplicationSource,
    /// Its program, when known.
    pub executable: Option<String>,
    /// Image file to show, when there is one.
    pub image: Option<String>,
    /// The wide picture for the top of its page (Steam's
    /// `library_hero.jpg`), when there is one.
    #[serde(default)]
    pub hero: Option<String>,
    /// The upright picture of a cover (Steam's `library_600x900.jpg`), when
    /// there is one.
    #[serde(default)]
    pub poster: Option<String>,
    /// Its name drawn as a picture with a clear background (Steam's
    /// `logo.png`), to lay over the wide one.
    #[serde(default)]
    pub logo: Option<String>,
    /// VR interfaces it was found to use; empty when unknown.
    pub apis: Vec<AppApi>,
    /// It is running now.
    pub running: bool,
    /// Why it can't be started through OpenVRX, in words for the user.
    pub problem: Option<String>,
    /// It starts together with the runtime.
    #[serde(default)]
    pub auto_launch: bool,
    /// What else the user should know before starting it.
    #[serde(default)]
    pub notes: Vec<String>,
}
