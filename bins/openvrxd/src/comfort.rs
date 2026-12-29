//! What SteamVR does on the side while VR runs: the headset as Windows'
//! sound device and the sound mirror, the warning sound when the headset
//! leaves the play area, turning idle controllers off, treating a headset
//! that lies still as taken off, and keeping the PC awake while it is used.
//!
//! One thread, a few times a second; nothing that is drawn waits for it.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Weak};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use glam::{Quat, Vec3};
use openvrx_config::RuntimeConfig;
use openvrx_core::device::{DeviceClass, DeviceId};
use openvrx_core::components::ComponentKind;
use openvrx_core::logging;
use openvrx_core::properties::{id, PropertyId};
use openvrx_core::registry::DeviceEntry;
use openvrx_ipc::session::AppKind;
use openvrx_room_setup::{Crossing, LeavingWatch, Universe};

use crate::awake::{self, Awake};
use crate::crash;
use crate::daemon::Daemon;

/// How often it looks.
const ROUND: Duration = Duration::from_millis(200);
/// Moving less than this doesn't count as being used, in metres.
const STILL_M: f32 = 0.01;
/// Turning less than this doesn't count either, in radians (about 3°).
const STILL_RAD: f32 = 0.05;
/// OpenVR's `Prop_Audio_DefaultPlaybackDeviceId_String`.
const HEADSET_PLAYBACK: PropertyId = 2300;
/// OpenVR's `Prop_Audio_DefaultRecordingDeviceId_String`.
const HEADSET_RECORDING: PropertyId = 2301;

/// The running thread; it stops, and gives Windows its sound devices back,
/// when dropped.
pub struct Comfort {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Comfort {
    /// Start it.  `real` is false for made-up hardware: then Windows'
    /// sound devices are never touched.
    pub fn start(daemon: &Arc<Daemon>, real: bool) -> std::io::Result<Self> {
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = Arc::clone(&stop);
        let daemon = Arc::downgrade(daemon);
        let thread = std::thread::Builder::new().name("comfort".into()).spawn(move || work(&daemon, &stopped, real))?;
        Ok(Self { stop, thread: Some(thread) })
    }
}

impl Drop for Comfort {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(thread) = self.thread.take() {
            thread.thread().unpark();
            if thread.join().is_err() {
                tracing::error!("the comfort thread failed");
            }
        }
    }
}

