//! The room: its file, and who has to know when it changes.

use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::time::{Duration, Instant};

use openvrx_core::events::{RuntimeEvent, SetupPlace};
use openvrx_core::logging;
use openvrx_core::runtime::Runtime;
use openvrx_ipc::room::RoomStatus;
use openvrx_room_setup::{RoomSetup, Rooms, Turns, Universe};
use openvrx_sessions::{lock, DrawnLine, SessionManager};
use tokio::sync::watch;

/// Tools that let the user drag the room around change it at every frame.
/// Their changes are saved when there was none for this long.
const CALM: Duration = Duration::from_secs(1);

/// A headset has to be in another tracking space for this long before its
/// room is used: while it starts, it may say one thing and then another.
const SETTLED: Duration = Duration::from_secs(3);

/// A line that is being drawn is forgotten when it wasn't sent for this
/// long.
const FORGOTTEN: Duration = Duration::from_secs(10);
/// Most points of such a line, and how far they may be from the middle of
/// the tracking space in metres.
const LONGEST_LINE: usize = 4096;
const FARTHEST_M: f32 = 1000.0;

/// Where the room is stored.
pub fn default_path() -> PathBuf {
    logging::runtime_dir().join("room-setup.toml")
}

/// The copy of the last file that was good.
fn backup_of(path: &Path) -> PathBuf {
    path.with_extension("toml.bak")
}

/// Where the user finds the play area.
const WHERE: &str = "in Settings, Play area on the PC, or on the Room page in the headset";

fn read(path: &Path) -> Result<Rooms, String> {
    let text = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
    // It would pass for rooms that nobody has set up, but OpenVRX never
    // writes one: something went wrong with the disk.
    if text.trim().is_empty() {
        return Err("there is nothing in it".into());
    }
    let mut rooms: Rooms = toml::from_str(&text).map_err(|e| e.to_string())?;
    for problem in rooms.check()? {
        tracing::warn!(path = %path.display(), problem, "one of the other rooms can't be used and is left out");
    }
    Ok(rooms)
}

/// Read the rooms, and what the user has to know about that.
fn load(path: &Path) -> (Rooms, Option<String>) {
    let backup = backup_of(path);
    if !path.exists() && !backup.exists() {
        return (Rooms::default(), None);
    }
    let error = match read(path) {
        Ok(rooms) => return (rooms, None),
        Err(error) => error,
    };
    tracing::warn!(path = %path.display(), error, "the room setup can't be read");
    // Somebody may want to look at it, and the next change replaces it.
    let broken = path.with_extension("broken.toml");
    if path.exists() {
        if let Err(error) = std::fs::copy(path, &broken) {
            tracing::warn!(path = %broken.display(), %error, "the broken file can't be kept");
        }
    }
    match read(&backup) {
        Ok(rooms) => {
            let told = format!("The file with your play area was damaged, so the copy from before the last change is used. Check your play area {WHERE}.");
            (rooms, Some(told))
        }
        Err(error) => {
            tracing::warn!(path = %backup.display(), error, "there is no copy of the room setup either");
            (Rooms::default(), Some(format!("The file with your play area is damaged and there is no copy of it. Set your play area up again {WHERE}.")))
        }
    }
}

/// The rooms as they are to be when the runtime starts the next time.
struct Kept {
    rooms: Rooms,
    /// When it changed, if that isn't saved yet.
    changed: Option<Instant>,
    /// Why it can't be saved.
    problem: Option<String>,
    /// What was wrong with the file.
    damaged: Option<String>,
    /// The room that was taken over isn't used, because it belongs somewhere
    /// else.
    elsewhere: Option<String>,
    /// The headset's tracking space, and since when it is that one.
    here: Option<(Universe, Instant)>,
}

/// Keeps the room setup, on disk and in memory.
pub struct RoomKeeper {
    runtime: Arc<Runtime>,
    path: PathBuf,
    /// The room in force.
    room: watch::Sender<RoomSetup>,
    /// Locked while a change is worked out, so that two changes at the same
    /// time don't lose one.
    kept: Mutex<Kept>,
    sessions: OnceLock<Weak<SessionManager>>,
    work: Mutex<Work>,
}

/// What somebody is doing to the room at the moment.
#[derive(Default)]
struct Work {
    /// Who draws a boundary, and when their line was sent the last time,
    /// while there is one.
    drawing: Option<(Option<SetupPlace>, Instant)>,
    /// Who sets the room up step by step.
    turns: Turns,
}

