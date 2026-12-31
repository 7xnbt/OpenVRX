//! Device model: identity, classes, descriptors and the generic input state that
//! providers publish into the registry.
//!
//! The runtime keeps every tracked object in one flat namespace (like SteamVR's
//! `TrackedDeviceIndex`) but with a stronger type for its class so the input,
//! compositor and dashboard code can dispatch without string matching.

use std::collections::BTreeMap;
use std::sync::Arc;

use glam::{Quat, Vec3};
use serde::{Deserialize, Serialize};

/// Stable numeric id of a device within the runtime.
///
/// Ids are handed out by the [`crate::registry::DeviceRegistry`] and stay valid
/// for the lifetime of a device, including across IPC reconnects (the registry
/// is the authority, clients cache a snapshot).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct DeviceId(pub u32);

impl DeviceId {
    /// Sentinel "no device" value.
    pub const INVALID: DeviceId = DeviceId(u32::MAX);
    /// True when this id does not reference a device.
    pub const fn is_invalid(&self) -> bool {
        self.0 == u32::MAX
    }
}

impl std::fmt::Display for DeviceId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.is_invalid() {
            write!(f, "#invalid")
        } else {
            write!(f, "#{}", self.0)
        }
    }
}

/// Role a device plays in the system.  A single physical device may carry more
/// than one role (e.g. a headset that also provides the audio sink).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum DeviceClass {
    /// Head mounted display with stereo output.
    HeadMountedDisplay,
    /// Handheld tracked controller.
    Controller,
    /// Generic body tracker or accessory puck.
    GenericTracker,
    /// Lighthouse / SteamVR tracking reference (base station).
    TrackingReference,
    /// A device that only redirects the desktop (virtual display).
    DisplayRedirect,
    /// Any other enumerated accessory.
    Accessory,
    /// A base station discovered but not yet calibrated.
    Unclassified,
}

impl DeviceClass {
    /// True for devices that contribute a rendered eye view.
    pub const fn is_display(self) -> bool {
        matches!(
            self,
            DeviceClass::HeadMountedDisplay | DeviceClass::DisplayRedirect
        )
    }

    /// True for devices that provide hand input.
    pub const fn is_controller(self) -> bool {
        matches!(self, DeviceClass::Controller)
    }

    /// True for devices that participate in lighthouse tracking.
    pub const fn is_tracked(self) -> bool {
        !matches!(self, DeviceClass::DisplayRedirect)
    }
}

/// Physical side a controller is held on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum Handedness {
    Left,
    Right,
    /// Ambiguous or user swappable; resolved per application.
    Any,
}

/// Static description of a device published by its provider.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DeviceDescriptor {
    /// Runtime assigned id.
    pub id: DeviceId,
    /// The class implemented by the device.
    pub class: DeviceClass,
    /// Hardware serial (unique per device, used as the stable key).
    pub serial: String,
    /// Human readable model name, e.g. "Vive. Controller DX".
    pub model: String,
    /// Manufacturer name.
    pub manufacturer: String,
    /// Tracking system reporting this device (e.g. "lighthouse", "inside-out").
    pub tracking_system: String,
    /// Id of the provider (driver) that owns the device.
    pub provider: String,
    /// Firmware / hardware revisions when known.
    #[serde(default)]
    pub firmware: String,
    /// Free-form registered interfaces, e.g. "controller", "display", "battery".
    #[serde(default)]
    pub interfaces: Vec<String>,
    /// True for devices that auto-activate without user intervention.
    #[serde(default)]
    pub autospawn: bool,
    /// Handedness hint for controllers.
    #[serde(default)]
    pub handedness: Option<Handedness>,
    /// How front-ends should draw the device.
    #[serde(default)]
    pub appearance: DeviceAppearance,
}

/// Which artwork depicts a device, in SteamVR's terms: front-ends load the
/// render model and status icons from the user's SteamVR install and fall
/// back to SteamVR's generic ones when they are not there.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceAppearance {
    /// Render model name as in `Prop_RenderModelName_String`; may start
    /// with `{driver}` to name the driver that ships it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub render_model: Option<String>,
    /// Driver whose status icons depict the device (`htc`, `oasis`, ...).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon_driver: Option<String>,
    /// Key in that driver's status icon table (`HMD`, a model number, ...).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon_key: Option<String>,
    /// The icons themselves, where the driver names them: the paths in its
    /// `Prop_NamedIconPathDevice*` properties, by the property's name.  They
    /// come before the table, since a driver such as ALVR's lets its
    /// user choose them.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub status_icons: BTreeMap<String, String>,
}