fn work(daemon: &Weak<Daemon>, stop: &AtomicBool, real: bool) {
    #[cfg(windows)]
    let mut audio = real.then(|| openvrx_audio::AudioService::start(logging::runtime_dir().join("audio-switched.toml"))).and_then(|started| {
        started.inspect_err(|error| tracing::warn!(%error, "the sound devices can't be switched")).ok()
    });
    #[cfg(not(windows))]
    let _ = (real, logging::runtime_dir); // Nothing to switch elsewhere.
    let mut wanted = None;
    let mut leaving = LeavingWatch::default();
    let mut stillness = Stillness::default();
    let mut was_locked = false;
    let mut quiet_since: Option<Instant> = None;
    let mut awake = Awake::default();
    while !stop.load(Ordering::Acquire) {
        std::thread::park_timeout(ROUND);
        let Some(daemon) = daemon.upgrade() else { break };
        // A driver may have taken this over since the last round.
        crash::stay();
        if daemon.is_ending() {
            awake.set(false);
            continue;
        }
        let config = daemon.settings.current();
        let now = Instant::now();
        let headset = daemon.runtime.registry().all().into_iter().find(|e| e.descriptor().class == DeviceClass::HeadMountedDisplay && e.connected());
        // Leaving the play area, which is another one where the headset's
        // tracking space is another one.
        if let Some(head) = &headset {
            if let Some(universe) = universe(head) {
                daemon.room.follow(universe, now);
            }
            let crossing = leaving.look(&daemon.room.current(), &head.pose());
            if crossing == Some(Crossing::Left) && config.boundary.enabled && config.boundary.outside.sound {
                openvrx_audio::play_warning();
            }
        }
        // Windows' sound devices.
        #[cfg(windows)]
        if let Some(audio) = &audio {
            let now_wanted = sound(&config, headset.as_deref());
            if wanted.as_ref() != Some(&now_wanted) {
                audio.want(now_wanted.clone());
                wanted = Some(now_wanted);
            }
        }
        #[cfg(not(windows))]
        let _ = &mut wanted;
        // Windows is locked: VR pauses as if the headset were taken off.
        let locked = config.power.pause_when_locked && crate::locked::windows_is_locked();
        if locked != was_locked {
            tracing::info!(locked, "{}", if locked { "Windows is locked: VR pauses" } else { "Windows is unlocked: VR goes on" });
            was_locked = locked;
        }
        // Idle devices.
        let in_vr = daemon.sessions.sessions().iter().any(|s| s.kind == AppKind::Scene);
        let mut headset_still = None;
        let devices = daemon.runtime.registry().all();
        let mut seen = Vec::with_capacity(devices.len());
        for entry in devices.iter().filter(|e| e.connected()) {
            let class = entry.descriptor().class;
            let pose = entry.pose();
            let still = stillness.look(entry.id(), pose.position, pose.orientation, last_touched(entry), now);
            seen.push(entry.id());
            match class {
                DeviceClass::Controller | DeviceClass::GenericTracker => {
                    let power = &config.power;
                    let allowed = power.idle_off_minutes > 0.0 && (!power.idle_off_without_app_only || !in_vr);
                    if allowed && still >= Duration::from_secs_f32(power.idle_off_minutes * 60.0) && stillness.turn_off(entry.id()) {
                        tracing::info!(device = %entry.descriptor().serial, "turning an unused device off");
                        if let Err(error) = daemon.devices.host.turn_off(entry.id()) {
                            tracing::warn!(%error, device = %entry.descriptor().serial, "the device can't be turned off");
                        }
                    }
                }
                DeviceClass::HeadMountedDisplay => {
                    let limit = config.power.headset_idle_seconds;
                    let idle = limit > 0.0 && still >= Duration::from_secs_f32(limit);
                    daemon.sessions.publisher().set_headset_idle(idle || locked);
                    headset_still = Some(still);
                }
                _ => {}
            }
        }
        if headset.is_none() {
            daemon.sessions.publisher().set_headset_idle(false);
        }
        stillness.forget_others(&seen);
        awake.set(awake::wanted(real, headset_still, locked));
        // Nothing has happened for long: OpenVRX ends, as SteamVR does after
        // the time chosen in "Exit SteamVR after".
        let quiet = !in_vr && headset_still.is_none_or(|still| still >= ROUND * 2);
        quiet_since = if quiet { quiet_since.or(Some(now)) } else { None };
        let limit = config.power.exit_after_minutes;
        if let Some(since) = quiet_since.filter(|_| limit > 0.0) {
            if now.duration_since(since) >= Duration::from_secs_f32(limit * 60.0) {
                tracing::info!(minutes = limit, "nothing has happened for the time chosen in the settings: OpenVRX ends");
                daemon.stop();
                quiet_since = None;
            }
        }
    }
    #[cfg(windows)]
    if let Some(mut audio) = audio.take() {
        audio.end();
    }
}

/// The tracking space a headset is in, once it says how it tracks.
fn universe(headset: &DeviceEntry) -> Option<Universe> {
    let system = headset.descriptor().tracking_system;
    let id = headset.property(id::CURRENT_UNIVERSE_ID).and_then(|v| v.as_uint64()).filter(|id| *id != 0);
    (!system.is_empty()).then_some(Universe { system, id })
}