impl RoomKeeper {
    /// Read the room from `path`.
    pub fn load(runtime: Arc<Runtime>, path: PathBuf) -> Arc<Self> {
        let (rooms, damaged) = load(&path);
        let room = rooms.room().clone();
        let kept = Mutex::new(Kept { rooms, changed: None, problem: None, damaged, elsewhere: None, here: None });
        Arc::new(Self { runtime, path, room: watch::Sender::new(room), kept, sessions: OnceLock::new(), work: Mutex::default() })
    }

    /// Tell this manager about changes from now on.
    pub fn connect(&self, sessions: &Arc<SessionManager>) {
        let first = self.sessions.set(Arc::downgrade(sessions)).is_ok();
        debug_assert!(first, "there is one session manager");
    }

    /// The room.
    pub fn current(&self) -> RoomSetup {
        self.room.borrow().clone()
    }

    /// The numbers of the base stations' rooms that are set up.
    pub fn set_up_with_base_stations(&self) -> Vec<u64> {
        lock(&self.kept).rooms.set_up_in("lighthouse")
    }

    /// Be told when it changes.
    pub fn watch(&self) -> watch::Receiver<RoomSetup> {
        self.room.subscribe()
    }

    /// Replace the room, and save it at once.
    pub fn replace(&self, room: RoomSetup) -> Result<(), String> {
        room.check().map_err(|problem| format!("there can't be a room like that: {problem}"))?;
        let mut kept = lock(&self.kept);
        let mut rooms = kept.rooms.clone();
        let here = kept.here.as_ref().map(|(here, _)| here);
        rooms.replace(room.clone(), here).map_err(|problem| format!("this play area can't be used here: {problem}"))?;
        self.save(&rooms)?;
        (kept.rooms, kept.changed, kept.problem, kept.damaged, kept.elsewhere) = (rooms, None, None, None, None);
        // Nobody goes on with a setup that was begun in the room before.
        lock(&self.work).turns.leave(None);
        self.use_room(room);
        Ok(())
    }

    /// The headset that is there tracks in this space.  Once that is sure,
    /// the room that belongs to it is used.  When there is none, only users
    /// of base stations are asked for one (`openvrx_room_setup::Asking`).
    pub fn follow(&self, here: Universe, now: Instant) {
        let mut kept = lock(&self.kept);
        let since = match &kept.here {
            Some((old, since)) if *old == here => *since,
            _ => now,
        };
        kept.here = Some((here.clone(), since));
        if now.duration_since(since) < SETTLED {
            return;
        }
        let before = kept.rooms.room().clone();
        let elsewhere = kept.rooms.is_from_elsewhere(&here);
        if !kept.rooms.enter(&here) {
            return;
        }
        kept.elsewhere = elsewhere.then(|| {
            format!("The play area you imported from SteamVR was set up in another tracking space than the one your headset is in, so it isn't used here. Check your play area {WHERE}.")
        });
        kept.changed = Some(now);
        // Two rooms without a play area look the same, but what somebody
        // does to one doesn't belong into the other.
        self.runtime.events().publish(RuntimeEvent::RoomStatusChanged);
        let room = kept.rooms.room().clone();
        if room != before {
            tracing::info!(system = here.system, id = here.id, set_up = room.has_play_area(), "another tracking space: its own room is used");
            self.use_room(room);
        }
    }

    /// Change the room.  Unless it is to be kept, the change is forgotten
    /// when the runtime ends.
    pub fn edit(&self, keep: bool, edit: &dyn Fn(&mut RoomSetup)) {
        let mut kept = lock(&self.kept);
        if keep {
            let here = kept.here.as_ref().map(|(here, _)| here.clone());
            edit(kept.rooms.room_mut(here.as_ref()));
            kept.changed = Some(Instant::now());
        }
        let mut room = self.current();
        edit(&mut room);
        if room != self.current() {
            self.use_room(room);
        }
    }

    /// Who sets it up, and where it belongs.
    pub fn status(&self) -> RoomStatus {
        let space = lock(&self.kept).rooms.space().map(str::to_owned);
        let work = lock(&self.work);
        RoomStatus { set_up_by: work.turns.holder(), left: work.turns.is_left(), space, dashboard: false }
    }

