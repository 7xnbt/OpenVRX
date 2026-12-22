//! Simulated hardware: run the whole runtime with no VR headset attached.
//!
//! Two backends live here, both real implementations of the runtime's provider
//! traits (no test-only shortcuts):
//!
//! * [`SimulatedHeadsetProvider`] — a headset + controllers driven by a scripted
//!   motion scenario, publishing poses and input at realistic rates, and
//! * [`SimulatedLighthouseSource`] — a [`openvrx_lighthouse::SweepSource`] that
//!   synthesizes *sweeps* (like real photodiode flashes) for the lighthouse
//!   tracker, which then solves the same non-linear least squares problem it
//!   solves with real hardware.
//!
//! Because the simulator feeds the real pipeline, the end-to-end behavior is
//! what CI validates: poses published, quality reported, benchmarks measured —
//! all without a device on the desk.

use std::collections::BTreeMap;
use std::sync::Mutex;

pub mod display;
pub mod profiles;
pub use display::SimulatedDisplay;
pub use profiles::{HardwareProfile, ProfileSpec};
/// Base station generation (re-exported for front-ends describing profiles).
pub use openvrx_lighthouse::solver::Generation;

use openvrx_core::components::HapticEvent;
use openvrx_core::device::{
    BatteryStatus, DeviceAppearance, DeviceClass, DeviceDescriptor, DeviceId, DisplayMode, Handedness,
    InputState, TrackingQualityInfo,
};
use openvrx_core::error::OpenResult;
use openvrx_core::pose::{Pose, TrackingResult};
use openvrx_core::provider::{DeviceProvider, ProviderContext, ProviderInfo};
use openvrx_core::time::{TimeSource, Timestamp};
use openvrx_lighthouse::provider::{SweepSampleBatch, SweepSource};
use openvrx_lighthouse::solver::{synthesize_samples, BaseStationState, SensorLayout, SweepSample};
use openvrx_tracking::pipeline::{TrackingConfig, TrackingPipeline};

/// A scripted motion for a simulated device.
#[derive(Debug, Clone, Copy)]
pub enum MotionScript {
    /// Standing perfectly still (jitter tests).
    Still,
    /// Linear motion at `speed` m/s along +X.
    Linear { speed: f32 },
    /// Circular motion in the XZ plane.
    Circle { radius: f32, period_secs: f32 },
    /// Head-bob motion (the motion-sickness generator).
    Bob { amplitude: f32, freq_hz: f32 },
    /// Natural idle sway around the start point: one slow sinusoid per axis
    /// (amplitude in metres, period in seconds), like a person standing and
    /// shifting their weight.  Bounded, so a long-running session stays put.
    Sway { amplitude: [f32; 3], period_secs: [f32; 3] },
}

impl MotionScript {
    /// Device position at time `t` (seconds since start).
    pub fn position_at(&self, t: f32, start: [f32; 3]) -> [f32; 3] {
        let mut position = start;
        match *self {
            MotionScript::Still => {}
            MotionScript::Linear { speed } => position[0] += speed * t,
            MotionScript::Circle { radius, period_secs } => {
                let angle = 2.0 * std::f32::consts::PI * t / period_secs;
                position[0] += radius * angle.cos();
                position[2] += radius * angle.sin();
            }
            MotionScript::Bob { amplitude, freq_hz } => {
                position[1] += amplitude * (2.0 * std::f32::consts::PI * freq_hz * t).sin();
            }
            MotionScript::Sway { amplitude, period_secs } => {
                for axis in 0..3 {
                    // Distinct phases so the axes do not move in lock step.
                    let phase = axis as f32 * 1.7;
                    position[axis] += amplitude[axis]
                        * (2.0 * std::f32::consts::PI * t / period_secs[axis].max(0.1) + phase).sin();
                }
            }
        }
        position
    }
}

/// A scripted orientation for a simulated device.
#[derive(Debug, Clone, Copy)]
pub enum OrientationScript {
    /// Constant orientation (radians; yaw about +Y, pitch about +X, roll about +Z).
    Fixed { yaw: f32, pitch: f32, roll: f32 },
    /// Looking around: yaw and pitch oscillate around a base attitude, with a
    /// little roll, the way a head or a held controller drifts.
    LookAround {
        /// Base yaw (radians).
        yaw: f32,
        /// Base pitch (radians, negative looks down).
        pitch: f32,
        /// Yaw swing amplitude (radians).
        yaw_amplitude: f32,
        /// Pitch swing amplitude (radians).
        pitch_amplitude: f32,
        /// Period of the yaw swing (seconds).
        period_secs: f32,
    },
}

