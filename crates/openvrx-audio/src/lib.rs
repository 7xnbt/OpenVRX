//! Audio: device discovery, headset output routing and microphone selection.
//!
//! SteamVR exposes the headset as an audio device so games just "use the VR
//! one".  We do the same via [`cpal`] device enumeration: the runtime picks the
//! output/input device matching the connected headset (or a user override),
//! switches it on hotplug, and mirrors to the desktop when asked.
//!
//! The crate owns *which* device and *how* it is configured; the actual audio
//! callbacks belong to the applications/OpenXR layer (which owns the OpenAL /
//! spatial audio), because the runtime never runs an audio thread of its own.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use openvrx_core::logging;

pub mod mirror;
#[cfg(target_os = "linux")]
pub mod pulse;
pub mod route;
pub mod service;
#[cfg(target_os = "linux")]
pub mod sounds;
#[cfg(target_os = "macos")]
#[path = "sounds_macos.rs"]
pub mod sounds;
#[cfg(windows)]
pub mod wasapi;

pub use route::{Endpoint, Endpoints, Flow, HeadsetEndpoints, Request, Router};
pub use service::{AudioService, Wanted};

/// Play the system's warning sound without waiting for it.
pub fn play_warning() {
    #[cfg(windows)]
    wasapi::play_warning();
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    {
        let play = || sounds::play_event(sounds::Event::Warning).unwrap_or_else(|why| tracing::warn!("no warning sound: {why}"));
        if let Err(error) = std::thread::Builder::new().name("openvrx-warning".into()).spawn(play) {
            tracing::warn!(%error, "couldn't start a thread to play a sound");
        }
    }
}

/// Errors the audio layer reports.
#[derive(Debug, thiserror::Error)]
pub enum AudioError {
    /// The host has no audio device at all.
    #[error("the system has no usable audio device: {0}")]
    NoDevice(String),
    /// Enumeration failed.
    #[error("cannot enumerate audio devices: {0}")]
    Enumeration(String),
    /// Nobody can switch the default devices here.
    #[error("OpenVRX doesn't switch sound devices on macOS")]
    Unsupported,
    /// The requested device is gone.
    #[error("audio device `{0}` is not connected")]
    DeviceGone(String),
    /// Deserialization of the device list failed (should not happen).
    #[error("audio state is corrupt: {0}")]
    Corrupt(String),
}

/// One audio device as reported by the OS.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AudioDevice {
    /// Stable id: the OS device id, or name when the OS gives none.
    pub id: String,
    /// Human readable name.
    pub name: String,
    /// Output or input.
    pub direction: AudioDirection,
    /// True while the device is plugged in.
    pub connected: bool,
}

/// Input or output device.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum AudioDirection {
    /// Playback device (headset speakers, desktop speakers).
    Output,
    /// Capture device (headset microphone, headset mic array).
    Input,
}

/// The audio routing configuration the runtime exposes to the UI.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AudioConfig {
    /// Selected output device id (empty = automatic).
    pub output_device: String,
    /// Selected input device id (empty = automatic).
    pub input_device: String,
    /// Switch when a headset connects or disconnects.
    pub auto_switch: bool,
    /// Mirror headset audio to the desktop output.
    pub mirror_to_desktop: bool,
}

/// The audio subsystem: enumerates devices and resolves what to use.
#[derive(Debug)]
pub struct AudioSubsystem {
    config: AudioConfig,
    /// Devices seen most recently, by id.
    devices: BTreeMap<String, AudioDevice>,
    /// Last enumeration time for staleness reporting.
    last_enumeration: Option<std::time::Instant>,
}

impl Default for AudioSubsystem {
    fn default() -> Self {
        Self::new()
    }
}

impl AudioSubsystem {
    /// Create the subsystem with default (automatic) configuration.
    pub fn new() -> Self {
        Self {
            config: AudioConfig {
                output_device: String::new(),
                input_device: String::new(),
                auto_switch: true,
                mirror_to_desktop: false,
            },
            devices: BTreeMap::new(),
            last_enumeration: None,
        }
    }

    /// Current configuration.
    pub fn config(&self) -> &AudioConfig {
        &self.config
    }

    /// Replace the configuration.
    pub fn set_config(&mut self, config: AudioConfig) {
        self.config = config;
    }

