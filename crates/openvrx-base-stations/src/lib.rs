//! Base station power: Lighthouse base stations are turned on over the PC's
//! Bluetooth when a headset that they track is in use, and to sleep or
//! standby when OpenVRX ends, as SteamVR's "base station power management"
//! does.
//!
//! * [`protocol`]: the bytes base stations 1.0 and 2.0 understand.
//! * [`bluetooth`]: finding them and writing to them.
//! * [`BaseStations`]: what the runtime uses; it remembers the base stations
//!   it heard, and the IDs that base stations 1.0 need, in a small file, so
//!   that they can be woken and put to sleep without looking for them first.
//!   It also tells one base station at a time what to do, for the base
//!   station settings: wake, sleep, standby, blink, change channel.
//! * [`overview`]: the list the settings show, put together from what was
//!   heard over Bluetooth and what the headset sees.
//!
//! Base stations 1.0 are only told what to do with their ID.  SteamVR's
//! lighthouse driver reports it as their serial once the headset sees them,
//! so a base station 1.0 that has never been seen on can't be woken yet.

pub mod bluetooth;
pub mod overview;
pub mod protocol;

use std::cell::RefCell;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::bluetooth::Heard;
pub use crate::protocol::{Model, Power, StationId};

/// A base station that was heard once.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Station {
    /// The name it advertises.
    pub name: String,
    /// Its Bluetooth address.
    pub address: u64,
    /// 1.0 or 2.0.
    pub model: Model,
}

/// What is remembered between runs.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Known {
    /// Base stations heard over Bluetooth.
    pub stations: Vec<Station>,
    /// IDs of base stations 1.0, as the lighthouse driver reported them.
    pub ids: Vec<String>,
}

impl Known {
    /// The ID of the base station 1.0 that calls itself `name`, when exactly
    /// one known ID fits it.
    pub fn id_for(&self, name: &str) -> Option<StationId> {
        let mut fitting = self.ids.iter().filter_map(|id| StationId::from_serial(id)).filter(|id| id.fits_name(name));
        let first = fitting.next()?;
        fitting.next().is_none().then_some(first)
    }

    /// Take in what was heard.  True if anything is new.
    fn heard(&mut self, heard: &[Heard]) -> bool {
        let mut changed = false;
        for h in heard {
            let Some(model) = Model::from_name(&h.name) else { continue };
            let station = Station { name: h.name.clone(), address: h.address, model };
            match self.stations.iter_mut().find(|s| s.address == h.address) {
                Some(known) if *known == station => {}
                Some(known) => {
                    *known = station;
                    changed = true;
                }
                None => {
                    self.stations.push(station);
                    changed = true;
                }
            }
        }
        changed
    }
}

/// What happened to one base station.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Done {
    /// Its name.
    pub name: String,
    /// What it was told.
    pub power: Power,
    /// What went wrong.
    pub error: Option<String>,
}

/// What came of turning the base stations on or off.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Outcome {
    /// Each base station that was found.
    pub stations: Vec<Done>,
    /// Why nothing could be done at all.
    pub failed: Option<String>,
}

impl Outcome {
    /// In words for the user, when something went wrong; `None` when all
    /// went well.
    pub fn problem(&self, doing: &str) -> Option<String> {
        if let Some(failed) = &self.failed {
            return Some(format!("The base stations can't be {doing}: {failed}."));
        }
        let failed: Vec<String> =
            self.stations.iter().filter_map(|d| d.error.as_ref().map(|e| format!("{}: {e}", d.name))).collect();
        (!failed.is_empty()).then(|| format!("Not every base station could be {doing}. {}.", failed.join("; ")))
    }
}

/// How all base stations are reached: [`bluetooth`], or a made-up one in tests.
trait Radio: Send + Sync {
    fn problem(&self) -> Option<String>;
    fn scan(&self, longest: Duration, enough: &dyn Fn(&[Heard]) -> bool) -> Result<Vec<Heard>, String>;
    fn write(&self, address: u64, characteristic: u128, frames: &[Vec<u8>]) -> Result<(), String>;
}

/// The PC's Bluetooth.
struct Bluetooth;

impl Radio for Bluetooth {
    fn problem(&self) -> Option<String> {
        bluetooth::problem()
    }