impl OrientationScript {
    /// Identity orientation.
    pub const IDENTITY: OrientationScript = OrientationScript::Fixed {
        yaw: 0.0,
        pitch: 0.0,
        roll: 0.0,
    };

    /// Device orientation at time `t` (seconds since start).
    pub fn orientation_at(&self, t: f32) -> glam::Quat {
        let tau = 2.0 * std::f32::consts::PI;
        let (yaw, pitch, roll) = match *self {
            OrientationScript::Fixed { yaw, pitch, roll } => (yaw, pitch, roll),
            OrientationScript::LookAround {
                yaw,
                pitch,
                yaw_amplitude,
                pitch_amplitude,
                period_secs,
            } => {
                let period = period_secs.max(0.1);
                (
                    yaw + yaw_amplitude * (tau * t / period).sin(),
                    pitch + pitch_amplitude * (tau * t / (period * 0.61) + 0.9).sin(),
                    0.06 * (tau * t / (period * 1.37) + 2.1).sin(),
                )
            }
        };
        glam::Quat::from_euler(glam::EulerRot::YXZ, yaw, pitch, roll)
    }
}

/// One simulated device.
#[derive(Debug, Clone)]
pub struct SimulatedDevice {
    /// Serial.
    pub serial: String,
    /// Model name.
    pub model: String,
    /// Device class.
    pub class: DeviceClass,
    /// Motion script.
    pub script: MotionScript,
    /// Starting position.
    pub start: [f32; 3],
    /// Orientation script.
    pub orientation: OrientationScript,
    /// Which input components to publish.
    pub input_pattern: InputPattern,
    /// Which hand a controller belongs to.
    pub handedness: Option<Handedness>,
    /// Battery level at start (`None` for tethered devices).
    pub battery: Option<f32>,
    /// Render model and icon set front-ends should show.
    pub appearance: DeviceAppearance,
}

/// A scripted input pattern for a simulated controller.
#[derive(Debug, Clone, Copy)]
pub enum InputPattern {
    /// Nothing pressed.
    Idle,
    /// Trigger held at 60%.
    TriggerHalf,
    /// Trigger sweeping 0..1 at 1 Hz.
    TriggerSweep,
    /// Menu button toggling at 0.5 Hz.
    MenuBlink,
}

impl InputPattern {
    /// Fill an input state at time `t`.
    pub fn apply(&self, input: &mut InputState, t: f32) {
        match self {
            InputPattern::Idle => {}
            InputPattern::TriggerHalf => {
                *input.axes.entry("trigger".into()).or_insert(0.0) = 0.6;
            }
            InputPattern::TriggerSweep => {
                let value = (t * 1.0).fract();
                *input.axes.entry("trigger".into()).or_insert(0.0) = value;
            }
            InputPattern::MenuBlink => {
                let pressed = (t * 0.5) as i32 % 2 == 0;
                *input.buttons.entry("menu".into()).or_insert(false) = pressed;
            }
        }
    }
}

/// Configuration of the simulator.
#[derive(Debug, Clone, Default)]
pub struct SimulatorConfig {
    /// Devices to simulate.
    pub devices: Vec<SimulatedDevice>,
    /// Lighthouse base stations to simulate (for lighthouse scenarios).
    pub base_stations: Vec<BaseStationState>,
    /// Sensor layout used by lighthouse-simulated devices.
    pub sensor_layout: Option<SensorLayout>,
    /// Display modes of the headset (empty: [`simulated_display_modes`]).
    pub display_modes: Vec<DisplayMode>,
    /// The product being imitated.
    pub profile: HardwareProfile,
}

