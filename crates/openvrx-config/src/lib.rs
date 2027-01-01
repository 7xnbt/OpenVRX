//! Runtime configuration and per-application profiles.
//!
//! The configuration is plain `serde` structs persisted as TOML.  It carries
//! the settings users see in the desktop UI: tracking tuning, compositor
//! behaviour, audio routing and driver enable/disable state, plus per-app
//! profiles that override them for specific applications (exactly like
//! SteamVR's `steamvr.vrsettings` + per-app bindings, but readable).
//!
//! Unknown keys are preserved on load so a config written by a newer
//! OpenVRX version never loses settings when downgraded.

pub mod boundary;
pub mod camera;
pub mod color;
pub mod ipd;
pub mod compat;
pub mod dashboard;
pub mod desktop;
pub mod dome;
pub mod frame_limit;
pub mod games;
pub mod headset;
pub mod headset_tracker;
pub mod models;
pub mod power;
pub mod refresh_rate;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use openvrx_core::logging;

pub use camera::{CameraConfig, CameraEyes, CameraView};
pub use color::{ColorConfig, ColorLook};
pub use desktop::{DesktopConfig, Steadiness};
pub use dome::{Dome, DomeConfig};
pub use dashboard::{Covers, DashboardLayout, OpensOn, RailButton, RailSide, TileSize};
pub use games::GamesConfig;
pub use ipd::IpdConfig;
pub use headset::{BoundaryConfig, BoundaryStyle, DashboardColors, DashboardConfig, EnvironmentConfig, HexColor, OutputChoice};
pub use headset_tracker::{HeadsetTrackerCalibration, HeadsetTrackerConfig};
pub use models::{light_around, DeviceModelsConfig};
pub use power::{BaseStationPower, ControllerConfig, PowerConfig};

/// Top level runtime configuration.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct RuntimeConfig {
    /// Version of the config schema this file was written with.
    pub schema_version: u32,
    /// Which tracking backend is enabled.
    pub tracking: openvrx_tracking::pipeline::TrackingConfig,
    /// Compositor tuning.
    pub compositor: CompositorConfig,
    /// Audio routing.
    pub audio: AudioConfig,
    /// Drivers the user enabled or disabled explicitly.
    pub drivers: DriverConfig,
    /// Whether the runtime should start presented (headset attached).
    pub start_with_system: bool,
    /// Where frames go.
    pub output: OutputChoice,
    /// Surroundings while no application runs.
    pub environment: EnvironmentConfig,
    /// Play-area boundary.
    pub boundary: BoundaryConfig,
    /// Dashboard in the headset.
    pub dashboard: DashboardConfig,
    /// How the devices' render models look in the headset.
    pub device_models: DeviceModelsConfig,
    /// When devices are turned off and VR pauses by itself.
    pub power: PowerConfig,
    /// What controllers may do.
    pub controllers: ControllerConfig,
    /// Standing in for SteamVR.
    pub compat: compat::CompatConfig,
    /// The game that runs when another one starts.
    pub games: GamesConfig,
    /// The headset's camera.
    pub camera: CameraConfig,
    /// The distance between the eyes the headset is drawn for.
    pub ipd: IpdConfig,
    /// The lighthouse device that is fixed to a headset which tracks itself.
    pub headset_tracker: HeadsetTrackerConfig,
    /// Per-application overrides, keyed by application key.
    pub applications: BTreeMap<String, ApplicationProfile>,
}

/// Compositor behaviour.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct CompositorConfig {
    /// Target render scale (1.0 = the headset's native resolution).
    pub render_scale: f32,
    /// Enable asynchronous reprojection when frames are late.
    pub asynchronous_reprojection: bool,
    /// Motion smoothing: in a picture for which an application has no new
    /// frame, what moved between its last two moves on.
    pub motion_smoothing: bool,
    /// With motion smoothing, applications draw only every second frame, not
    /// just when they are late.
    pub motion_smoothing_half_rate: bool,
    /// How much of a movement motion smoothing makes up for, 1 is all of it.
    /// Less makes its mistakes smaller, and movements less smooth.
    pub motion_smoothing_strength: f32,
    /// Force a specific refresh rate (0 = auto / headset default).
    pub forced_refresh_hz: u32,
    /// Fix foveated rendering (0 = off, >0 = strength).
    pub fixed_foveated: f32,
    /// Maximum tolerated frame time before reprojection kicks in, in frames.
    pub reprojection_threshold_frames: f32,
    /// World scale: how large the world appears to the user.  1.0 is life
    /// size; above 1 the world is larger and the user feels smaller (movements
    /// cover less ground in it), below 1 the reverse.  The same as SteamVR's.
    pub world_scale: f32,
    /// Fraction of the headset's native field of view to render, 0.3..1.0.
    /// 1.0 is the full lenses; lower renders a narrower view for performance.
    pub field_of_view: f32,
    /// Hold applications to this many frames per second (0 = no cap, a new
    /// frame at every refresh).  Only whole parts of the refresh rate are
    /// possible; [`frame_limit`] says which one a number stands for.  The last
    /// frame, turned with the head, fills the refreshes in between.
    pub frame_rate_cap: f32,
    /// A program that stops drawing for a second fades out to the
    /// surroundings, as SteamVR's "Fade to grid on app hang".  Off, its last
    /// picture stays, turned with the head.
    pub fade_on_hang: bool,
    /// The colours of the whole picture.
    pub color: ColorConfig,
}