    /// Enumerate the OS's audio devices.
    ///
    /// A host with no audio devices at all is reported (the runtime then runs
    /// without audio instead of crashing).
    pub fn enumerate(&mut self) -> Result<Vec<AudioDevice>, AudioError> {
        #[cfg(target_os = "linux")]
        let unanswered = match Self::of_the_sound_server() {
            Ok(found) => {
                self.devices = found.iter().map(|device| (device.id.clone(), device.clone())).collect();
                self.last_enumeration = Some(std::time::Instant::now());
                return Ok(found);
            }
            Err(error) => error,
        };
        use cpal::traits::{DeviceTrait, HostTrait};
        let host = cpal::default_host();
        let mut found = BTreeMap::new();
        let devices = host
            .devices()
            .map_err(|e| AudioError::Enumeration(e.to_string()))?;
        let mut any = false;
        for device in devices {
            any = true;
            let name = device
                .name()
                .unwrap_or_else(|_| "unnamed device".to_string());
            // A device is an output (or input) if it offers at least one
            // stream configuration in that direction.  (The config query
            // itself succeeds for every endpoint on WASAPI, so `is_ok()`
            // alone would list each device as both.)
            let directions = [
                (
                    AudioDirection::Output,
                    device.supported_output_configs().map(|mut c| c.next().is_some()).unwrap_or(false),
                ),
                (
                    AudioDirection::Input,
                    device.supported_input_configs().map(|mut c| c.next().is_some()).unwrap_or(false),
                ),
            ];
            for (direction, supported) in directions {
                if supported {
                    found.insert(
                        format!("{direction:?}:{name}"),
                        AudioDevice {
                            id: format!("{direction:?}:{name}"),
                            name: name.clone(),
                            direction,
                            connected: true,
                        },
                    );
                }
            }
        }
        #[cfg(target_os = "linux")]
        if !any {
            return Err(AudioError::NoDevice(format!("ALSA has none, and the sound server didn't answer ({unanswered})")));
        }
        #[cfg(not(target_os = "linux"))]
        if !any {
            return Err(AudioError::NoDevice("cpal reported no devices".into()));
        }
        self.devices = found.clone();
        self.last_enumeration = Some(std::time::Instant::now());
        Ok(found.into_values().collect())
    }

    /// The devices as [`pulse::PulseEndpoints`] names them, which has to find
    /// the one the user chooses.
    #[cfg(target_os = "linux")]
    fn of_the_sound_server() -> Result<Vec<AudioDevice>, AudioError> {
        let mut server = pulse::PulseEndpoints::new()?;
        let mut found = BTreeMap::new();
        for (flow, direction) in [(Flow::Playback, AudioDirection::Output), (Flow::Recording, AudioDirection::Input)] {
            for Endpoint { name, .. } in server.list(flow)? {
                let id = format!("{direction:?}:{name}");
                found.insert(id.clone(), AudioDevice { id, name, direction, connected: true });
            }
        }
        if found.is_empty() {
            return Err(AudioError::NoDevice("the sound server has none".into()));
        }
        Ok(found.into_values().collect())
    }

    /// All devices from the last enumeration.
    pub fn devices(&self) -> Vec<AudioDevice> {
        self.devices.values().cloned().collect()
    }

    /// Devices of one direction.
    pub fn devices_of(&self, direction: AudioDirection) -> Vec<AudioDevice> {
        self.devices
            .values()
            .filter(|d| d.direction == direction)
            .cloned()
            .collect()
    }

    /// Resolve which output device should be active, preferring the user's
    /// selection, then the headset hint, then the system default.
    pub fn resolve_output(&self, headset_hint: Option<&str>) -> Option<&AudioDevice> {
        self.resolve(self.config.output_device.as_str(), headset_hint, AudioDirection::Output)
    }

    /// Resolve which input device should be active.
    pub fn resolve_input(&self, headset_hint: Option<&str>) -> Option<&AudioDevice> {
        self.resolve(self.config.input_device.as_str(), headset_hint, AudioDirection::Input)
    }

    fn resolve(
        &self,
        selection: &str,
        headset_hint: Option<&str>,
        direction: AudioDirection,
    ) -> Option<&AudioDevice> {
        let candidates: Vec<&AudioDevice> = self
            .devices
            .values()
            .filter(|d| d.direction == direction && d.connected)
            .collect();
        if !selection.is_empty() {
            if let Some(device) = candidates.iter().find(|d| d.id == selection) {
                return Some(device);
            }
            // The selected device vanished: fall through to automatic instead
            // of silently playing to nothing.
            tracing::warn!(selection, "selected audio device is not connected; using automatic");
        }
        if self.config.auto_switch || selection.is_empty() {
            if let Some(hint) = headset_hint {
                if let Some(device) = candidates.iter().find(|d| d.name.contains(hint)) {
                    return Some(device);
                }
            }
        }
        // No match: the OS default is the honest answer, and the caller
        // (cpal's own default device resolution) is the source of truth here.
        None
    }

    /// True when at least one output device exists.
    pub fn has_output(&self) -> bool {
        !self.devices_of(AudioDirection::Output).is_empty()
    }

    /// True when at least one input device exists.
    pub fn has_input(&self) -> bool {
        !self.devices_of(AudioDirection::Input).is_empty()
    }
}

/// Where the headset's audio comes from, for automatic switching.
///
/// The device manager maps "connected headset" to this hint; the audio layer
/// then prefers a matching OS device.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeadsetAudioHint {
    /// Substring the headset's OS audio device name contains.
    pub name_match: String,
    /// True when the headset is connected right now.
    pub connected: bool,
}