/// A provider that publishes simulated devices.
pub struct SimulatedHeadsetProvider {
    config: SimulatorConfig,
    time: std::sync::Arc<dyn TimeSource>,
    /// Serial -> device id.
    ids: Mutex<BTreeMap<String, DeviceId>>,
    /// Start time of the simulation.
    started_at: Mutex<Option<Timestamp>>,
    /// Deterministic RNG state (xorshift).
    rng: Mutex<u64>,
    /// Tracking tuning (live-updatable).
    tracking: std::sync::RwLock<TrackingConfig>,
    /// Serial -> tracking pipeline: simulated measurements go through the
    /// same filter/prediction stack as real hardware.
    pipelines: Mutex<BTreeMap<String, TrackingPipeline>>,
    /// The headset's display.
    display: std::sync::Arc<SimulatedDisplay>,
}

impl SimulatedHeadsetProvider {
    /// Create the provider.
    pub fn new(config: SimulatorConfig) -> Self {
        Self::with_tracking(config, TrackingConfig::default())
    }

    /// Create the provider with custom tracking tuning.
    pub fn with_tracking(config: SimulatorConfig, tracking: TrackingConfig) -> Self {
        let mode = config.display_modes.first().copied().unwrap_or(DisplayMode::new(1440, 1600, 90));
        Self {
            display: std::sync::Arc::new(SimulatedDisplay::new([mode.width, mode.height], mode.refresh_hz())),
            config,
            time: std::sync::Arc::new(openvrx_core::time::SystemClock::new()),
            ids: Mutex::new(BTreeMap::new()),
            started_at: Mutex::new(None),
            rng: Mutex::new(0x2545F4914F6CDD1D),
            tracking: std::sync::RwLock::new(tracking),
            pipelines: Mutex::new(BTreeMap::new()),
        }
    }

    /// Elapsed simulation time in seconds.
    pub fn elapsed_secs(&self) -> f32 {
        let started = *self.started_at.lock().unwrap();
        match started {
            Some(start) => self.time.now().duration_since(start).as_secs_f32(),
            None => 0.0,
        }
    }

    fn next_noise(&self, amplitude: f32) -> f32 {
        let mut state = self.rng.lock().unwrap();
        let mut x = *state;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        *state = x;
        let unit = ((x >> 40) as f32) / ((1u64 << 24) as f32) - 0.5;
        unit * 2.0 * amplitude
    }

    /// Devices the provider is configured with.
    pub fn devices(&self) -> &[SimulatedDevice] {
        &self.config.devices
    }

    /// The headset's display.
    pub fn display(&self) -> &std::sync::Arc<SimulatedDisplay> {
        &self.display
    }

    /// The tracking tuning currently in effect.
    pub fn tracking(&self) -> TrackingConfig {
        self.tracking.read().unwrap().clone()
    }

    /// Re-tune every simulated device's tracking pipeline.
    pub fn set_tracking_config(&self, config: TrackingConfig) {
        for pipeline in self.pipelines.lock().unwrap().values_mut() {
            pipeline.reconfigure(config.clone());
        }
        *self.tracking.write().unwrap() = config;
    }
}

/// Display modes the simulated headset advertises (an Index-class panel).
pub fn simulated_display_modes() -> Vec<DisplayMode> {
    [80, 90, 120, 144]
        .into_iter()
        .map(|hz| DisplayMode::new(1440, 1600, hz))
        .collect()
}

impl ProviderInfo for SimulatedHeadsetProvider {
    fn provider_id(&self) -> &str {
        "simulator"
    }
    fn display_name(&self) -> &str {
        "Simulated Hardware"
    }
    fn version(&self) -> (u16, u16, u16) {
        (0, 1, 0)
    }
    fn is_simulation(&self) -> bool {
        true
    }
}

impl DeviceProvider for SimulatedHeadsetProvider {
    fn start(&self, ctx: &ProviderContext) -> OpenResult<()> {
        *self.started_at.lock().unwrap() = Some(ctx.now());
        for device in &self.config.devices {
            let descriptor = DeviceDescriptor {
                id: DeviceId::INVALID,
                class: device.class,
                serial: device.serial.clone(),
                model: device.model.clone(),
                manufacturer: "OpenVRX Simulator".into(),
                tracking_system: "simulated".into(),
                provider: self.provider_id().into(),
                firmware: "sim".into(),
                interfaces: match device.class {
                    DeviceClass::HeadMountedDisplay => vec!["display".into(), "tracked".into()],
                    DeviceClass::Controller => vec!["controller".into(), "haptics".into()],
                    _ => vec!["tracked".into()],
                },
                autospawn: true,
                handedness: device.handedness,
                appearance: device.appearance.clone(),
            };
            let entry = ctx.register_device(descriptor)?;
            if device.class == DeviceClass::HeadMountedDisplay {
                let modes = if self.config.display_modes.is_empty() {
                    simulated_display_modes()
                } else {
                    self.config.display_modes.clone()
                };
                ctx.publish_display_modes(entry.id(), modes);
                ctx.publish_display(entry.id(), Some(std::sync::Arc::clone(&self.display) as _));
            }
            self.ids.lock().unwrap().insert(device.serial.clone(), entry.id());
            self.pipelines
                .lock()
                .unwrap()
                .insert(device.serial.clone(), TrackingPipeline::new(self.tracking()));
        }
        Ok(())
    }