/// Audio routing preferences.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AudioConfig {
    /// Device id for headset output (empty = automatic).
    pub output_device: String,
    /// Device id for microphone input (empty = automatic).
    pub input_device: String,
    /// Switch audio when a headset connects/disconnects.
    pub auto_switch: bool,
    /// Mirror headset audio to the desktop speakers.
    pub mirror_to_desktop: bool,
    /// Where mirrored audio plays, as an id like `output_device`; empty is
    /// the device that was Windows' default before OpenVRX switched.
    pub mirror_device: String,
    /// Give Windows its default devices back when OpenVRX ends or the
    /// headset goes away, unless the user changed them in the meantime.
    pub restore_on_exit: bool,
    /// Short sounds answer what the user does with the dashboard.
    pub dashboard_sounds: bool,
    /// How loud they are, from 0 to 1.
    pub dashboard_volume: f32,
}

/// Driver enable/disable state.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DriverConfig {
    /// Drivers explicitly disabled by the user (by provider id).
    pub disabled: Vec<String>,
    /// Drivers explicitly enabled even when auto-detection says otherwise.
    pub enabled: Vec<String>,
    /// Use the SteamVR drivers that are installed on the PC.
    pub allow_native_drivers: bool,
    /// Run the drivers of other connected hardware next to the headset's,
    /// for example Vive trackers with a Meta headset (SteamVR's
    /// `activateMultipleDrivers`).  `None` follows SteamVR's setting.
    pub several: Option<bool>,
    /// Folders of drivers the user added, for drivers that nothing
    /// registered.
    pub folders: Vec<PathBuf>,
    /// Look for drivers in `Program Files` and Steam's game folders, for
    /// those that only SteamVR's installer would have registered.
    pub search: bool,
    /// Say so when a headset is plugged in whose driver is turned off.  Off
    /// for those who leave one of their headsets unused on purpose.
    pub tell_when_off: bool,
}

impl Default for DriverConfig {
    fn default() -> Self {
        Self { disabled: Vec::new(), enabled: Vec::new(), allow_native_drivers: true, several: None, folders: Vec::new(), search: true, tell_when_off: true }
    }
}

/// Per-application overrides.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ApplicationProfile {
    /// Render scale override for this app.
    pub render_scale: Option<f32>,
    /// Motion smoothing override for this app.
    pub motion_smoothing: Option<bool>,
    /// Whether this app then draws only every second frame.
    pub motion_smoothing_half_rate: Option<bool>,
    /// Asynchronous reprojection override.
    pub asynchronous_reprojection: Option<bool>,
    /// World scale override for this app.
    pub world_scale: Option<f32>,
    /// Field-of-view fraction override for this app.
    pub field_of_view: Option<f32>,
    /// Frame-rate cap override for this app (0 = no cap).
    pub frame_rate_cap: Option<f32>,
    /// Fixed foveated rendering strength override for this app (0 = off).
    pub fixed_foveated: Option<f32>,
    /// Action manifest path for input bindings.
    pub action_manifest: Option<PathBuf>,
    /// A picture of the user's that stands for this app wherever it is shown.
    /// It is no setting; see [`ApplicationProfile::has_settings`].
    #[serde(skip_serializing_if = "Option::is_none")]
    pub picture: Option<PathBuf>,
    /// Binding files the user chose for this app, by controller type
    /// (`knuckles`, `vive_controller`, ...), in place of the app's own.
    pub bindings: BTreeMap<String, PathBuf>,
    /// Unknown keys preserved for forward compatibility.
    #[serde(flatten)]
    pub extra: BTreeMap<String, toml::Value>,
}

/// When motion smoothing makes pictures, as the settings offer it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MotionSmoothing {
    /// Never.
    Off,
    /// For refreshes an application has no new frame for.
    WhenLate,
    /// For every second one: the application only draws the others.
    HalfRate,
}

impl MotionSmoothing {
    /// All of them, in the order they are offered.
    pub const ALL: [Self; 3] = [Self::Off, Self::WhenLate, Self::HalfRate];

    fn from_parts(on: bool, half_rate: bool) -> Self {
        match (on, half_rate) {
            (false, _) => Self::Off,
            (true, false) => Self::WhenLate,
            (true, true) => Self::HalfRate,
        }
    }

