//! Base stations: turned on over Bluetooth when a headset tracked by them is
//! in use, and to sleep or standby when OpenVRX ends, as the user chose in
//! the device settings (`power.base_stations`).  Base stations 1.0 have no
//! standby and sleep instead.
//!
//! A headset is "tracked by them" when SteamVR's lighthouse driver (or one
//! that names the same tracking system) reports it.  The base stations'
//! serials that the driver reports are passed on: for base stations 1.0
//! they are the IDs without which they can't be told anything.

use std::sync::{Arc, Mutex, Weak};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use openvrx_base_stations::overview::{overview, StationView, Tracked};
use openvrx_base_stations::protocol::{CommandError, Model};
use openvrx_base_stations::{bluetooth, BaseStations, Power};
use openvrx_ipc::tools::{BaseStationRow, BaseStationsStatus, StationPower as StationPowerChoice};
use openvrx_config::BaseStationPower;
use openvrx_core::device::DeviceClass;
use openvrx_sessions::lock;

use crate::daemon::Daemon;

/// How often the devices are looked at.
const LOOK_EVERY: Duration = Duration::from_secs(1);
/// The longest the base stations are waited for when OpenVRX ends.
const LONGEST_REST: Duration = Duration::from_secs(8);
/// The longest a thread that wakes them is waited for then, of that time.
const LONGEST_WAKE: Duration = Duration::from_secs(4);
/// How long base stations 1.0 without a known ID are given to show up
/// on their own.
const WAIT_FOR_IDS: Duration = Duration::from_secs(30);
/// The tracking system of base stations.
const LIGHTHOUSE: &str = "lighthouse";

#[derive(Default)]
struct State {
    looked: Option<Instant>,
    /// A headset of theirs is there now.
    in_use: bool,
    /// They were turned on for it, or are being.
    woken: bool,
    /// One was there at some time, so they are put to rest at the end.
    used: bool,
    waking: Option<JoinHandle<()>>,
    /// The addresses heard when the settings last listened.
    heard_now: Vec<u64>,
}

/// The base stations of this run.
pub struct StationPower {
    stations: Arc<BaseStations>,
    state: Mutex<State>,
}

impl StationPower {
    /// What was found in earlier runs is in the runtime's folder.
    pub fn new() -> Self {
        let file = openvrx_core::logging::runtime_dir().join("base-stations.json");
        Self { stations: BaseStations::new(Some(file)), state: Mutex::default() }
    }

    /// Look at the devices, and wake the base stations when a headset they
    /// track has come.  Cheap; called often.
    pub fn look(&self, daemon: &Arc<Daemon>) {
        let mut state = lock(&self.state);
        if state.looked.is_some_and(|at| at.elapsed() < LOOK_EVERY) {
            return;
        }
        state.looked = Some(Instant::now());
        let entries = daemon.runtime.registry().all();
        let mut in_use = false;
        let mut serials = Vec::new();
        for entry in &entries {
            let descriptor = entry.descriptor();
            let theirs = descriptor.tracking_system.eq_ignore_ascii_case(LIGHTHOUSE);
            match descriptor.class {
                // Before its first pose it isn't "connected" yet, but there.
                DeviceClass::HeadMountedDisplay if theirs => in_use |= entry.connected() || entry.pose_updates() == 0,
                DeviceClass::TrackingReference => serials.push(descriptor.serial),
                _ => {}
            }
        }
        self.stations.seen(&serials);
        if !in_use {
            if state.in_use {
                tracing::info!("the headset tracked by base stations is gone");
            }
            state.in_use = false;
            state.woken = false;
            return;
        }
        if !state.in_use {
            tracing::info!("a headset tracked by base stations is in use");
        }
        state.in_use = true;
        state.used = true;
        let wanted = daemon.settings.current().power.base_stations;
        let busy = state.waking.as_ref().is_some_and(|thread| !thread.is_finished());
        if state.woken || wanted == BaseStationPower::Manual || busy {
            return;
        }
        state.woken = true;
        let (stations, daemon) = (Arc::clone(&self.stations), Arc::downgrade(daemon));
        match std::thread::Builder::new().name("base stations".into()).spawn(move || wake(&stations, &daemon)) {
            Ok(thread) => state.waking = Some(thread),
            Err(error) => tracing::warn!(%error, "the base stations can't be turned on"),
        }
    }

    /// Start putting the base stations to rest, when a headset of theirs was
    /// used and the user wants it.  Join the thread before the process ends.
    pub fn start_resting(&self, wanted: BaseStationPower) -> Option<JoinHandle<()>> {
        // One that is woken after it was put to rest would stay on.
        self.stations.end_waking();
        let mut state = lock(&self.state);
        let power = match wanted {
            _ if !state.used => return None,
            BaseStationPower::Manual => return None,
            BaseStationPower::Sleep => Power::Sleep,
            BaseStationPower::Standby => Power::Standby,
        };
        let waking = state.waking.take();
        drop(state);
        let stations = Arc::clone(&self.stations);
        let rest = move || {
            let started = Instant::now();
            if waking.is_some_and(|thread| !ends_within(&thread, LONGEST_WAKE)) {
                tracing::warn!("base stations are still being turned on; one of them may stay on");
            }
            let outcome = stations.rest(power, LONGEST_REST.saturating_sub(started.elapsed()));
            if let Some(problem) = outcome.problem("put to rest") {
                tracing::warn!(problem, "base stations");
            }
        };
        std::thread::Builder::new()
            .name("base stations".into())
            .spawn(rest)
            .inspect_err(|error| tracing::warn!(%error, "the base stations can't be put to rest"))
            .ok()
    }
}