    fn scan(&self, longest: Duration, enough: &dyn Fn(&[Heard]) -> bool) -> Result<Vec<Heard>, String> {
        bluetooth::scan(longest, enough)
    }

    fn write(&self, address: u64, characteristic: u128, frames: &[Vec<u8>]) -> Result<(), String> {
        bluetooth::write(address, characteristic, frames)
    }
}

/// Turns base stations on and off.
pub struct BaseStations {
    file: Option<PathBuf>,
    known: Mutex<Known>,
    radio: Arc<dyn Radio>,
    /// No base station is woken any more.
    waking_ended: Arc<AtomicBool>,
}

impl BaseStations {
    /// Remember what is found in `file` (`None`: nothing is remembered).
    pub fn new(file: Option<PathBuf>) -> Arc<Self> {
        Self::with_radio(file, Arc::new(Bluetooth))
    }

    fn with_radio(file: Option<PathBuf>, radio: Arc<dyn Radio>) -> Arc<Self> {
        let known = file
            .as_ref()
            .and_then(|path| std::fs::read_to_string(path).ok())
            .and_then(|text| serde_json::from_str::<Known>(&text).ok())
            .unwrap_or_default();
        Arc::new(Self { file, known: Mutex::new(known), radio, waking_ended: Arc::default() })
    }