    /// What it is called.
    pub fn name(self) -> &'static str {
        match self {
            Self::Off => "Off",
            Self::WhenLate => "Late frames",
            Self::HalfRate => "Half rate",
        }
    }

    /// What it does, in a few words.
    pub fn explain(self) -> &'static str {
        match self {
            Self::Off => "Late frames are only turned with your head",
            Self::WhenLate => "Fills in for frames that come late",
            Self::HalfRate => "Games draw every 2nd frame, OpenVRX the others",
        }
    }
}

impl CompositorConfig {
    /// When motion smoothing makes pictures.
    pub fn smoothing(&self) -> MotionSmoothing {
        MotionSmoothing::from_parts(self.motion_smoothing, self.motion_smoothing_half_rate)
    }

    /// Change that.
    pub fn set_smoothing(&mut self, smoothing: MotionSmoothing) {
        self.motion_smoothing = smoothing != MotionSmoothing::Off;
        self.motion_smoothing_half_rate = smoothing == MotionSmoothing::HalfRate;
    }
}

impl ApplicationProfile {
    /// When motion smoothing makes pictures for this app, if it has a choice of
    /// its own.  `global`: what counts for what it leaves open.
    pub fn smoothing(&self, global: &CompositorConfig) -> Option<MotionSmoothing> {
        let (on, half_rate) = (self.motion_smoothing, self.motion_smoothing_half_rate);
        (on.is_some() || half_rate.is_some()).then(|| {
            MotionSmoothing::from_parts(on.unwrap_or(global.motion_smoothing), half_rate.unwrap_or(global.motion_smoothing_half_rate))
        })
    }

    /// Change that; `None` follows the setting for all.
    pub fn set_smoothing(&mut self, smoothing: Option<MotionSmoothing>) {
        self.motion_smoothing = smoothing.map(|s| s != MotionSmoothing::Off);
        self.motion_smoothing_half_rate = smoothing.map(|s| s == MotionSmoothing::HalfRate);
    }

    /// What is left of it without its settings: the picture.
    fn without_settings(&self) -> Self {
        Self { picture: self.picture.clone(), ..Self::default() }
    }

    /// Whether anything but the picture is chosen for this app.
    pub fn has_settings(&self) -> bool {
        *self != self.without_settings()
    }
}

impl Default for RuntimeConfig {
    fn default() -> Self {
        Self {
            schema_version: CURRENT_SCHEMA_VERSION,
            tracking: openvrx_tracking::pipeline::TrackingConfig::default(),
            compositor: CompositorConfig::default(),
            audio: AudioConfig::default(),
            drivers: DriverConfig::default(),
            start_with_system: true,
            output: OutputChoice::default(),
            environment: EnvironmentConfig::default(),
            boundary: BoundaryConfig::default(),
            dashboard: DashboardConfig::default(),
            device_models: DeviceModelsConfig::default(),
            power: PowerConfig::default(),
            controllers: ControllerConfig::default(),
            compat: compat::CompatConfig::default(),
            games: GamesConfig::default(),
            camera: CameraConfig::default(),
            ipd: IpdConfig::default(),
            headset_tracker: HeadsetTrackerConfig::default(),
            applications: BTreeMap::new(),
        }
    }
}

impl Default for CompositorConfig {
    fn default() -> Self {
        Self {
            render_scale: 1.0,
            asynchronous_reprojection: true,
            motion_smoothing: false,
            motion_smoothing_half_rate: false,
            motion_smoothing_strength: 1.0,
            forced_refresh_hz: 0,
            fixed_foveated: 0.0,
            reprojection_threshold_frames: 1.0,
            world_scale: 1.0,
            field_of_view: 1.0,
            frame_rate_cap: 0.0,
            fade_on_hang: true,
            color: ColorConfig::NEUTRAL,
        }
    }
}

impl Default for AudioConfig {
    fn default() -> Self {
        Self {
            output_device: String::new(),
            input_device: String::new(),
            auto_switch: true,
            mirror_to_desktop: false,
            mirror_device: String::new(),
            restore_on_exit: true,
            dashboard_sounds: true,
            dashboard_volume: 0.5,
        }
    }
}

/// Current configuration schema version.
///
/// 2: SteamVR's drivers are used unless the user says no.  Version 1 had that
/// switched off, because drivers couldn't work yet.
pub const CURRENT_SCHEMA_VERSION: u32 = 2;

/// Errors the config layer reports.
#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    /// Reading the file failed.
    #[error("cannot read configuration: {0}")]
    Io(String),
    /// Parsing failed.
    #[error("cannot parse configuration: {0}")]
    Parse(String),
    /// Writing failed.
    #[error("cannot write configuration: {0}")]
    Write(String),
    /// A value was out of range or contradictory.
    #[error("invalid configuration: {0}")]
    Invalid(String),
}