    fn stop(&self) {}

    fn poll(&self, ctx: &ProviderContext, _budget: std::time::Duration) {
        let t = self.elapsed_secs();
        let now = ctx.now();
        let ids = self.ids.lock().unwrap().clone();
        let mut pipelines = self.pipelines.lock().unwrap();
        for device in &self.config.devices {
            let Some(id) = ids.get(&device.serial) else {
                continue;
            };
            // The "measurement": scripted truth plus 0.5 mm of sensor noise.
            let mut position = device.script.position_at(t, device.start);
            for component in &mut position {
                *component += self.next_noise(0.0005);
            }
            let mut measured = Pose::identity_valid().with_result(TrackingResult::Valid);
            measured.position = [position[0], position[1], position[2]].into();
            measured.orientation = device.orientation.orientation_at(t);
            measured.timestamp = now;
            // Through the real tracking stack (gate, filter, prediction).
            let published = match pipelines.get_mut(&device.serial) {
                Some(pipeline) => {
                    pipeline.push_observation(measured, now);
                    pipeline.tick(now)
                }
                None => Some(measured),
            };
            match published {
                Some(pose) => ctx.publish_pose(*id, pose),
                None => {
                    let mut lost = Pose::default().with_result(TrackingResult::Lost);
                    lost.timestamp = now;
                    ctx.publish_pose(*id, lost);
                }
            }

            let mut input = InputState::default();
            device.input_pattern.apply(&mut input, t);
            ctx.publish_input(*id, input);
            // A slow, steady drain (6 % per ten minutes) so battery readouts
            // move like a real controller's.
            let battery = device.battery.map(|start| BatteryStatus {
                level: Some((start - 0.06 * t / 600.0).clamp(0.05, 1.0)),
                charging: false,
            });
            ctx.publish_battery(*id, battery);
        }
    }

    /// There is no motor to run, but a controller that can't vibrate would
    /// not be much of a simulation.
    fn trigger_haptic(&self, id: DeviceId, _component: Option<u32>, event: HapticEvent) -> bool {
        let ids = self.ids.lock().unwrap();
        let device = self.config.devices.iter().find(|d| ids.get(&d.serial) == Some(&id));
        let controller = device.filter(|d| d.class == DeviceClass::Controller);
        if let Some(controller) = controller {
            tracing::debug!(controller = controller.serial, ?event, "a simulated controller vibrates");
        }
        controller.is_some()
    }

    fn tracking_quality(&self, id: DeviceId) -> Option<TrackingQualityInfo> {
        let serial = self
            .ids
            .lock()
            .unwrap()
            .iter()
            .find(|(_, device)| **device == id)
            .map(|(serial, _)| serial.clone())?;
        self.pipelines
            .lock()
            .unwrap()
            .get(&serial)
            .map(|pipeline| pipeline.quality_info())
    }

    fn supports_class(&self, class: DeviceClass) -> bool {
        matches!(
            class,
            DeviceClass::HeadMountedDisplay | DeviceClass::Controller | DeviceClass::GenericTracker
        )
    }
}