/// What the base station settings do (`Request::Tool`).  Talking to a base
/// station blocks for seconds: call these from a blocking thread.
impl StationPower {
    /// The base stations: those heard over Bluetooth and those the headset
    /// sees.
    pub fn status(&self, daemon: &Daemon) -> BaseStationsStatus {
        let tracked: Vec<Tracked> = daemon
            .runtime
            .registry()
            .all()
            .iter()
            .filter(|entry| entry.descriptor().class == DeviceClass::TrackingReference)
            .map(|entry| {
                let descriptor = entry.descriptor();
                Tracked { serial: descriptor.serial, model: descriptor.model, connected: entry.connected() }
            })
            .collect();
        let heard_now = lock(&self.state).heard_now.clone();
        let stations = overview(&self.stations.known(), &heard_now, &tracked).into_iter().map(row).collect();
        BaseStationsStatus { bluetooth_problem: bluetooth::problem(), stations }
    }

    /// Listen for base stations for a few seconds.
    pub fn listen(&self, daemon: &Daemon) -> Result<BaseStationsStatus, String> {
        let heard = self.stations.listen(bluetooth::LISTEN)?;
        lock(&self.state).heard_now = heard.iter().map(|heard| heard.address).collect();
        Ok(self.status(daemon))
    }

    /// Wake one base station, or put it to rest.
    pub fn tell(&self, address: u64, power: StationPowerChoice) -> Result<StationPowerChoice, String> {
        let power = match power {
            StationPowerChoice::On => Power::On,
            StationPowerChoice::Sleep => Power::Sleep,
            StationPowerChoice::Standby => Power::Standby,
        };
        Ok(match self.stations.tell(address, power)? {
            Power::On => StationPowerChoice::On,
            Power::Sleep => StationPowerChoice::Sleep,
            Power::Standby => StationPowerChoice::Standby,
        })
    }

    /// Make a base station 2.0 blink.
    pub fn identify(&self, address: u64) -> Result<(), String> {
        self.stations.identify(address)
    }

    /// The channel of a base station 2.0.
    pub fn channel(&self, address: u64) -> Result<u8, String> {
        self.stations.channel(address)
    }

    /// Put a base station 2.0 on another channel.
    pub fn set_channel(&self, address: u64, channel: u8) -> Result<u8, String> {
        self.stations.set_channel(address, channel)
    }

    /// Forget a base station.
    pub fn forget(&self, address: u64, daemon: &Daemon) -> Result<BaseStationsStatus, String> {
        if !self.stations.forget(address) {
            return Err("this base station isn't known".into());
        }
        lock(&self.state).heard_now.retain(|heard| *heard != address);
        Ok(self.status(daemon))
    }
}

/// A line of the list as the settings get it.
fn row(view: StationView) -> BaseStationRow {
    let note = match (view.model, view.address, view.id_known) {
        (_, None, _) => Some("Not heard over Bluetooth yet.".to_owned()),
        (Some(Model::V1), Some(_), false) => Some("Its ID isn't known yet: the headset has to see it once.".to_owned()),
        _ => None,
    };
    BaseStationRow {
        can_power: view.can_power(),
        is_v2: view.is_v2_in_reach(),
        model: view.model.map(|model| match model {
            Model::V1 => "1.0".to_owned(),
            Model::V2 => "2.0".to_owned(),
        }),
        name: view.name,
        driver_model: view.driver_model,
        address: view.address,
        serial: view.serial,
        tracked: view.tracked,
        heard_now: view.heard_now,
        note,
    }
}

/// Wait for a thread, but not for ever.  False when it still runs.
fn ends_within(thread: &JoinHandle<()>, longest: Duration) -> bool {
    let started = Instant::now();
    while !thread.is_finished() {
        if started.elapsed() >= longest {
            return false;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    true
}

fn wake(stations: &BaseStations, daemon: &Weak<Daemon>) {
    let mut outcome = stations.wake(bluetooth::LISTEN);
    // A base station 1.0 whose ID isn't known can't be woken, but may be on
    // already: then the driver soon reports it, with its ID.
    let no_id = CommandError::NoId.to_string();
    let deadline = Instant::now() + WAIT_FOR_IDS;
    while Instant::now() < deadline && !stations.waking_ended() && outcome.stations.iter().any(|done| done.error.as_ref() == Some(&no_id)) {
        std::thread::sleep(Duration::from_millis(200));
        let known = stations.known();
        for done in &mut outcome.stations {
            if done.error.as_ref() == Some(&no_id) && known.id_for(&done.name).is_some() {
                tracing::info!(station = done.name, "a base station that couldn't be told was on already");
                done.error = None;
            }
        }
    }
    if stations.waking_ended() {
        // They are put to rest now, so nobody misses one that is asleep.
        return;
    }
    let problem = outcome.problem("turned on");
    if let Some(problem) = &problem {
        tracing::warn!(problem, "base stations");
    }
    if let Some(daemon) = daemon.upgrade() {
        daemon.set_problem("base stations", problem);
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc::channel;

    use super::*;

    #[test]
    fn nothing_is_woken_once_openvrx_ends() {
        let power = StationPower { stations: BaseStations::new(None), state: Mutex::default() };
        assert!(!power.stations.waking_ended());
        // No headset of theirs was used, so there is nothing to put to rest
        // either, and no Bluetooth is needed.
        assert!(power.start_resting(BaseStationPower::Sleep).is_none());
        assert!(power.stations.waking_ended());
    }

    #[test]
    fn a_thread_that_wakes_them_is_waited_for_but_not_for_ever() {
        let (end, ends) = channel::<()>();
        let thread = std::thread::spawn(move || {
            let _ = ends.recv();
        });
        assert!(!ends_within(&thread, Duration::from_millis(50)));
        drop(end);
        assert!(ends_within(&thread, Duration::from_secs(10)));
    }
}