impl From<ConfigError> for openvrx_core::error::OpenVrXError {
    fn from(err: ConfigError) -> Self {
        openvrx_core::error::OpenVrXError::Config(err.to_string())
    }
}

/// Load a configuration from `path`, filling in defaults for missing keys.
///
/// A missing file yields the default configuration (first run); a malformed
/// file is an error, never silently replaced, so corruption is visible.
pub fn load(path: &Path) -> Result<RuntimeConfig, ConfigError> {
    if !path.exists() {
        // The app looks every two seconds.
        tracing::debug!(path = %path.display(), "no configuration file; using defaults");
        return Ok(RuntimeConfig::default());
    }
    let text = std::fs::read_to_string(path).map_err(|e| ConfigError::Io(e.to_string()))?;
    parse(&text)
}

/// Parse a configuration from TOML text.  One of an older version is brought
/// up to date.
pub fn parse(text: &str) -> Result<RuntimeConfig, ConfigError> {
    let mut config: RuntimeConfig =
        toml::from_str(text).map_err(|e| ConfigError::Parse(e.to_string()))?;
    if config.schema_version < 2 {
        config.drivers.allow_native_drivers = true;
        config.schema_version = 2;
    }
    headset::carry_over_old_mode(text, &mut config.dashboard);
    config.boundary.update();
    // Colours are no reason to lose all the other settings.
    config.compositor.color = config.compositor.color.checked();
    config.validate()?;
    Ok(config)
}

/// Save a configuration atomically (write to a sibling temp file, rename).
pub fn save(config: &RuntimeConfig, path: &Path) -> Result<(), ConfigError> {
    config.validate()?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| ConfigError::Write(e.to_string()))?;
    }
    let text = toml::to_string_pretty(config).map_err(|e| ConfigError::Write(e.to_string()))?;
    let temp = path.with_extension("toml.tmp");
    std::fs::write(&temp, text).map_err(|e| ConfigError::Write(e.to_string()))?;
    std::fs::rename(&temp, path).map_err(|e| ConfigError::Write(e.to_string()))?;
    Ok(())
}

impl RuntimeConfig {
    /// Validate value ranges.
    pub fn validate(&self) -> Result<(), ConfigError> {
        if self.schema_version > CURRENT_SCHEMA_VERSION {
            return Err(ConfigError::Invalid(format!(
                "configuration schema {} is newer than supported {}",
                self.schema_version, CURRENT_SCHEMA_VERSION
            )));
        }
        let scale = self.compositor.render_scale;
        if !(0.1..=3.0).contains(&scale) || !scale.is_finite() {
            return Err(ConfigError::Invalid(format!(
                "render scale {scale} outside 0.1..3.0"
            )));
        }
        if !(0.0..=1.0).contains(&self.compositor.fixed_foveated) {
            return Err(ConfigError::Invalid(format!(
                "fixed foveated strength {} outside 0..1",
                self.compositor.fixed_foveated
            )));
        }
        check_world_scale(None, self.compositor.world_scale)?;
        check_field_of_view(None, self.compositor.field_of_view)?;
        check_frame_rate_cap(None, self.compositor.frame_rate_cap)?;
        let strength = self.compositor.motion_smoothing_strength;
        if !SMOOTHING_STRENGTH_RANGE.contains(&strength) {
            let (least, most) = (SMOOTHING_STRENGTH_RANGE.start(), SMOOTHING_STRENGTH_RANGE.end());
            return Err(ConfigError::Invalid(format!("motion smoothing strength {strength} is outside {least}..={most}")));
        }
        self.compositor.color.validate().map_err(ConfigError::Invalid)?;
        let volume = self.audio.dashboard_volume;
        if !(0.0..=1.0).contains(&volume) {
            return Err(ConfigError::Invalid(format!("volume {volume} of the dashboard's sounds is outside 0..1")));
        }
        self.tracking.validate().map_err(ConfigError::Invalid)?;
        self.environment.validate().map_err(ConfigError::Invalid)?;
        self.boundary.validate().map_err(ConfigError::Invalid)?;
        self.dashboard.validate().map_err(ConfigError::Invalid)?;
        self.device_models.validate().map_err(ConfigError::Invalid)?;
        self.power.validate().map_err(ConfigError::Invalid)?;
        self.camera.validate().map_err(ConfigError::Invalid)?;
        self.ipd.validate().map_err(ConfigError::Invalid)?;
        self.headset_tracker.validate().map_err(ConfigError::Invalid)?;
        self.controllers.validate().map_err(ConfigError::Invalid)?;
        for (key, profile) in &self.applications {
            if let Some(scale) = profile.render_scale {
                if !(0.1..=3.0).contains(&scale) {
                    return Err(ConfigError::Invalid(format!(
                        "profile {key}: render scale {scale} outside 0.1..3.0"
                    )));
                }
            }
            if let Some(ws) = profile.world_scale {
                check_world_scale(Some(key), ws)?;
            }
            if let Some(fov) = profile.field_of_view {
                check_field_of_view(Some(key), fov)?;
            }
            if let Some(cap) = profile.frame_rate_cap {
                check_frame_rate_cap(Some(key), cap)?;
            }
            if let Some(strength) = profile.fixed_foveated {
                if !(0.0..=1.0).contains(&strength) {
                    return Err(ConfigError::Invalid(format!(
                        "profile {key}: fixed foveated strength {strength} outside 0..1"
                    )));
                }
            }
        }
        Ok(())
    }