/// A lighthouse sweep source that synthesizes timing-perfect sweeps.
///
/// This is the counterpart of a real photodiode: it turns a known device pose
/// into samples using the *inverse* of the solver, so the lighthouse tracker
/// then has to solve the same problem it faces with hardware.  If the tracker
/// works with this source, it works with the real thing (modulo the transport).
pub struct SimulatedLighthouseSource {
    base_stations: Vec<BaseStationState>,
    layout: SensorLayout,
    /// Device serial -> tracked pose (updated by whoever drives the sim).
    device_poses: Mutex<BTreeMap<String, ([f32; 3], [f32; 4])>>,
    /// Sample rate for the sweep generator (Hz).
    sweep_rate_hz: f32,
    time: std::sync::Arc<dyn TimeSource>,
    started_at: Mutex<Option<Timestamp>>,
    pipelines: Mutex<BTreeMap<String, SimulatedLighthousePipeline>>,
    /// Serial -> scripted motion (start position, motion, orientation).
    scripts: Mutex<BTreeMap<String, ([f32; 3], MotionScript, OrientationScript)>>,
}

/// Per-device simulated lighthouse state.
#[derive(Debug, Clone)]
struct SimulatedLighthousePipeline {
    /// Last generated sweep timestamps (per rotor), to schedule the next sweep.
    next_yaw: f32,
    next_pitch: f32,
}

impl ProviderInfo for SimulatedLighthouseSource {
    fn provider_id(&self) -> &str {
        "lighthouse-sim"
    }
    fn display_name(&self) -> &str {
        "Simulated Lighthouse"
    }
    fn version(&self) -> (u16, u16, u16) {
        (0, 1, 0)
    }
    fn is_simulation(&self) -> bool {
        true
    }
}

impl SimulatedLighthouseSource {
    /// Create the source for a device with the given sensor layout.
    pub fn new(serial: impl Into<String>, layout: SensorLayout, base_stations: Vec<BaseStationState>) -> Self {
        let serial = serial.into();
        Self {
            base_stations,
            layout,
            device_poses: Mutex::new(BTreeMap::from([(serial.clone(), ([0.0, 1.2, 0.0], [0.0, 0.0, 0.0, 1.0]))])),
            sweep_rate_hz: 50.0,
            time: std::sync::Arc::new(openvrx_core::time::SystemClock::new()),
            started_at: Mutex::new(None),
            pipelines: Mutex::new(BTreeMap::from([(
                serial,
                SimulatedLighthousePipeline {
                    next_yaw: 0.0,
                    next_pitch: 0.0,
                },
            )])),
            scripts: Mutex::new(BTreeMap::new()),
        }
    }

    /// Drive a simulated device with a motion and orientation script instead
    /// of a fixed pose.
    pub fn set_device_script(
        &self,
        serial: &str,
        start: [f32; 3],
        motion: MotionScript,
        orientation: OrientationScript,
    ) {
        self.scripts
            .lock()
            .unwrap()
            .insert(serial.to_string(), (start, motion, orientation));
    }

    /// Move a simulated device (position, orientation quaternion xyzw).
    pub fn set_device_pose(&self, serial: &str, position: [f32; 3], orientation: [f32; 4]) {
        self.device_poses
            .lock()
            .unwrap()
            .insert(serial.to_string(), (position, orientation));
    }

    /// Add another device sharing the same stations/layout.
    pub fn add_device(&self, serial: impl Into<String>) {
        let serial = serial.into();
        self.device_poses
            .lock()
            .unwrap()
            .entry(serial.clone())
            .or_insert(([0.0, 1.2, 0.0], [0.0, 0.0, 0.0, 1.0]));
        self.pipelines.lock().unwrap().entry(serial).or_insert(SimulatedLighthousePipeline {
            next_yaw: 0.0,
            next_pitch: 0.0,
        });
    }

    fn elapsed(&self) -> f32 {
        let started = *self.started_at.lock().unwrap();
        match started {
            Some(start) => self.time.now().duration_since(start).as_secs_f32(),
            None => 0.0,
        }
    }
}

impl SweepSource for SimulatedLighthouseSource {
    fn start(&self) -> OpenResult<()> {
        *self.started_at.lock().unwrap() = Some(self.time.now());
        Ok(())
    }

    fn stop(&self) {}