/// Simple spatial audio configuration exposed to applications.
///
/// The runtime does not render spatial audio itself (that belongs to the
/// application's OpenAL/Steam Audio integration); it publishes where the
/// listener is, which is what a spatial renderer needs from the runtime.
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
pub struct SpatialListener {
    /// Listener position in tracking space.
    pub position: [f32; 3],
    /// Listener forward direction.
    pub forward: [f32; 3],
    /// Listener up direction.
    pub up: [f32; 3],
}

impl SpatialListener {
    /// Build a listener from a head pose.
    pub fn from_pose(pose: &openvrx_core::pose::Pose) -> Self {
            let forward = pose.transform_vector(glam::Vec3::NEG_Z);
        let up = pose.transform_vector(glam::Vec3::Y);
        Self {
            position: pose.position.to_array(),
            forward: forward.to_array(),
            up: up.to_array(),
        }
    }

    /// Convert to the OpenAL style vec3 pair used by most renderers.
    pub fn to_openal(&self) -> ([f32; 3], [f32; 3]) {
        (self.position, self.forward)
    }
}

/// Location of the audio state file (routing preferences survive restarts).
pub fn config_path() -> std::path::PathBuf {
    logging::runtime_dir().join("audio.toml")
}

/// Persist the audio configuration.
pub fn save_config(config: &AudioConfig, path: &std::path::Path) -> Result<(), AudioError> {
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let text = toml::to_string_pretty(config)
        .map_err(|e| AudioError::Corrupt(e.to_string()))?;
    std::fs::write(path, text).map_err(|e| AudioError::Corrupt(e.to_string()))
}

/// Load the audio configuration.
pub fn load_config(path: &std::path::Path) -> Result<AudioConfig, AudioError> {
    if !path.exists() {
        return Ok(AudioConfig::default());
    }
    let text = std::fs::read_to_string(path).map_err(|e| AudioError::Corrupt(e.to_string()))?;
    toml::from_str(&text).map_err(|e| AudioError::Corrupt(e.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enumeration_reports_directions() {
        let mut audio = AudioSubsystem::new();
        match audio.enumerate() {
            Ok(devices) => {
                assert!(!devices.is_empty(), "enumeration returned nothing");
                for device in &devices {
                    assert!(!device.id.is_empty());
                    assert!(!device.name.is_empty());
                }
                // A CI machine may have only output; the API stays honest.
                assert!(audio.has_output() || audio.has_input());
            }
            Err(AudioError::NoDevice(_)) => {
                // An audio-less host is a legitimate configuration.
            }
            Err(err) => panic!("unexpected error: {err}"),
        }
    }

    #[test]
    fn user_selection_wins_when_connected() {
        let mut audio = AudioSubsystem::new();
        let device = AudioDevice {
            id: "Output:Headset".into(),
            name: "Headset".into(),
            direction: AudioDirection::Output,
            connected: true,
        };
        audio.devices.insert(device.id.clone(), device.clone());
        audio.config.output_device = "Output:Headset".into();
        assert_eq!(audio.resolve_output(None), Some(&device));
    }

    #[test]
    fn missing_selection_falls_back_to_headset_hint_then_defaults() {
        let mut audio = AudioSubsystem::new();
        audio.devices.insert(
            "Output:Speakers".into(),
            AudioDevice {
                id: "Output:Speakers".into(),
                name: "Desktop Speakers".into(),
                direction: AudioDirection::Output,
                connected: true,
            },
        );
        audio
            .devices
            .insert(
                "Output:Index".into(),
                AudioDevice {
                    id: "Output:Index".into(),
                    name: "Valve Index HMD".into(),
                    direction: AudioDirection::Output,
                    connected: true,
                },
            );
        // A stale selection falls through to the headset hint.
        audio.config.output_device = "Output:Gone".into();
        let resolved = audio.resolve_output(Some("Index")).unwrap();
        assert_eq!(resolved.name, "Valve Index HMD");
    }

    #[test]
    fn spatial_listener_derives_directions_from_pose() {
        let pose = openvrx_core::pose::Pose::stationary(
            glam::Vec3::new(0.0, 1.6, 0.0),
            glam::Quat::from_rotation_y(std::f32::consts::FRAC_PI_2),
            openvrx_core::time::Timestamp::ZERO,
        );
        let listener = SpatialListener::from_pose(&pose);
        assert_eq!(listener.position, [0.0, 1.6, 0.0]);
        // Looking down -Z rotated by +90 deg about Y points along -X.
        assert!(listener.forward[0] < -0.99);
        assert!(listener.forward[1].abs() < 0.01);
    }

    #[test]
    fn config_round_trips() {
        let dir = std::env::temp_dir().join("openvrx-audio-test");
        let path = dir.join("audio.toml");
        let config = AudioConfig {
            output_device: "Output:Index".into(),
            input_device: "Input:Index".into(),
            auto_switch: false,
            mirror_to_desktop: true,
        };
        save_config(&config, &path).unwrap();
        assert_eq!(load_config(&path).unwrap(), config);
        let _ = std::fs::remove_dir_all(&dir);
    }
}