    /// Let an application use the settings of all again.  Its picture stays.
    pub fn remove_settings_of(&mut self, app_key: &str) {
        let left = self.applications.get(app_key).map(ApplicationProfile::without_settings).unwrap_or_default();
        self.keep_profile(app_key, left);
    }

    /// Show an application with a picture of the user's, or with `None` with
    /// its own again.
    pub fn set_picture_of(&mut self, app_key: &str, picture: Option<PathBuf>) {
        let profile = self.applications.get(app_key).cloned().unwrap_or_default();
        self.keep_profile(app_key, ApplicationProfile { picture, ..profile });
    }

    /// A profile that says nothing goes.
    fn keep_profile(&mut self, app_key: &str, profile: ApplicationProfile) {
        if profile == ApplicationProfile::default() {
            self.applications.remove(app_key);
        } else {
            self.applications.insert(app_key.to_owned(), profile);
        }
    }

    /// Merge a per-application profile over the runtime defaults.
    ///
    /// Returns the effective configuration for that application; the base
    /// configuration is never mutated.
    pub fn effective_for(&self, app_key: &str) -> EffectiveConfig {
        let profile = self.applications.get(app_key);
        EffectiveConfig {
            render_scale: profile
                .and_then(|p| p.render_scale)
                .unwrap_or(self.compositor.render_scale),
            motion_smoothing: profile
                .and_then(|p| p.motion_smoothing)
                .unwrap_or(self.compositor.motion_smoothing),
            motion_smoothing_half_rate: profile
                .and_then(|p| p.motion_smoothing_half_rate)
                .unwrap_or(self.compositor.motion_smoothing_half_rate),
            asynchronous_reprojection: profile
                .and_then(|p| p.asynchronous_reprojection)
                .unwrap_or(self.compositor.asynchronous_reprojection),
            world_scale: profile
                .and_then(|p| p.world_scale)
                .unwrap_or(self.compositor.world_scale),
            field_of_view: profile
                .and_then(|p| p.field_of_view)
                .unwrap_or(self.compositor.field_of_view),
            frame_rate_cap: profile
                .and_then(|p| p.frame_rate_cap)
                .unwrap_or(self.compositor.frame_rate_cap),
            fixed_foveated: profile
                .and_then(|p| p.fixed_foveated)
                .unwrap_or(self.compositor.fixed_foveated),
            forced_refresh_hz: self.compositor.forced_refresh_hz,
        }
    }

    /// Default config file path.
    pub fn default_path() -> PathBuf {
        logging::runtime_dir().join("openvrx.toml")
    }
}

/// The configuration an application actually runs with.
#[derive(Debug, Clone, PartialEq)]
pub struct EffectiveConfig {
    pub render_scale: f32,
    pub motion_smoothing: bool,
    pub motion_smoothing_half_rate: bool,
    pub asynchronous_reprojection: bool,
    pub world_scale: f32,
    pub field_of_view: f32,
    pub frame_rate_cap: f32,
    pub fixed_foveated: f32,
    pub forced_refresh_hz: u32,
}

/// How much of a movement motion smoothing can make up for.
pub const SMOOTHING_STRENGTH_RANGE: std::ops::RangeInclusive<f32> = 0.25..=1.0;

/// Allowed world-scale range.
pub const WORLD_SCALE_RANGE: std::ops::RangeInclusive<f32> = 0.1..=10.0;
/// Allowed field-of-view fraction range.
pub const FIELD_OF_VIEW_RANGE: std::ops::RangeInclusive<f32> = 0.3..=1.0;
/// Allowed frame-rate cap range (0 means no cap).
pub const FRAME_RATE_CAP_RANGE: std::ops::RangeInclusive<f32> = 10.0..=1000.0;

fn where_(key: Option<&str>) -> String {
    match key {
        Some(k) => format!("profile {k}: "),
        None => String::new(),
    }
}

fn check_world_scale(key: Option<&str>, v: f32) -> Result<(), ConfigError> {
    if !v.is_finite() || !WORLD_SCALE_RANGE.contains(&v) {
        return Err(ConfigError::Invalid(format!(
            "{}world scale {v} outside {:?}",
            where_(key),
            WORLD_SCALE_RANGE
        )));
    }
    Ok(())
}