impl DeviceAppearance {
    /// Appearance with a render model and an icon driver/key.
    pub fn new(render_model: Option<&str>, icon_driver: Option<&str>, icon_key: Option<&str>) -> Self {
        DeviceAppearance {
            render_model: render_model.map(str::to_owned),
            icon_driver: icon_driver.map(str::to_owned),
            icon_key: icon_key.map(str::to_owned),
            status_icons: BTreeMap::new(),
        }
    }
}

impl DeviceDescriptor {
    /// True when the device advertises the named interface.
    pub fn provides(&self, interface: &str) -> bool {
        self.interfaces.iter().any(|i| i == interface)
    }
}

/// Generic per-device input sample.
///
/// Providers fill this in; the [`crate::registry`] publishes it and
/// higher layers (openvrx-input, the OpenVR/OpenXR shims) project it into their
/// native representation.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct InputState {
    /// Digital buttons by name ("trigger", "grip", "menu", "system", ...).
    #[serde(default)]
    pub buttons: BTreeMap<String, bool>,
    /// Analog channels in their own units (trigger 0..1, thumbstick x/y -1..1).
    #[serde(default)]
    pub axes: BTreeMap<String, f32>,
    /// Finger curl values for skeletal hands, 0..1.
    #[serde(default)]
    pub finger_curl: BTreeMap<String, f32>,
    /// Hand tracking ROIs / confidences for inside-out hand input.
    #[serde(default)]
    pub hand_confidence: Option<f32>,
}

impl InputState {
    /// Read a digital button by name.
    pub fn button(&self, name: &str) -> bool {
        self.buttons.get(name).copied().unwrap_or(false)
    }
    /// Read an analog axis by name.
    pub fn axis(&self, name: &str) -> Option<f32> {
        self.axes.get(name).copied()
    }
}

/// Battery level as reported by the device or its driver.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct BatteryStatus {
    /// 0..1 fraction, or `None` when the device cannot report it.
    pub level: Option<f32>,
    /// True while charging.
    pub charging: bool,
}

/// Immutable snapshot of a device for UI and IPC consumers.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DeviceSnapshot {
    /// Device identity and capabilities.
    pub descriptor: DeviceDescriptor,
    /// True when the device's provider currently reports it as connected.
    pub connected: bool,
    /// Latest pose published by the provider.
    pub pose: crate::pose::Pose,
    /// Latest input sample.
    pub input: InputState,
    /// Battery level when reported.
    #[serde(default)]
    pub battery: Option<BatteryStatus>,
    /// When the device was registered.
    pub first_seen: crate::time::Timestamp,
    /// When the provider last pushed an update for this device.
    pub last_update: crate::time::Timestamp,
    /// True while applications may use the device (user toggle).
    #[serde(default = "default_true")]
    pub activated: bool,
    /// Number of poses the provider has published for this device since it
    /// was registered.  Consumers derive the real update rate from it
    /// (polling only ever sees a subsample of the stream).
    #[serde(default)]
    pub pose_updates: u64,
    /// Display modes the device reports (headsets only; empty otherwise).
    #[serde(default)]
    pub display_modes: Vec<DisplayMode>,
    /// Tracking quality measured by the provider's tracking pipeline, when
    /// the provider runs one for this device.
    #[serde(default)]
    pub quality: Option<TrackingQualityInfo>,
    /// The device's driver says it can turn it off
    /// (`Prop_DeviceCanPowerOff_Bool`), as SteamVR's "Turn off" needs.
    #[serde(default)]
    pub can_power_off: bool,
    /// Headsets only: the distance between the lenses in metres as the
    /// headset reports it (`Prop_UserIpdMeters_Float`).  It follows the
    /// headset's own IPD slider, also while OpenVRX draws the eyes at the
    /// user's IPD override.
    #[serde(default)]
    pub ipd: Option<f32>,
}

fn default_true() -> bool {
    true
}

/// Tracking quality of one device, as measured by its tracking pipeline.
///
/// Every value is a measurement over the provider's recent samples; nothing
/// here is estimated by the consumer.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct TrackingQualityInfo {
    /// Positional jitter of the published pose (millimetres RMS).
    pub position_jitter_mm: f32,
    /// Angular jitter (milliradians RMS).
    pub angular_jitter_mrad: f32,
    /// Measurement age at publication (milliseconds).
    pub latency_ms: f32,
    /// Fraction of observations the outlier gate rejected (0..1).
    pub rejection_rate: f32,
    /// Filter residual (millimetres).
    pub residual_mm: f32,
    /// Accepted observations per second.
    pub observation_rate_hz: f32,
    /// Overall confidence (0..1).
    pub confidence: f32,
    /// What the user's tracking filter does to the device, while it has one
    /// that has been running for a moment.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub filter: Option<FilterEffect>,
}