    fn drain(&self) -> Vec<SweepSampleBatch> {
        let t = self.elapsed();
        let period = 1.0 / self.sweep_rate_hz;
        // Scripted devices move before this frame's sweeps are synthesized.
        let scripted: Vec<(String, [f32; 3], [f32; 4])> = self
            .scripts
            .lock()
            .unwrap()
            .iter()
            .map(|(serial, (start, motion, orientation))| {
                (
                    serial.clone(),
                    motion.position_at(t, *start),
                    orientation.orientation_at(t).to_array(),
                )
            })
            .collect();
        for (serial, position, orientation) in scripted {
            self.set_device_pose(&serial, position, orientation);
        }
        let pose_snapshot: Vec<(String, [f32; 3], [f32; 4])> = self
            .device_poses
            .lock()
            .unwrap()
            .iter()
            .map(|(serial, (p, q))| (serial.clone(), *p, *q))
            .collect();
        let mut batches = Vec::new();
        let mut pipelines = self.pipelines.lock().unwrap();
        for (serial, position, orientation) in pose_snapshot {
            let Some(pipeline) = pipelines.get_mut(&serial) else {
                continue;
            };
            let device_pose = openvrx_lighthouse::solver::PoseEstimate {
                position: [position[0], position[1], position[2]].into(),
                orientation: glam::Quat::from_array(orientation),
            };
            // Generate sweeps whose timestamps have actually arrived.
            let mut samples: Vec<SweepSample> = Vec::new();
            if t >= pipeline.next_yaw {
                pipeline.next_yaw = t + period;
                samples.extend(synthesize_samples_for_rotor(
                    device_pose,
                    &self.layout,
                    &self.base_stations,
                    openvrx_lighthouse::solver::Rotor::Yaw,
                    Timestamp::from_ns((t * 1e9) as u64),
                ));
            }
            if t >= pipeline.next_pitch {
                pipeline.next_pitch = t + period * 2.0;
                samples.extend(synthesize_samples_for_rotor(
                    device_pose,
                    &self.layout,
                    &self.base_stations,
                    openvrx_lighthouse::solver::Rotor::Pitch,
                    Timestamp::from_ns((t * 1e9) as u64),
                ));
            }
            if !samples.is_empty() {
                batches.push(SweepSampleBatch {
                    serial,
                    samples,
                });
            }
        }
        batches
    }

    fn pop_base_stations(&self) -> Vec<BaseStationState> {
        self.base_stations.clone()
    }
}

/// Synthesize samples for one rotor only (the sweep schedule alternates).
fn synthesize_samples_for_rotor(
    device: openvrx_lighthouse::solver::PoseEstimate,
    layout: &SensorLayout,
    stations: &[BaseStationState],
    rotor: openvrx_lighthouse::solver::Rotor,
    timestamp: Timestamp,
) -> Vec<SweepSample> {
    synthesize_samples(device, layout, stations)
        .into_iter()
        .filter(|sample| sample.rotor == rotor)
        .map(|mut sample| {
            sample.timestamp = timestamp;
            sample
        })
        .collect()
}

/// A ready-to-use simulated environment: one headset, two controllers, two
/// base stations — the classic SteamVR room.
pub fn simulated_room() -> SimulatorConfig {
    simulated_room_for(HardwareProfile::Generic)
}