fn check_field_of_view(key: Option<&str>, v: f32) -> Result<(), ConfigError> {
    if !v.is_finite() || !FIELD_OF_VIEW_RANGE.contains(&v) {
        return Err(ConfigError::Invalid(format!(
            "{}field of view {v} outside {:?}",
            where_(key),
            FIELD_OF_VIEW_RANGE
        )));
    }
    Ok(())
}

fn check_frame_rate_cap(key: Option<&str>, v: f32) -> Result<(), ConfigError> {
    if v != 0.0 && (!v.is_finite() || !FRAME_RATE_CAP_RANGE.contains(&v)) {
        return Err(ConfigError::Invalid(format!(
            "{}frame rate cap {v} outside {:?} (or 0 for none)",
            where_(key),
            FRAME_RATE_CAP_RANGE
        )));
    }
    Ok(())
}

/// Read a SteamVR-style `steamvr.vrsettings` JSON file and map the subset
/// OpenVRX understands.  Unsupported keys are logged and returned, not ignored.
///
/// This is what lets existing SteamVR installs migrate without reconfiguring.
pub fn import_steamvr_settings(text: &str) -> Result<SteamVrImport, ConfigError> {
    let value: serde_json::Value =
        serde_json::from_str(text).map_err(|e| ConfigError::Parse(e.to_string()))?;
    let mut config = RuntimeConfig::default();
    let mut unsupported = Vec::new();
    let mut mapped = Vec::new();
    if let Some(steamvr) = value.get("steamvr") {
        if let Some(scale) = steamvr.get("renderTargetMultiplier") {
            if let Some(scale) = scale.as_f64() {
                config.compositor.render_scale = scale as f32;
                mapped.push(SteamVrSetting::RenderScale);
            }
        }
        if let Some(smoothing) = steamvr.get("motionSmoothing") {
            if let Some(smoothing) = smoothing.as_bool() {
                config.compositor.motion_smoothing = smoothing;
                mapped.push(SteamVrSetting::MotionSmoothing);
            }
        }
        // Track which sections we understood so the UI can tell the user what
        // was dropped instead of silently losing their settings.
        for (key, _) in steamvr.as_object().into_iter().flatten() {
            if key != "renderTargetMultiplier" && key != "motionSmoothing" {
                unsupported.push(key.clone());
            }
        }
    }
    if !unsupported.is_empty() {
        // Unsupported keys are reported in the log *and* returned to the caller
        // in the packet's `unsupported` list; they are never silently dropped.
        tracing::warn!(
            keys = ?unsupported,
            "steamvr settings imported with unsupported keys"
        );
    }
    Ok(SteamVrImport {
        config,
        mapped,
        unsupported,
    })
}

/// A SteamVR setting that OpenVRX maps onto its own configuration.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SteamVrSetting {
    /// `steamvr.renderTargetMultiplier` → `compositor.render_scale`.
    RenderScale,
    /// `steamvr.motionSmoothing` → `compositor.motion_smoothing`.
    MotionSmoothing,
}

impl SteamVrSetting {
    /// Copy this setting from `imported` into `target`, leaving everything
    /// else in `target` untouched.
    pub fn apply(self, imported: &RuntimeConfig, target: &mut RuntimeConfig) {
        match self {
            SteamVrSetting::RenderScale => target.compositor.render_scale = imported.compositor.render_scale,
            SteamVrSetting::MotionSmoothing => {
                target.compositor.motion_smoothing = imported.compositor.motion_smoothing
            }
        }
    }

    /// Human-readable name of the OpenVRX setting.
    pub fn label(self) -> &'static str {
        match self {
            SteamVrSetting::RenderScale => "render resolution",
            SteamVrSetting::MotionSmoothing => "motion smoothing",
        }
    }
}

/// The result of importing SteamVR settings: what mapped and what did not.
#[derive(Debug, Clone)]
pub struct SteamVrImport {
    /// The configuration mapped from the SteamVR settings (defaults for
    /// everything not in `mapped`).
    pub config: RuntimeConfig,
    /// Settings that were present in the SteamVR file and mapped.
    pub mapped: Vec<SteamVrSetting>,
    /// SteamVR keys that OpenVRX does not implement (reported, not dropped).
    pub unsupported: Vec<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_round_trip_through_toml() {
        let config = RuntimeConfig::default();
        let text = toml::to_string_pretty(&config).unwrap();
        let parsed = parse(&text).unwrap();
        assert_eq!(parsed, config);
    }

    #[test]
    fn version_one_files_start_using_steamvrs_drivers() {
        let old = "schema_version = 1\n[drivers]\nallow_native_drivers = false\ndisabled = [\"null\"]\n";
        let config = parse(old).unwrap();
        assert_eq!(config.schema_version, CURRENT_SCHEMA_VERSION);
        assert!(config.drivers.allow_native_drivers);
        assert_eq!(config.drivers.disabled, ["null"]);
        // Since then, off is the user's choice.
        let text = toml::to_string_pretty(&RuntimeConfig {
            drivers: DriverConfig { allow_native_drivers: false, ..Default::default() },
            ..Default::default()
        });
        assert!(!parse(&text.unwrap()).unwrap().drivers.allow_native_drivers);
    }