    /// The room is being set up somewhere, or isn't any more.  Only with
    /// `take_over` that is taken from somebody else.  `left`: the user can
    /// still go on with it.
    pub fn set_up(&self, by: SetupPlace, under_way: bool, take_over: bool, left: bool, now: Instant) {
        let mut work = lock(&self.work);
        let was_left = work.turns.is_left();
        work.turns.leave(left.then_some(now));
        if !work.turns.tell(by, under_way, take_over, now) && left == was_left {
            return;
        }
        let holder = work.turns.holder();
        tracing::info!(?holder, left, "the room is set up by somebody else now");
        // The line of the one before goes with them.
        if work.drawing.is_some_and(|(owner, _)| owner.is_some() && owner != holder) {
            self.show_line(&mut work, Vec::new(), None, false, None, now);
        }
        self.runtime.events().publish(RuntimeEvent::RoomStatusChanged);
    }

    /// Somebody is drawing the edge of the room, on a floor at `floor` if
    /// that isn't the room's; without points they are done.  While somebody
    /// else sets the room up, or has a line there, nothing happens.
    pub fn draw(&self, line: Vec<[f32; 2]>, floor: Option<f32>, wrong: bool, by: Option<SetupPlace>, now: Instant) -> Result<(), String> {
        let possible = line.iter().flatten().chain(&floor).all(|v| v.is_finite() && v.abs() <= FARTHEST_M);
        if line.len() > LONGEST_LINE || !possible {
            return Err("there can't be a line like that".into());
        }
        let mut work = lock(&self.work);
        let mine = |(owner, _): (Option<SetupPlace>, Instant)| owner.is_none() || by.is_none() || owner == by;
        if !work.turns.may_draw(by) || (line.is_empty() && !work.drawing.is_some_and(mine)) {
            return Ok(());
        }
        self.show_line(&mut work, line, floor, wrong, by, now);
        Ok(())
    }

    fn show_line(&self, work: &mut Work, line: Vec<[f32; 2]>, floor: Option<f32>, wrong: bool, by: Option<SetupPlace>, now: Instant) {
        work.drawing = (!line.is_empty()).then_some((by, now));
        if let Some(sessions) = self.sessions.get().and_then(Weak::upgrade) {
            sessions.draw_room((!line.is_empty()).then(|| DrawnLine { points: line.clone(), floor, wrong }));
        }
        self.runtime.events().publish(RuntimeEvent::RoomDrawing { line, wrong, by });
    }

    /// Whoever was drawing or setting the room up has ended without a word, or
    /// didn't come back: the boundary has to show again, and somebody else can
    /// begin.
    pub fn forget_the_silent(&self, now: Instant) {
        let mut work = lock(&self.work);
        if work.drawing.is_some_and(|(_, last)| now.saturating_duration_since(last) >= FORGOTTEN) {
            tracing::warn!("nobody goes on with the line that was drawn; the boundary shows again");
            self.show_line(&mut work, Vec::new(), None, false, None, now);
        }
        if work.turns.forget(now) {
            tracing::info!("whoever set the room up says nothing any more, or didn't come back to it");
            self.runtime.events().publish(RuntimeEvent::RoomStatusChanged);
        }
    }

    /// Whether programs changed something, and leave it alone now.
    pub fn wants_saving(&self) -> bool {
        lock(&self.kept).changed.is_some_and(|changed| changed.elapsed() >= CALM)
    }

    /// Save what programs changed.
    pub fn save_changes(&self) {
        let mut kept = lock(&self.kept);
        if kept.changed.take().is_none() {
            return;
        }
        kept.problem = self.save(&kept.rooms).err();
        if let Some(problem) = &kept.problem {
            tracing::error!(problem, "the room can't be saved");
        }
    }

    /// What the user has to know: the room can't be saved, couldn't be read,
    /// or belongs somewhere else.
    pub fn problem(&self) -> Option<String> {
        let kept = lock(&self.kept);
        kept.problem.clone().or_else(|| kept.damaged.clone()).or_else(|| kept.elsewhere.clone())
    }