/// What a tracking filter does to the poses of a device, measured by
/// comparing every pose the driver reported with the one that was published
/// for it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct FilterEffect {
    /// How much the device shook while it was last held still.
    pub jitter: Option<JitterChange>,
    /// How far the published position trailed behind the driver's while the
    /// device last moved, in milliseconds.  Without `ahead_ms`.
    pub position_delay_ms: Option<f32>,
    /// The same for rotation.
    pub rotation_delay_ms: Option<f32>,
    /// So much farther ahead the poses are predicted.
    pub ahead_ms: f32,
    /// The device is quiet enough now to measure its jitter.
    pub still: bool,
    /// It rests, and the filter holds it where it is.
    pub holding: bool,
    /// Its tracking is lost at the moment, and the filter goes on without it.
    pub bridging: bool,
    /// Losses of tracking that were bridged so far.
    pub bridged: u32,
    /// Poses left out as jumps so far.
    pub jumps: u32,
}

/// Jitter as it came from the driver and as it was published: how far the
/// poses are from an even movement over a fraction of a second, RMS.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct JitterChange {
    /// Millimetres.
    pub position_before_mm: f32,
    pub position_after_mm: f32,
    /// Degrees.
    pub rotation_before_deg: f32,
    pub rotation_after_deg: f32,
}

/// Helper: a reference counted handle to a device descriptor.
pub type DeviceRef = Arc<DeviceDescriptor>;

/// The transform the runtime reports poses in.
pub type TrackingSpaceTransform = (Vec3, Quat);

/// Description of an available display mode for a headset backend.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct DisplayMode {
    /// Per-eye width in pixels.
    pub width: u32,
    /// Per-eye height in pixels.
    pub height: u32,
    /// Refresh rate in Hz (may be fractional, stored as millihertz).
    pub refresh_mhz: u32,
}

impl DisplayMode {
    /// Build a display mode from integer refresh rate.
    pub const fn new(width: u32, height: u32, refresh_hz: u32) -> Self {
        Self {
            width,
            height,
            refresh_mhz: refresh_hz * 1000,
        }
    }

    /// Refresh rate in Hz.
    pub const fn refresh_hz(&self) -> f32 {
        self.refresh_mhz as f32 / 1000.0
    }

    /// Reward-resolution target used for render scaling.
    pub const fn pixels_per_frame(&self) -> u64 {
        self.width as u64 * self.height as u64 * 2
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_quality_without_a_filter_is_written_and_read_as_before() {
        let quality = TrackingQualityInfo { latency_ms: 2.0, ..Default::default() };
        let text = serde_json::to_string(&quality).unwrap();
        assert!(!text.contains("filter"), "{text}");
        assert_eq!(serde_json::from_str::<TrackingQualityInfo>(&text).unwrap(), quality);
    }

    fn descriptor() -> DeviceDescriptor {
        DeviceDescriptor {
            id: DeviceId(3),
            class: DeviceClass::Controller,
            serial: "SN123".into(),
            model: "Knuckles".into(),
            manufacturer: "Valve".into(),
            tracking_system: "lighthouse".into(),
            provider: "lighthouse-sim".into(),
            firmware: "1".into(),
            interfaces: vec!["controller".into(), "haptics".into()],
            autospawn: true,
            handedness: Some(Handedness::Left),
            appearance: Default::default(),
        }
    }

    #[test]
    fn ids_display_and_compare() {
        assert_eq!(DeviceId::INVALID.to_string(), "#invalid");
        assert_eq!(DeviceId(4).to_string(), "#4");
        assert!(DeviceId::INVALID.is_invalid());
        assert!(DeviceId(0) < DeviceId(1));
    }

    #[test]
    fn interfaces_are_queried_by_name() {
        let d = descriptor();
        assert!(d.provides("haptics"));
        assert!(!d.provides("display"));
    }

    #[test]
    fn input_state_reads_named_channels() {
        let mut input = InputState::default();
        input.buttons.insert("trigger".into(), true);
        input.axes.insert("trigger".into(), 0.75);
        assert!(input.button("trigger"));
        assert!(!input.button("grip"));
        assert_eq!(input.axis("trigger"), Some(0.75));
    }

    #[test]
    fn display_mode_reports_refresh_rate() {
        let mode = DisplayMode::new(1440, 1600, 120);
        assert_eq!(mode.refresh_hz(), 120.0);
        assert_eq!(mode.pixels_per_frame(), 1440 * 1600 * 2);
    }
}