    #[test]
    fn motion_smoothing_of_an_older_file_still_counts() {
        let config = parse("[compositor]\nmotion_smoothing = true\n[applications.\"a.b\"]\nmotion_smoothing = false\n").unwrap();
        assert_eq!((config.compositor.smoothing(), config.compositor.motion_smoothing_strength), (MotionSmoothing::WhenLate, 1.0));
        assert_eq!(config.applications["a.b"].smoothing(&config.compositor), Some(MotionSmoothing::Off));
        assert!(!config.effective_for("a.b").motion_smoothing && config.effective_for("c.d").motion_smoothing);
        assert!(parse("[compositor]\nmotion_smoothing_strength = 0.0\n").is_err());
    }

    #[test]
    fn motion_smoothing_is_one_choice() {
        let (mut all, mut one) = (CompositorConfig::default(), ApplicationProfile::default());
        assert_eq!((all.smoothing(), one.smoothing(&all)), (MotionSmoothing::Off, None));
        for choice in MotionSmoothing::ALL {
            all.set_smoothing(choice);
            assert_eq!((all.smoothing(), one.smoothing(&all)), (choice, None));
        }
        for choice in MotionSmoothing::ALL {
            one.set_smoothing(Some(choice));
            assert_eq!(one.smoothing(&all), Some(choice), "whatever counts for all");
        }
        one.set_smoothing(None);
        assert!(!one.has_settings());
    }

    #[test]
    fn missing_file_yields_defaults() {
        let path = std::env::temp_dir().join("openvrx-missing-config-test.toml");
        let _ = std::fs::remove_file(&path);
        let config = load(&path).unwrap();
        assert_eq!(config, RuntimeConfig::default());
    }

    #[test]
    fn malformed_files_fail_loudly() {
        let err = parse("this is not = = toml").unwrap_err();
        assert!(matches!(err, ConfigError::Parse(_)));
    }