    fn save(&self, rooms: &Rooms) -> Result<(), String> {
        let failed = |e: std::io::Error| format!("cannot save the room setup to {}: {e}", self.path.display());
        let text = toml::to_string_pretty(rooms).map_err(|e| e.to_string())?;
        if let Some(folder) = self.path.parent() {
            std::fs::create_dir_all(folder).map_err(failed)?;
        }
        let new = self.path.with_extension("toml.new");
        // On the disk before it takes the old one's place, so that a power
        // cut leaves one of them whole.
        let mut file = std::fs::File::create(&new).map_err(failed)?;
        file.write_all(text.as_bytes()).and_then(|()| file.sync_all()).map_err(failed)?;
        drop(file);
        // A broken file is no copy, and neither is one without a play area
        // when the copy has one.
        let worth_keeping = |old: Rooms| old.has_play_area() || !read(&backup_of(&self.path)).is_ok_and(|copy| copy.has_play_area());
        if self.path.exists() && read(&self.path).is_ok_and(worth_keeping) {
            if let Err(error) = std::fs::copy(&self.path, backup_of(&self.path)) {
                tracing::warn!(%error, "no copy of the last room setup could be made");
            }
        }
        std::fs::rename(&new, &self.path).map_err(failed)?;
        tracing::info!(path = %self.path.display(), "room setup saved");
        Ok(())
    }