/// The simulated room dressed as `profile`: its names, panel and artwork.
/// Inside-out products get no base stations.
pub fn simulated_room_for(profile: HardwareProfile) -> SimulatorConfig {
    let spec = profile.spec();
    let mut devices = vec![SimulatedDevice {
        serial: "SIM-HMD-1".into(),
        model: spec.hmd_model.into(),
        class: DeviceClass::HeadMountedDisplay,
        script: MotionScript::Sway {
            amplitude: [0.06, 0.015, 0.05],
            period_secs: [7.3, 3.1, 9.7],
        },
        start: [0.0, 1.65, 0.0],
        orientation: OrientationScript::LookAround {
            yaw: 0.0,
            pitch: -0.08,
            yaw_amplitude: 0.55,
            pitch_amplitude: 0.12,
            period_secs: 11.0,
        },
        input_pattern: InputPattern::Idle,
        handedness: None,
        battery: None,
        appearance: spec.hmd.clone(),
    }];
    for (index, (side, handedness)) in [("left", Handedness::Left), ("right", Handedness::Right)]
        .into_iter()
        .enumerate()
    {
        let sign = if index == 0 { -1.0 } else { 1.0 };
        devices.push(SimulatedDevice {
            serial: format!("SIM-CTRL-{side}"),
            model: if profile == HardwareProfile::Generic {
                format!("Simulated Controller {side}")
            } else {
                spec.controller_models[index].to_owned()
            },
            class: DeviceClass::Controller,
            script: MotionScript::Sway {
                amplitude: [0.08, 0.06, 0.07],
                period_secs: if index == 0 { [5.3, 4.1, 6.7] } else { [6.1, 3.7, 5.9] },
            },
            start: [0.24 * sign, 1.12, -0.32],
            orientation: OrientationScript::LookAround {
                yaw: -0.15 * sign,
                pitch: -0.5,
                yaw_amplitude: 0.3,
                pitch_amplitude: 0.18,
                period_secs: if index == 0 { 6.3 } else { 7.1 },
            },
            input_pattern: if index == 0 {
                InputPattern::TriggerSweep
            } else {
                InputPattern::MenuBlink
            },
            handedness: Some(handedness),
            battery: Some(if index == 0 { 0.88 } else { 0.81 }),
            appearance: spec.controllers[index].clone(),
        });
    }
    let generation = spec.lighthouse.unwrap_or(Generation::Lighthouse2);
    let mut base_stations = vec![
        BaseStationState {
            id: 1,
            channel: 0,
            generation,
            pose: openvrx_core::pose::Pose::stationary(
                [2.0, 2.5, 0.0].into(),
                glam::Quat::from_rotation_y(-0.4),
                Timestamp::ZERO,
            ),
            rotor_tilt_rad: 0.0,
            calibrated: true,
        },
        BaseStationState {
            id: 2,
            channel: 1,
            generation,
            pose: openvrx_core::pose::Pose::stationary(
                [-2.0, 2.5, 1.0].into(),
                glam::Quat::from_rotation_y(std::f32::consts::PI + 0.4),
                Timestamp::ZERO,
            ),
            rotor_tilt_rad: 0.0,
            calibrated: true,
        },
    ];
    if spec.lighthouse.is_none() {
        base_stations.clear();
    }
    SimulatorConfig {
        devices,
        base_stations,
        display_modes: profile.display_modes(),
        profile,
        sensor_layout: Some(SensorLayout::new(vec![
            [-0.03, -0.03, 0.0].into(),
            [0.03, -0.03, 0.0].into(),
            [0.03, 0.03, 0.0].into(),
            [-0.03, 0.03, 0.0].into(),
        ])),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn simulated_provider_publishes_devices() {
        let config = simulated_room();
        let provider = SimulatedHeadsetProvider::new(config);
        assert_eq!(provider.devices().len(), 3);
        // The provider starts its devices through the context; check the
        // config shape that drives them.
        assert!(provider
            .devices()
            .iter()
            .any(|d| d.class == DeviceClass::HeadMountedDisplay));
        assert!(provider
            .devices()
            .iter()
            .filter(|d| d.class == DeviceClass::Controller)
            .count()
            == 2);
    }

    #[test]
    fn simulated_devices_run_through_the_tracking_pipeline() {
        use std::sync::Arc;
        let events = openvrx_core::events::EventBus::new();
        let registry = Arc::new(openvrx_core::registry::DeviceRegistry::new(events.clone()));
        let time: Arc<dyn TimeSource> = Arc::new(openvrx_core::time::SystemClock::new());
        let ctx = ProviderContext::new(Arc::clone(&registry), events, time);
        let provider = SimulatedHeadsetProvider::new(simulated_room());
        provider.start(&ctx).unwrap();
        for _ in 0..40 {
            provider.poll(&ctx, std::time::Duration::from_millis(1));
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        let snapshot = registry.snapshot();
        assert_eq!(snapshot.len(), 3);
        for device in &snapshot {
            assert!(device.pose.result.is_valid(), "{:?}", device.pose.result);
            assert!(device.pose_updates >= 40);
            let quality = provider
                .tracking_quality(device.descriptor.id)
                .expect("pipeline quality for every simulated device");
            assert!(quality.confidence > 0.0);
        }
        let hmd = snapshot
            .iter()
            .find(|d| d.descriptor.class == DeviceClass::HeadMountedDisplay)
            .unwrap();
        assert_eq!(hmd.display_modes, simulated_display_modes());
        assert!(hmd.battery.is_none(), "the headset is tethered");
        let hands: Vec<_> = snapshot
            .iter()
            .filter_map(|d| d.descriptor.handedness)
            .collect();
        assert!(hands.contains(&Handedness::Left) && hands.contains(&Handedness::Right));

        // Live re-tuning reaches every pipeline.
        let mut tuned = TrackingConfig::default();
        tuned.smoothing.enabled = true;
        provider.set_tracking_config(tuned);
        assert!(provider.tracking().smoothing.enabled);
    }

    #[test]
    fn sway_stays_bounded_over_long_sessions() {
        let script = MotionScript::Sway {
            amplitude: [0.08, 0.06, 0.07],
            period_secs: [5.3, 4.1, 6.7],
        };
        let start = [0.2, 1.1, -0.3];
        for step in 0..20_000 {
            let t = step as f32 * 0.37;
            let p = script.position_at(t, start);
            for axis in 0..3 {
                assert!((p[axis] - start[axis]).abs() <= 0.0801, "axis {axis} at t={t}");
            }
        }
        let q = OrientationScript::LookAround {
            yaw: 0.0,
            pitch: -0.5,
            yaw_amplitude: 0.3,
            pitch_amplitude: 0.18,
            period_secs: 6.3,
        }
        .orientation_at(12.0);
        assert!((q.length() - 1.0).abs() < 1e-5);
    }

    #[test]
    fn motion_scripts_are_deterministic() {
        let script = MotionScript::Circle {
            radius: 0.05,
            period_secs: 4.0,
        };
        let a = script.position_at(1.0, [0.0, 1.6, 0.0]);
        let b = script.position_at(1.0, [0.0, 1.6, 0.0]);
        assert_eq!(a, b);
        assert!((a[1] - 1.6).abs() < 1e-6);
        // Quarter period: the circle's top point (+Z).
        let c = script.position_at(1.0, [0.0, 1.6, 0.0]);
        assert!(c[0].abs() < 1e-5);
        assert!((c[2] - 0.05).abs() < 1e-5);
        // Half period: the opposite side (-X).
        let d = script.position_at(2.0, [0.0, 1.6, 0.0]);
        assert!((d[0] + 0.05).abs() < 1e-5);
    }

    #[test]
    fn input_patterns_fill_state() {
        let mut input = InputState::default();
        InputPattern::TriggerSweep.apply(&mut input, 0.25);
        assert_eq!(input.axis("trigger"), Some(0.25));
        InputPattern::MenuBlink.apply(&mut input, 0.25);
        assert!(input.button("menu"));
        InputPattern::MenuBlink.apply(&mut input, 2.5);
        assert!(!input.button("menu"));
    }

    #[test]
    fn simulated_lighthouse_source_produces_usable_sweeps() {
        let config = simulated_room();
        let layout = config.sensor_layout.clone().unwrap();
        let source = SimulatedLighthouseSource::new("SIM-HMD-1", layout, config.base_stations.clone());
        source.start().unwrap();
        // One sweep cycle must yield observations from both stations.
        let batches = source.drain();
        let total: usize = batches.iter().map(|b| b.samples.len()).sum();
        assert!(total > 0, "no sweeps generated");
        for batch in &batches {
            assert!(!batch.samples.is_empty());
            for sample in &batch.samples {
                assert!(sample.timestamp.as_ns() > 0, "samples must carry timestamps");
            }
        }
    }

    #[test]
    fn simulated_sweeps_round_trip_through_the_tracker() {
        let config = simulated_room();
        let layout = config.sensor_layout.clone().unwrap();
        let mut tracker = openvrx_lighthouse::tracker::LighthouseTracker::new("SIM-HMD-1", layout);
        for station in &config.base_stations {
            tracker.set_base_station(station.clone());
        }
        let device_pose = openvrx_lighthouse::solver::PoseEstimate {
            position: [0.1, 1.2, -0.2].into(),
            orientation: glam::Quat::IDENTITY,
        };
        let mut samples = synthesize_samples(device_pose, &tracker.layout, &tracker.stations());
        for sample in &mut samples {
            sample.timestamp = Timestamp::from_ns(1_000_000_000);
        }
        for sample in samples {
            tracker.push_sample(sample);
        }
        let result = tracker.solve_frame().unwrap();
        assert!(result.rms_residual_m < 1e-5);
        let pose = tracker
            .tick(Timestamp::from_ns(1_000_000_000))
            .expect("published pose");
        assert_eq!(pose.result, TrackingResult::Valid);
        assert!((pose.position - device_pose.position).length() < 0.01);
    }
}