    /// What is known about the base stations.
    pub fn known(&self) -> Known {
        self.lock().clone()
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Known> {
        self.known.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn save(&self, known: &Known) {
        let Some(path) = &self.file else { return };
        let text = serde_json::to_string_pretty(known).unwrap_or_default();
        if let Err(error) = std::fs::write(path, text) {
            tracing::warn!(%error, file = %path.display(), "the base stations that were found can't be remembered");
        }
    }

    /// The serials of the base stations a driver reports (`LHB-12345678`);
    /// those of base stations 1.0 are their IDs.
    pub fn seen(&self, serials: &[String]) {
        let mut known = self.lock();
        let mut changed = false;
        for serial in serials {
            if let Some(id) = StationId::from_serial(serial) {
                let id = id.to_string();
                if !known.ids.contains(&id) {
                    tracing::info!(id, "a base station's ID is remembered");
                    known.ids.push(id);
                    changed = true;
                }
            }
        }
        if changed {
            let copy = known.clone();
            drop(known);
            self.save(&copy);
        }
    }

    /// Listen for base stations for at most `longest`, and remember those
    /// heard.  Blocks for that long.
    pub fn listen(&self, longest: Duration) -> Result<Vec<Heard>, String> {
        if let Some(problem) = bluetooth::problem() {
            return Err(problem);
        }
        let heard = bluetooth::scan(longest, &|_| false)?;
        self.remember(&heard);
        Ok(heard)
    }

    fn remember(&self, heard: &[Heard]) {
        let mut known = self.lock();
        if known.heard(heard) {
            let copy = known.clone();
            drop(known);
            self.save(&copy);
        }
    }

    /// Forget a base station that was heard: it is no longer woken or put
    /// to rest until it is heard again.  The ID of a base station 1.0 that
    /// fits its name goes too.  False when it wasn't known.
    pub fn forget(&self, address: u64) -> bool {
        let mut known = self.lock();
        let Some(place) = known.stations.iter().position(|s| s.address == address) else { return false };
        let station = known.stations.remove(place);
        if station.model == Model::V1 {
            known.ids.retain(|id| !StationId::from_serial(id).is_some_and(|id| id.fits_name(&station.name)));
        }
        tracing::info!(station = station.name, "a base station is forgotten");
        let copy = known.clone();
        drop(known);
        self.save(&copy);
        true
    }

    /// A base station that was heard, by its address.
    fn station(&self, address: u64) -> Result<Station, String> {
        self.lock()
            .stations
            .iter()
            .find(|s| s.address == address)
            .cloned()
            .ok_or_else(|| "this base station hasn't been heard over Bluetooth".to_owned())
    }

    /// Tell one base station to be on, asleep or in standby.  Returns what
    /// it was told: base stations 1.0 sleep when standby is wanted.  Blocks
    /// for seconds.
    pub fn tell(&self, address: u64, power: Power) -> Result<Power, String> {
        let station = self.station(address)?;
        if let Some(problem) = bluetooth::problem() {
            return Err(problem);
        }
        let doing = station.model.can(power);
        let id = self.known().id_for(&station.name);
        let frames = protocol::commands(station.model, doing, id).map_err(|e| e.to_string())?;
        bluetooth::write(station.address, station.model.characteristic(), &frames)?;
        tracing::info!(station = station.name, now = doing.word(), "base station told");
        Ok(doing)
    }

    /// Make a base station 2.0 blink its light, so it can be told apart.
    pub fn identify(&self, address: u64) -> Result<(), String> {
        let station = self.station(address)?;
        let frame = protocol::identify_command(station.model).map_err(|e| e.to_string())?;
        if let Some(problem) = bluetooth::problem() {
            return Err(problem);
        }
        bluetooth::write(station.address, protocol::V2_IDENTIFY, &[frame])?;
        tracing::info!(station = station.name, "base station asked to blink");
        Ok(())
    }

    /// The channel a base station 2.0 is on.
    pub fn channel(&self, address: u64) -> Result<u8, String> {
        let station = self.station(address)?;
        if station.model != Model::V2 {
            return Err(protocol::CommandError::OnlyV2.to_string());
        }
        if let Some(problem) = bluetooth::problem() {
            return Err(problem);
        }
        let value = bluetooth::read(station.address, protocol::V2_MODE)?;
        protocol::channel_from(&value).ok_or_else(|| format!("it answered with something that isn't a channel ({value:02X?})"))
    }

    /// Put a base station 2.0 on another channel, and read it back as
    /// SteamVR does.  Returns the channel it is on afterwards.
    pub fn set_channel(&self, address: u64, channel: u8) -> Result<u8, String> {
        let station = self.station(address)?;
        let frame = protocol::channel_command(station.model, channel).map_err(|e| e.to_string())?;
        if let Some(problem) = bluetooth::problem() {
            return Err(problem);
        }
        bluetooth::write(station.address, protocol::V2_MODE, &[frame])?;
        let now = self.channel(address)?;
        if now != channel {
            return Err(format!("it stayed on channel {now}"));
        }
        tracing::info!(station = station.name, channel, "base station put on another channel");
        Ok(now)
    }

    /// Wake no base station any more, because OpenVRX ends: a [`Self::wake`]
    /// that runs stops listening and tells no further one.
    pub fn end_waking(&self) {
        self.waking_ended.store(true, Ordering::Release);
    }

    /// [`Self::end_waking`] was called.
    pub fn waking_ended(&self) -> bool {
        self.waking_ended.load(Ordering::Acquire)
    }

    /// Turn every base station on that can be heard, listening for `listen`:
    /// there may be more than those heard before.  Each is told as soon as it
    /// is heard.  Blocks for seconds.
    pub fn wake(&self, listen: Duration) -> Outcome {
        self.set(Power::On, listen, Duration::from_secs(20), true)
    }

    /// Put the base stations to sleep (`Power::Sleep`) or into standby
    /// (`Power::Standby`; base stations 1.0 sleep instead), giving up after
    /// `longest`.  Those heard before are told at once, without listening.
    pub fn rest(&self, power: Power, longest: Duration) -> Outcome {
        self.set(power, longest / 3, longest, false)
    }

    fn set(&self, power: Power, listen: Duration, longest: Duration, always_listen: bool) -> Outcome {
        let started = Instant::now();
        if let Some(problem) = self.radio.problem() {
            return Outcome { stations: Vec::new(), failed: Some(problem) };
        }
        let before = self.known();
        // Each on a thread of its own: one that doesn't answer mustn't keep
        // the others waiting.
        let (sender, results) = mpsc::channel();
        let tell = |station: &Station| {
            let doing = station.model.can(power);
            let commands = protocol::commands(station.model, doing, self.known().id_for(&station.name));
            let done = move |name: &str, error| Done { name: name.to_owned(), power: doing, error };
            let (answer, radio, ended, told) = (sender.clone(), Arc::clone(&self.radio), Arc::clone(&self.waking_ended), station.clone());
            let spawned = std::thread::Builder::new().name("base station".into()).spawn(move || {
                let result = commands.map_err(|e| e.to_string()).and_then(|frames| {
                    if power == Power::On && ended.load(Ordering::Acquire) {
                        return Err("OpenVRX ends".into());
                    }
                    radio.write(told.address, told.model.characteristic(), &frames)
                });
                let _ = answer.send((told.address, done(&told.name, result.err())));
            });
            if let Err(error) = spawned {
                let _ = sender.send((station.address, done(&station.name, Some(format!("no thread can be started: {error}")))));
            }
        };
        // Those told while listening.
        let early: RefCell<Vec<u64>> = RefCell::default();
        // When listening worked, only those heard now are told: one that
        // wasn't heard is gone or out of reach.
        let mut heard_now: Option<Vec<u64>> = None;
        if always_listen || before.stations.is_empty() {
            let hear = |heard: &[Heard]| {
                for h in heard {
                    let Some(model) = Model::from_name(&h.name).filter(|_| !early.borrow().contains(&h.address)) else { continue };
                    early.borrow_mut().push(h.address);
                    tell(&Station { name: h.name.clone(), address: h.address, model });
                }
                power == Power::On && self.waking_ended()
            };
            match self.radio.scan(listen, &hear) {
                Ok(heard) => {
                    heard_now = Some(heard.iter().map(|h| h.address).collect());
                    self.remember(&heard);
                    tracing::info!(heard = ?heard.iter().map(|h| h.name.as_str()).collect::<Vec<_>>(), "base stations heard over Bluetooth");
                }
                Err(error) if before.stations.is_empty() => return Outcome { stations: Vec::new(), failed: Some(error) },
                Err(error) => tracing::warn!(%error, "base stations can't be listened for; those heard before are told"),
            }
        }
        let mut known = self.known();
        if let Some(heard) = heard_now.filter(|heard| !heard.is_empty()) {
            let (here, away) = known.stations.into_iter().partition::<Vec<_>, _>(|s| heard.contains(&s.address));
            known.stations = here;
            if !away.is_empty() {
                tracing::info!(stations = ?away.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(), "base stations known from before weren't heard");
            }
        }
        if known.stations.is_empty() {
            return Outcome { stations: Vec::new(), failed: Some("none was heard over Bluetooth".into()) };
        }
        let mut early = early.into_inner();
        known.stations.iter().filter(|s| !early.contains(&s.address)).for_each(&tell);
        let mut outcome = Outcome::default();
        while outcome.stations.len() < known.stations.len() {
            let left = longest.saturating_sub(started.elapsed());
            match results.recv_timeout(left) {
                Ok((address, done)) => {
                    // Listening may have been in the way, so those told
                    // meanwhile get another try.
                    let again = early.iter().position(|e| *e == address).map(|at| early.swap_remove(at)).filter(|_| done.error.is_some());
                    if let Some(station) = again.and_then(|address| known.stations.iter().find(|s| s.address == address)) {
                        tell(station);
                        continue;
                    }
                    match &done.error {
                        None => tracing::info!(station = done.name, now = done.power.word(), "base station told"),
                        Some(error) => tracing::warn!(station = done.name, error, "a base station couldn't be told to be {}", done.power.word()),
                    }
                    outcome.stations.push(done);
                }
                Err(_) => break,
            }
        }
        let answered: Vec<String> = outcome.stations.iter().map(|d| d.name.clone()).collect();
        for station in known.stations.iter().filter(|s| !answered.contains(&s.name)) {
            tracing::warn!(station = station.name, "a base station didn't answer in time");
            outcome.stations.push(Done {
                name: station.name.clone(),
                power: station.model.can(power),
                error: Some("it didn't answer in time".into()),
            });
        }
        outcome
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn heard_stations_and_seen_ids_are_remembered() {
        let dir = std::env::temp_dir().join(format!("openvrx-base-stations-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("base-stations.json");
        let _ = std::fs::remove_file(&file);
        let stations = BaseStations::new(Some(file.clone()));
        stations.seen(&["LHB-12345678".into(), "LHR-00000001".into(), "LHB-12345678".into()]);
        {
            let mut known = stations.lock();
            assert!(known.heard(&[Heard { name: "HTC BS 5678".into(), address: 1 }, Heard { name: "Phone".into(), address: 2 }]));
            assert!(!known.heard(&[Heard { name: "HTC BS 5678".into(), address: 1 }]), "nothing new");
            let copy = known.clone();
            drop(known);
            stations.save(&copy);
        }
        let again = BaseStations::new(Some(file.clone())).known();
        assert_eq!(again.ids, vec!["12345678".to_owned()]);
        assert_eq!(again.stations, vec![Station { name: "HTC BS 5678".into(), address: 1, model: Model::V1 }]);
        assert_eq!(again.id_for("HTC BS 5678"), Some(StationId(0x1234_5678)));
        assert_eq!(again.id_for("HTC BS 9ABC"), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_forgotten_station_takes_its_id_along_and_others_stay() {
        let stations = BaseStations::new(None);
        stations.seen(&["LHB-12345678".into(), "LHB-11112222".into()]);
        stations.remember(&[
            Heard { name: "HTC BS 5678".into(), address: 1 },
            Heard { name: "HTC BS 2222".into(), address: 2 },
            Heard { name: "LHB-C0FFEE01".into(), address: 3 },
        ]);
        assert!(stations.forget(1));
        assert!(!stations.forget(1), "already gone");
        let known = stations.known();
        assert_eq!(known.ids, vec!["11112222".to_owned()]);
        assert_eq!(known.stations.iter().map(|s| s.address).collect::<Vec<_>>(), vec![2, 3]);
        assert!(stations.forget(3));
        assert_eq!(stations.known().ids, vec!["11112222".to_owned()], "base stations 2.0 have no ID to forget");
    }

    #[test]
    fn a_station_that_was_never_heard_is_not_told_anything() {
        let stations = BaseStations::new(None);
        assert!(stations.tell(42, Power::On).is_err());
        assert!(stations.identify(42).is_err());
        assert!(stations.set_channel(42, 3).is_err());
        stations.remember(&[Heard { name: "HTC BS 5678".into(), address: 7 }]);
        assert_eq!(stations.identify(7).unwrap_err(), protocol::CommandError::OnlyV2.to_string());
        assert_eq!(stations.channel(7).unwrap_err(), protocol::CommandError::OnlyV2.to_string());
    }

    /// Base stations 2.0 that are heard one after the other.
    #[derive(Default)]
    struct Fake {
        /// Their addresses, and after how many looks each is heard.
        near: Vec<(u64, usize)>,
        /// Those that can't be written to while it listens.
        busy: Vec<u64>,
        listening: AtomicBool,
        /// Called at every look.
        look: Option<Box<dyn Fn(usize) + Send + Sync>>,
        written: Arc<Mutex<Vec<(u64, u8)>>>,
    }

    /// Wait until something has been written.
    fn until_written(written: &Mutex<Vec<(u64, u8)>>) {
        let start = Instant::now();
        while written.lock().unwrap().is_empty() {
            assert!(start.elapsed() < Duration::from_secs(10), "no base station is told anything");
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    impl Fake {
        const LOOKS: usize = 20;

        fn written(&self) -> Vec<(u64, u8)> {
            let mut written = self.written.lock().unwrap().clone();
            written.sort_unstable();
            written
        }
    }

    impl Radio for Fake {
        fn problem(&self) -> Option<String> {
            None
        }

        fn scan(&self, _: Duration, enough: &dyn Fn(&[Heard]) -> bool) -> Result<Vec<Heard>, String> {
            self.listening.store(true, Ordering::Release);
            let mut heard = Vec::new();
            for look in 0..Self::LOOKS {
                heard = self.near.iter().filter(|(_, at)| *at <= look).map(|(address, _)| near(*address)).collect();
                if let Some(call) = &self.look {
                    call(look);
                }
                if enough(&heard) {
                    break;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            self.listening.store(false, Ordering::Release);
            Ok(heard)
        }

        fn write(&self, address: u64, _: u128, frames: &[Vec<u8>]) -> Result<(), String> {
            if self.busy.contains(&address) && self.listening.load(Ordering::Acquire) {
                return Err("it doesn't answer".into());
            }
            self.written.lock().unwrap().push((address, frames[0][0]));
            Ok(())
        }
    }

    fn near(address: u64) -> Heard {
        Heard { name: format!("LHB-{address:08X}"), address }
    }

    /// Base stations of which these were heard in an earlier run.
    fn stations(known: &[u64], fake: Fake) -> (Arc<BaseStations>, Arc<Fake>) {
        let fake = Arc::new(fake);
        let stations = BaseStations::with_radio(None, Arc::clone(&fake) as _);
        stations.remember(&known.iter().map(|address| near(*address)).collect::<Vec<_>>());
        (stations, fake)
    }

    const ON: u8 = 1;
    const ASLEEP: u8 = 0;

    #[test]
    fn a_station_that_was_never_heard_before_is_woken_with_the_others() {
        let (stations, fake) = stations(&[1], Fake { near: vec![(1, 0), (2, 10)], ..Fake::default() });
        let outcome = stations.wake(Duration::ZERO);
        assert_eq!((outcome.stations.len(), outcome.problem("turned on")), (2, None));
        assert_eq!(fake.written(), [(1, ON), (2, ON)]);
        assert_eq!(stations.known().stations.len(), 2, "it is remembered");
    }

    #[test]
    fn a_neighbours_station_does_not_take_the_place_of_a_known_one() {
        let (stations, fake) = stations(&[1, 2], Fake { near: vec![(3, 0), (1, 0), (2, 10)], ..Fake::default() });
        assert_eq!(stations.wake(Duration::ZERO).stations.len(), 3);
        assert_eq!(fake.written(), [(1, ON), (2, ON), (3, ON)]);
    }

    #[test]
    fn a_station_is_told_as_soon_as_it_is_heard_and_again_if_that_fails() {
        // The second one is away for good; nobody waits for it.
        let written: Arc<Mutex<Vec<_>>> = Arc::default();
        let first = Arc::clone(&written);
        // The first is told while others are still listened for.
        let look = move |look| {
            if look == 5 {
                until_written(&first);
            }
        };
        let fake = Fake { near: vec![(1, 0), (3, 0)], busy: vec![3], look: Some(Box::new(look)), written, ..Fake::default() };
        let (stations, fake) = stations(&[1, 2, 3], fake);
        let outcome = stations.wake(Duration::ZERO);
        assert_eq!((outcome.stations.len(), outcome.problem("turned on")), (2, None));
        assert_eq!(fake.written(), [(1, ON), (3, ON)], "each once");
    }

    #[test]
    fn no_station_is_woken_after_openvrx_began_to_end() {
        // It ends while it listens, before the second is heard.
        let ending: Arc<Mutex<Option<Arc<BaseStations>>>> = Arc::default();
        let written: Arc<Mutex<Vec<_>>> = Arc::default();
        let (end, first) = (Arc::clone(&ending), Arc::clone(&written));
        let look = move |look| {
            if look == 5 {
                until_written(&first);
                end.lock().unwrap().as_ref().expect("set before").end_waking();
            }
        };
        let (stations, fake) = stations(&[1, 2], Fake { near: vec![(1, 0), (2, 5)], look: Some(Box::new(look)), written, ..Fake::default() });
        *ending.lock().unwrap() = Some(Arc::clone(&stations));
        stations.wake(Duration::ZERO);
        assert_eq!(fake.written(), [(1, ON)]);
        assert!(stations.wake(Duration::ZERO).problem("turned on").is_some());
        assert_eq!(fake.written(), [(1, ON)]);
        // Putting them to rest still works.
        assert_eq!(stations.rest(Power::Sleep, Duration::from_secs(10)).problem("put to rest"), None);
        assert_eq!(fake.written(), [(1, ASLEEP), (1, ON), (2, ASLEEP)]);
        ending.lock().unwrap().take();
    }

    #[test]
    fn an_id_that_fits_two_ids_is_not_guessed() {
        let known = Known { stations: Vec::new(), ids: vec!["11115678".into(), "22225678".into()] };
        assert_eq!(known.id_for("HTC BS 5678"), None);
    }

    #[test]
    fn problems_are_told_in_words() {
        let ok = Outcome { stations: vec![Done { name: "LHB-1".into(), power: Power::On, error: None }], failed: None };
        assert_eq!(ok.problem("turned on"), None);
        let some = Outcome {
            stations: vec![Done { name: "HTC BS 5678".into(), power: Power::On, error: Some("it didn't answer in time".into()) }],
            failed: None,
        };
        assert_eq!(some.problem("turned on").unwrap(), "Not every base station could be turned on. HTC BS 5678: it didn't answer in time.");
        let none = Outcome { stations: Vec::new(), failed: Some("this PC has no Bluetooth".into()) };
        assert_eq!(none.problem("turned on").unwrap(), "The base stations can't be turned on: this PC has no Bluetooth.");
    }
}
