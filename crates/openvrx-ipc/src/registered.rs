//! Applications as OpenVR's `IVRApplications` knows them: registered with a
//! manifest, found by key, started by whoever wants to.
//!
//! [`crate::status::ApplicationEntry`] is the same from the user's side.

use serde::{Deserialize, Serialize};

/// An application a manifest describes.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct RegisteredApplication {
    /// Its key.
    pub key: String,
    /// Its name in the user's language, or in English.
    pub name: String,
    /// What it does, likewise.
    pub description: String,
    /// Manifest it comes from; empty for what the library found by itself.
    pub manifest: String,
    /// Full path of its program; empty when it is started through a URL.
    pub binary: String,
    /// Arguments its program gets.
    pub arguments: String,
    /// Folder its program starts in.
    pub working_directory: String,
    /// URL it is started through.
    pub url: String,
    /// Picture: a file or a URL.
    pub image: String,
    /// Action manifest for its input.
    pub action_manifest: String,
    /// Where it comes from: `steam`, `builtin` …
    pub source: String,
    /// It adds something to the dashboard instead of drawing a world.
    pub dashboard_overlay: bool,
    /// It can't be started itself, only with what a program adds to it.
    pub template: bool,
    /// It was made from a template.
    pub instanced: bool,
    /// Not to be shown to the user.
    pub hidden: bool,
    /// It starts with OpenVRX.
    pub auto_launch: bool,
    /// When it was started last, in seconds since 1970; 0 for never.
    pub last_launch: u64,
    /// Its process, while it runs.
    pub pid: Option<u32>,
}

/// A driver that is installed.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct InstalledDriver {
    /// Its name, which stands for its folder in the names of files:
    /// `{name}/icons/headset.png`.
    pub name: String,
    /// Its folder.
    pub folder: String,
    /// The runtime may use it; otherwise the user has switched it off.
    pub enabled: bool,
}

/// How far the program that draws the world is.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SceneState {
    /// There is none.
    #[default]
    None,
    /// It is loading and hasn't asked for a frame yet.
    Starting,
    /// It draws.
    Running,
    /// It was asked to end.
    Quitting,
}

/// The program that draws the world.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SceneApplication {
    /// How far it is.
    pub state: SceneState,
    /// Its key; empty without one.
    pub key: String,
    /// Its process; 0 without one.
    pub pid: u32,
}