    fn use_room(&self, room: RoomSetup) {
        self.room.send_replace(room.clone());
        if let Some(sessions) = self.sessions.get().and_then(Weak::upgrade) {
            sessions.set_room(&room);
        }
        self.runtime.events().publish(RuntimeEvent::RoomChanged);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_room_survives_a_restart_and_a_broken_file_is_kept() {
        let folder = std::env::temp_dir().join(format!("openvrxd-room-{}", std::process::id()));
        let path = folder.join("room-setup.toml");
        let runtime = Arc::new(Runtime::new());
        let keeper = RoomKeeper::load(Arc::clone(&runtime), path.clone());
        let mut watcher = keeper.watch();
        let room = RoomSetup { floor_height: Some(0.25), ..Default::default() };
        keeper.replace(room.clone()).unwrap();
        assert!(watcher.has_changed().unwrap());
        assert_eq!(watcher.borrow_and_update().floor_height, Some(0.25));
        assert_eq!(RoomKeeper::load(Arc::clone(&runtime), path.clone()).current().floor_height, Some(0.25));

        // What a tool only tries out isn't saved, not even along with
        // something else.
        keeper.edit(false, &|room| room.play_area_yaw = 1.0);
        keeper.edit(true, &|room| room.floor_height = Some(0.5));
        assert_eq!((keeper.current().play_area_yaw, keeper.current().floor_height), (1.0, Some(0.5)));
        let saved = || RoomKeeper::load(Arc::clone(&runtime), path.clone()).current();
        assert!(!keeper.wants_saving(), "the tool may not be done yet");
        keeper.save_changes();
        assert_eq!((saved().play_area_yaw, saved().floor_height), (0.0, Some(0.5)));
        assert_eq!(keeper.problem(), None);

        // Broken: the copy from before the last change is used, the user is
        // told, and the broken file is kept.
        for broken in ["floor_height = \"high\"", "floor_height = nan", "", " \n"] {
            std::fs::write(&path, broken).unwrap();
            let keeper = RoomKeeper::load(Arc::clone(&runtime), path.clone());
            assert_eq!(keeper.current().floor_height, Some(0.25), "{broken}");
            assert!(keeper.problem().is_some_and(|p| p.contains("damaged")));
            assert_eq!(std::fs::read_to_string(folder.join("room-setup.broken.toml")).unwrap(), broken);
        }
        std::fs::write(&path, "[").unwrap();
        let keeper = RoomKeeper::load(Arc::clone(&runtime), path.clone());
        keeper.replace(RoomSetup { floor_height: Some(0.75), ..Default::default() }).unwrap();
        assert_eq!(keeper.problem(), None, "it's good again");
        assert_eq!(std::fs::read_to_string(backup_of(&path)).unwrap().matches("0.25").count(), 1, "a broken file is no copy");
        // Nor is one without a play area, while the copy has one.
        std::fs::write(&path, toml::to_string_pretty(&Rooms::default()).unwrap()).unwrap();
        keeper.replace(RoomSetup { floor_height: Some(0.75), ..Default::default() }).unwrap();
        assert_eq!(std::fs::read_to_string(backup_of(&path)).unwrap().matches("0.25").count(), 1);
        assert!(keeper.replace(RoomSetup { floor_height: Some(f32::NAN), ..Default::default() }).is_err());
        assert_eq!(keeper.current().floor_height, Some(0.75));
        // Not even a copy.
        std::fs::write(&path, "[").unwrap();
        std::fs::remove_file(backup_of(&path)).unwrap();
        let keeper = RoomKeeper::load(runtime, path.clone());
        assert_eq!(keeper.current(), RoomSetup::default());
        assert!(keeper.problem().is_some_and(|p| p.contains("again")));
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn a_line_that_nobody_goes_on_with_is_forgotten() {
        let runtime = Arc::new(Runtime::new());
        let keeper = RoomKeeper::load(Arc::clone(&runtime), std::env::temp_dir().join("openvrxd-no-such-room").join("room-setup.toml"));
        let mut events = runtime.events().subscribe();
        let now = Instant::now();
        assert!(keeper.draw(vec![[f32::NAN, 0.0]], None, false, None, now).is_err());
        assert!(keeper.draw(vec![[0.0; 2]; LONGEST_LINE + 1], None, false, None, now).is_err());
        keeper.draw(Vec::new(), None, false, None, now).unwrap();
        assert!(events.try_recv().is_err(), "there was none");
        keeper.draw(vec![[0.0, 0.0], [1.0, 0.0]], Some(-0.1), true, None, now).unwrap();
        assert!(matches!(events.try_recv(), Ok(RuntimeEvent::RoomDrawing { line, wrong: true, .. }) if line.len() == 2));
        keeper.forget_the_silent(now + FORGOTTEN / 2);
        assert!(events.try_recv().is_err());
        keeper.forget_the_silent(now + FORGOTTEN);
        assert!(matches!(events.try_recv(), Ok(RuntimeEvent::RoomDrawing { line, .. }) if line.is_empty()));
    }

    #[test]
    fn the_room_is_set_up_in_one_place_at_a_time() {
        use SetupPlace::{Headset, Pc};
        let runtime = Arc::new(Runtime::new());
        let keeper = RoomKeeper::load(Arc::clone(&runtime), std::env::temp_dir().join("openvrxd-no-such-room").join("room-setup.toml"));
        let mut events = runtime.events().subscribe();
        let now = Instant::now();
        let line = vec![[0.0, 0.0], [1.0, 0.0]];
        keeper.set_up(Pc, true, false, false, now);
        assert_eq!((keeper.status().set_up_by, events.try_recv()), (Some(Pc), Ok(RuntimeEvent::RoomStatusChanged)));
        keeper.draw(line.clone(), None, false, Some(Pc), now).unwrap();
        assert!(matches!(events.try_recv(), Ok(RuntimeEvent::RoomDrawing { by: Some(Pc), .. })));
        // The headset can neither begin, nor draw, nor take the line away.
        keeper.set_up(Headset, true, false, false, now);
        keeper.draw(line.clone(), None, false, Some(Headset), now).unwrap();
        keeper.draw(Vec::new(), None, false, Some(Headset), now).unwrap();
        assert!(events.try_recv().is_err() && keeper.status().set_up_by == Some(Pc));
        // Unless the user wants to go on there: then the line goes too.
        keeper.set_up(Headset, true, true, false, now);
        assert!(matches!(events.try_recv(), Ok(RuntimeEvent::RoomDrawing { line, .. }) if line.is_empty()));
        assert_eq!((keeper.status().set_up_by, events.try_recv()), (Some(Headset), Ok(RuntimeEvent::RoomStatusChanged)));
        // Its app has ended without a word.
        keeper.forget_the_silent(now + Duration::from_secs(5));
        assert_eq!(keeper.status().set_up_by, Some(Headset));
        keeper.forget_the_silent(now + Duration::from_secs(10));
        assert_eq!((keeper.status().set_up_by, events.try_recv()), (None, Ok(RuntimeEvent::RoomStatusChanged)));
    }

    #[test]
    fn a_setup_that_was_left_can_be_gone_on_with_until_it_is_over() {
        use SetupPlace::Headset;
        let folder = std::env::temp_dir().join(format!("openvrxd-left-{}", std::process::id()));
        let runtime = Arc::new(Runtime::new());
        let keeper = RoomKeeper::load(Arc::clone(&runtime), folder.join("room-setup.toml"));
        let now = Instant::now();
        let come_back = || keeper.set_up(Headset, true, false, false, now);
        let ends: [&dyn Fn(); 3] = [
            &|| {
                come_back();
                keeper.set_up(Headset, false, false, false, now);
            },
            &|| keeper.replace(RoomSetup { floor_height: Some(0.25), ..Default::default() }).unwrap(),
            &|| keeper.forget_the_silent(now + openvrx_room_setup::SETUP_KEPT),
        ];
        for (number, end) in ends.into_iter().enumerate() {
            come_back();
            keeper.set_up(Headset, false, false, true, now);
            assert_eq!((keeper.status().set_up_by, keeper.status().left), (None, true), "{number}");
            keeper.forget_the_silent(now + Duration::from_secs(60));
            assert!(keeper.status().left, "{number}");
            let mut events = runtime.events().subscribe();
            end();
            // Whoever waits for it hears that.
            let heard = events.try_recv();
            assert!(!keeper.status().left, "{number}");
            assert!(matches!(heard, Ok(RuntimeEvent::RoomStatusChanged | RuntimeEvent::RoomChanged)), "{number}: {heard:?}");
        }
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn an_imported_room_of_another_tracking_space_is_not_used_and_the_user_is_told() {
        let folder = std::env::temp_dir().join(format!("openvrxd-imported-{}", std::process::id()));
        let path = folder.join("room-setup.toml");
        let runtime = Arc::new(Runtime::new());
        let imported = RoomSetup { floor_height: Some(0.5), measured_in: Some(u64::MAX), ..Default::default() };
        let space = |id| Universe { system: "lighthouse".into(), id: Some(id) };
        let start = Instant::now();
        let at = |seconds| start + Duration::from_secs(seconds);
        // No headset has been on yet, and the runtime starts again.
        RoomKeeper::load(Arc::clone(&runtime), path.clone()).replace(imported.clone()).unwrap();
        let keeper = RoomKeeper::load(runtime, path);
        assert_eq!((keeper.current(), keeper.problem()), (imported.clone(), None));
        keeper.follow(space(8), at(0));
        keeper.follow(space(8), at(4));
        assert!(!keeper.current().has_play_area(), "its walls would be anywhere");
        assert!(keeper.problem().is_some_and(|p| p.contains("another tracking space")));
        assert!(keeper.replace(imported.clone()).is_err());
        // Where it belongs, everything is right.
        keeper.follow(space(u64::MAX), at(10));
        keeper.follow(space(u64::MAX), at(14));
        assert_eq!((keeper.current(), keeper.problem()), (imported, None));
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn each_tracking_space_has_its_own_room() {
        let folder = std::env::temp_dir().join(format!("openvrxd-rooms-{}", std::process::id()));
        let path = folder.join("room-setup.toml");
        let runtime = Arc::new(Runtime::new());
        let keeper = RoomKeeper::load(Arc::clone(&runtime), path.clone());
        let floor = |height| RoomSetup { floor_height: Some(height), ..Default::default() };
        let space = |id| Universe { system: "lighthouse".into(), id: Some(id) };
        let start = Instant::now();
        let at = |seconds| start + Duration::from_secs(seconds);
        keeper.follow(space(1), at(0));
        // Set up before it was sure: it belongs to this one all the same.
        keeper.replace(floor(0.1)).unwrap();
        keeper.follow(space(1), at(10));
        assert_eq!(keeper.current(), floor(0.1));
        // Something else for a moment.
        keeper.follow(space(2), at(11));
        keeper.follow(space(2), at(12));
        assert_eq!(keeper.current(), floor(0.1));
        keeper.follow(space(1), at(13));
        // Really somewhere else: ask again.
        keeper.follow(space(2), at(20));
        keeper.follow(space(2), at(24));
        assert!(!keeper.current().has_play_area());
        // Yet another one, where nothing is set up either: everybody who
        // shows the room hears that it isn't the same.
        let (before, mut events) = (keeper.status().space, runtime.events().subscribe());
        keeper.follow(space(3), at(25));
        keeper.follow(space(3), at(29));
        assert!(before.is_some() && keeper.status().space != before);
        assert_eq!(events.try_recv(), Ok(RuntimeEvent::RoomStatusChanged));
        keeper.follow(space(2), at(30));
        keeper.follow(space(2), at(34));
        keeper.replace(floor(0.2)).unwrap();
        // Also after a restart.
        let keeper = RoomKeeper::load(runtime, path.clone());
        assert_eq!(keeper.current(), floor(0.2));
        keeper.follow(space(1), at(40));
        keeper.follow(space(1), at(44));
        assert_eq!(keeper.current(), floor(0.1));
        std::fs::remove_dir_all(folder).unwrap();
    }
}