    #[test]
    fn save_and_load_round_trip() {
        let dir = std::env::temp_dir().join("openvrx-config-test");
        let path = dir.join("openvrx.toml");
        let mut config = RuntimeConfig::default();
        config.compositor.render_scale = 1.4;
        config.applications.insert(
            "my.app".into(),
            ApplicationProfile {
                render_scale: Some(0.8),
                motion_smoothing: Some(true),
                ..Default::default()
            },
        );
        save(&config, &path).unwrap();
        let loaded = load(&path).unwrap();
        assert_eq!(loaded, config);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn out_of_range_values_are_refused() {
        let mut config = RuntimeConfig::default();
        config.compositor.render_scale = 99.0;
        let text = toml::to_string_pretty(&config).unwrap();
        assert!(parse(&text).is_err());
    }

    #[test]
    fn per_app_profiles_override_defaults() {
        let mut config = RuntimeConfig::default();
        config.compositor.render_scale = 1.0;
        config.compositor.motion_smoothing = false;
        config.compositor.world_scale = 1.0;
        config.compositor.field_of_view = 1.0;
        config.compositor.frame_rate_cap = 0.0;
        config.applications.insert(
            "fast.app".into(),
            ApplicationProfile {
                render_scale: Some(1.2),
                motion_smoothing: Some(true),
                world_scale: Some(1.5),
                field_of_view: Some(0.8),
                frame_rate_cap: Some(45.0),
                fixed_foveated: Some(0.5),
                ..Default::default()
            },
        );
        let effective = config.effective_for("fast.app");
        assert_eq!(effective.fixed_foveated, 0.5);
        assert_eq!(effective.render_scale, 1.2);
        assert!(effective.motion_smoothing);
        assert_eq!(effective.world_scale, 1.5);
        assert_eq!(effective.field_of_view, 0.8);
        assert_eq!(effective.frame_rate_cap, 45.0);
        // An app with no profile falls back to the global defaults.
        let base = config.effective_for("other.app");
        assert_eq!(base.render_scale, 1.0);
        assert!(!base.motion_smoothing);
        assert_eq!(base.world_scale, 1.0);
        assert_eq!(base.field_of_view, 1.0);
        assert_eq!(base.frame_rate_cap, 0.0);
        assert_eq!(base.fixed_foveated, 0.0);
    }

    #[test]
    fn an_applications_own_tracking_is_kept_but_is_no_setting() {
        // Nothing applies it, so it must not look like an override.  Files
        // that have it still load, and keep it.
        let config = parse("[applications.game]\nworld_scale = 2.0\n[applications.game.tracking]\nmeasurement_variance = 0.5\n").unwrap();
        assert!(config.applications["game"].extra.contains_key("tracking"));
        assert_eq!(config.effective_for("game").world_scale, 2.0);
        assert_eq!(parse(&toml::to_string_pretty(&config).unwrap()).unwrap(), config);
    }

    #[test]
    fn a_picture_is_no_setting_and_outlives_the_settings() {
        let picture = Some(PathBuf::from("C:/OpenVRX/covers/cat.png"));
        let mut config = RuntimeConfig::default();
        config.set_picture_of("game", picture.clone());
        assert!(!config.applications["game"].has_settings());
        let profile = config.applications.get_mut("game").unwrap();
        profile.world_scale = Some(2.0);
        profile.bindings.insert("knuckles".into(), "C:/mine.json".into());
        assert!(profile.has_settings());
        assert_eq!(parse(&toml::to_string_pretty(&config).unwrap()).unwrap(), config);
        config.remove_settings_of("game");
        assert_eq!(config.applications["game"], ApplicationProfile { picture, ..Default::default() });
        // Nothing is left of an application that has neither.
        config.set_picture_of("game", None);
        config.set_picture_of("other", None);
        config.remove_settings_of("another");
        assert_eq!(config, RuntimeConfig::default());
        // Settings stay when the picture goes.
        config.applications.entry("game".into()).or_default().world_scale = Some(2.0);
        config.set_picture_of("game", None);
        assert_eq!(config.effective_for("game").world_scale, 2.0);
    }

    #[test]
    fn out_of_range_per_app_overrides_are_rejected() {
        let bad = |p: ApplicationProfile| {
            let mut c = RuntimeConfig::default();
            c.applications.insert("app".into(), p);
            c.validate().is_err()
        };
        assert!(bad(ApplicationProfile {
            world_scale: Some(20.0),
            ..Default::default()
        }));
        assert!(bad(ApplicationProfile {
            field_of_view: Some(0.1),
            ..Default::default()
        }));
        assert!(bad(ApplicationProfile {
            frame_rate_cap: Some(5.0),
            ..Default::default()
        }));
        assert!(bad(ApplicationProfile {
            fixed_foveated: Some(1.5),
            ..Default::default()
        }));
        // Zero means "no cap" and is allowed.
        assert!(!bad(ApplicationProfile {
            frame_rate_cap: Some(0.0),
            world_scale: Some(2.0),
            field_of_view: Some(0.9),
            ..Default::default()
        }));
    }

    #[test]
    fn steamvr_import_maps_known_keys_and_reports_unknown() {
        let text = r#"{"steamvr": {"renderTargetMultiplier": 1.25, "motionSmoothing": true, "supersampleSomething": 2}}"#;
        let import = import_steamvr_settings(text).unwrap();
        assert_eq!(import.config.compositor.render_scale, 1.25);
        assert!(import.config.compositor.motion_smoothing);
        assert_eq!(import.unsupported, vec!["supersampleSomething".to_string()]);
    }

    #[test]
    fn what_drivers_keep_in_steamvrs_file_is_left_alone() {
        let text = r#"{"steamvr": {"motionSmoothing": true}, "driver_example": {"enable": true, "ipd": 80.5}}"#;
        let import = import_steamvr_settings(text).unwrap();
        assert_eq!((import.mapped, import.unsupported.len()), (vec![SteamVrSetting::MotionSmoothing], 0));
        assert_eq!(import.config.ipd, IpdConfig::default());
    }

    #[test]
    fn a_file_without_the_dashboards_sounds_has_them_at_half_volume() {
        // As version 0.1.3 wrote it.
        let text = toml::to_string_pretty(&RuntimeConfig::default()).unwrap();
        let old: String = text.lines().filter(|line| !line.starts_with("dashboard_")).map(|line| format!("{line}\n")).collect();
        assert_eq!(text.lines().count() - old.lines().count(), 2);
        assert_eq!(parse(&old).unwrap(), RuntimeConfig::default());
        let config = parse("[audio]\ndashboard_sounds = false\ndashboard_volume = 0.25\n").unwrap();
        assert_eq!((config.audio.dashboard_sounds, config.audio.dashboard_volume), (false, 0.25));
        assert_eq!(parse(&toml::to_string_pretty(&config).unwrap()).unwrap(), config);
        for wrong in ["-0.1", "1.5", "nan"] {
            assert!(parse(&format!("[audio]\ndashboard_volume = {wrong}\n")).is_err(), "{wrong}");
        }
    }

    #[test]
    fn unknown_keys_fail_loudly_rather_than_silently_dropping() {
        let mut text = toml::to_string_pretty(&RuntimeConfig::default()).unwrap();
        text.push_str("\nfuture_setting = \"keep me\"\n");
        // Unknown keys are an error, not silently discarded: a misread config
        // must never quietly change behaviour.
        let err = parse(&text).unwrap_err();
        assert!(matches!(err, ConfigError::Parse(_)));
    }
}