/// What Windows' sound should be like.
#[cfg(windows)]
fn sound(config: &RuntimeConfig, headset: Option<&DeviceEntry>) -> openvrx_audio::Wanted {
    let id = |property| headset.and_then(|h| h.property(property)).and_then(|v| v.as_str().map(str::to_owned));
    let audio = &config.audio;
    openvrx_audio::Wanted {
        route: openvrx_audio::Request {
            active: headset.is_some(),
            follow_headset: audio.auto_switch,
            playback: audio.output_device.clone(),
            recording: audio.input_device.clone(),
            headset: openvrx_audio::HeadsetEndpoints { playback: id(HEADSET_PLAYBACK), recording: id(HEADSET_RECORDING) },
            restore: audio.restore_on_exit,
        },
        mirror: audio.mirror_to_desktop,
        mirror_device: audio.mirror_device.clone(),
    }
}

/// When a button, trigger, stick or sensor of a device last changed, in
/// nanoseconds of the runtime's clock.
fn last_touched(entry: &DeviceEntry) -> u64 {
    let touched = entry.components().all().iter().filter(|c| c.kind != ComponentKind::Pose).map(|c| c.changed().as_ns()).max();
    touched.unwrap_or(0)
}

/// How long each device has been left alone.
#[derive(Default)]
struct Stillness {
    devices: HashMap<DeviceId, Still>,
}

struct Still {
    position: Vec3,
    orientation: Quat,
    touched: u64,
    since: Instant,
    /// Already turned off for this stretch of stillness.
    turned_off: bool,
}

impl Stillness {
    /// How long a device has neither moved nor been touched.
    fn look(&mut self, id: DeviceId, position: Vec3, orientation: Quat, touched: u64, now: Instant) -> Duration {
        let fresh = Still { position, orientation, touched, since: now, turned_off: false };
        let still = self.devices.entry(id).or_insert(fresh);
        let moved = still.position.distance(position) > STILL_M || still.orientation.angle_between(orientation) > STILL_RAD;
        if moved || still.touched != touched || !position.is_finite() {
            *still = Still { position, orientation, touched, since: now, turned_off: false };
        }
        now.saturating_duration_since(still.since)
    }

    /// True once per stretch of stillness: the device is to be turned off.
    fn turn_off(&mut self, id: DeviceId) -> bool {
        self.devices.get_mut(&id).is_some_and(|still| !std::mem::replace(&mut still.turned_off, true))
    }

    fn forget_others(&mut self, seen: &[DeviceId]) {
        self.devices.retain(|id, _| seen.contains(id));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_device_is_idle_until_it_moves_turns_or_is_touched() {
        let mut stillness = Stillness::default();
        let id = DeviceId(7);
        let start = Instant::now();
        let input = 5;
        let at = |s: u64| start + Duration::from_secs(s);
        assert_eq!(stillness.look(id, Vec3::ZERO, Quat::IDENTITY, input, at(0)), Duration::ZERO);
        // Trembling in a hand or on a table doesn't count.
        assert_eq!(stillness.look(id, Vec3::splat(0.003), Quat::from_rotation_y(0.01), input, at(60)), Duration::from_secs(60));
        assert!(stillness.turn_off(id) && !stillness.turn_off(id), "once");
        assert_eq!(stillness.look(id, Vec3::new(0.05, 0.0, 0.0), Quat::IDENTITY, input, at(61)), Duration::ZERO, "moved");
        assert!(stillness.turn_off(id), "a new stretch");
        stillness.look(id, Vec3::new(0.05, 0.0, 0.0), Quat::from_rotation_y(0.2), input, at(62));
        assert_eq!(stillness.look(id, Vec3::new(0.05, 0.0, 0.0), Quat::from_rotation_y(0.2), input, at(70)), Duration::from_secs(8), "turned at 62");
        assert_eq!(stillness.look(id, Vec3::new(0.05, 0.0, 0.0), Quat::from_rotation_y(0.2), 9, at(80)), Duration::ZERO, "touched");
        stillness.forget_others(&[]);
        assert!(!stillness.turn_off(id), "forgotten");
    }
}
