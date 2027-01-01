//! The rooms of every tracking system the user has: a play area belongs to
//! the tracking space it was measured in.
//!
//! Base stations that are set up elsewhere, and headsets that track in
//! another way, have a tracking space of their own ("universe" in OpenVR,
//! `Prop_CurrentUniverseId_Uint64`), in which the old walls would be
//! anywhere.  So each one has its own room; one that is new has none, and
//! the user is asked for it.

use serde::{Deserialize, Serialize};

use crate::RoomSetup;

/// Most rooms that are kept besides the one in use.
const MOST: usize = 16;
/// The only tracking system OpenVRX worked with before rooms knew theirs.
const FIRST_SYSTEM: &str = "lighthouse";

/// The tracking space a headset is in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Universe {
    /// Name of the tracking system (`Prop_TrackingSystemName_String`).
    pub system: String,
    /// Its number for the space, once it is known.  Base stations have to be
    /// seen for that.
    pub id: Option<u64>,
}

impl Universe {
    /// How it is called in the file.
    fn key(&self) -> String {
        match self.id {
            Some(id) => format!("{}:{id:x}", self.system),
            None => self.system.clone(),
        }
    }
}

/// Whether two rooms are in the same tracking space, by what
/// [`Rooms::space`] says about them.  While one of them doesn't know its
/// number, or nothing at all, they may be.
pub fn may_be_same_space(a: Option<&str>, b: Option<&str>) -> bool {
    let (Some(a), Some(b)) = (a, b) else { return true };
    a == b || (system_of(a) == system_of(b) && !(a.contains(':') && b.contains(':')))
}

/// The number of a tracking space ("universe" in OpenVR), by what
/// [`Rooms::space`] says about it.  `None` while it isn't known.
pub fn number_of_space(space: &str) -> Option<u64> {
    u64::from_str_radix(space.rsplit_once(':')?.1, 16).ok()
}

/// The number of a tracking space in files, written as in a key: numbers in
/// TOML aren't large enough for every one.
pub(crate) mod number_as_text {
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    pub fn serialize<S: Serializer>(number: &Option<u64>, to: S) -> Result<S::Ok, S::Error> {
        number.map(|number| format!("{number:x}")).serialize(to)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(from: D) -> Result<Option<u64>, D::Error> {
        let text = Option::<String>::deserialize(from)?;
        text.map(|text| u64::from_str_radix(&text, 16).map_err(serde::de::Error::custom)).transpose()
    }
}

/// The key of a tracking space of which only the number is known.
fn only_number(id: u64) -> String {
    format!(":{id:x}")
}

/// The tracking system in a key.
fn system_of(key: &str) -> &str {
    key.rsplit_once(':').map_or(key, |(system, _)| system)
}

/// A room and where it belongs.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Other {
    universe: String,
    #[serde(flatten)]
    room: RoomSetup,
}

/// Every room, as the file has them.  Files of earlier versions have only
/// one, without its tracking space.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Rooms {
    /// Where the room in use belongs; nothing while that isn't known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    universe: Option<String>,
    #[serde(flatten)]
    room: RoomSetup,
    /// The others, the one that was used last first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    others: Vec<Other>,
}

impl Rooms {
    /// The room in use.
    pub fn room(&self) -> &RoomSetup {
        &self.room
    }

    /// The tracking space it belongs to, once that is known.
    pub fn space(&self) -> Option<&str> {
        self.universe.as_deref()
    }

    /// Whether there is a play area in any of them.
    pub fn has_play_area(&self) -> bool {
        self.room.has_play_area() || self.others.iter().any(|other| other.room.has_play_area())
    }

    /// The numbers of this tracking system's spaces that have a play area, the
    /// one in use first.
    pub fn set_up_in(&self, system: &str) -> Vec<u64> {
        let all = std::iter::once((self.space(), &self.room)).chain(self.others.iter().map(|other| (Some(other.universe.as_str()), &other.room)));
        let set_up = all.filter(|(_, room)| room.has_play_area()).filter_map(|(space, _)| space);
        set_up.filter(|space| system_of(space) == system).filter_map(number_of_space).collect()
    }

    /// The same, to change it.  `here` is the tracking space of the headset
    /// that is there, even if it isn't sure yet: a room that had none is
    /// measured in this one, unless it says itself where it was measured.
    pub fn room_mut(&mut self, here: Option<&Universe>) -> &mut RoomSetup {
        if self.universe.is_none() && self.room.measured_in.is_none() {
            self.universe = here.map(Universe::key);
        }
        &mut self.room
    }

    /// Use another room instead of this one, where the headset is.  One that
    /// was measured somewhere else is refused, once it is known where that is.
    pub fn replace(&mut self, room: RoomSetup, here: Option<&Universe>) -> Result<(), String> {
        if let Some(here) = here {
            self.enter(here);
        }
        let number = self.space().and_then(number_of_space);
        if number.is_some() && room.measured_in.is_some() && number != room.measured_in {
            return Err("it was set up in another tracking space than the one your headset is in".into());
        }
        if self.universe.is_none() {
            self.universe = here.map(Universe::key);
        }
        self.room = room;
        Ok(())
    }

    /// Where the room in use says it was measured, while OpenVRX doesn't know
    /// better.
    fn said(&self) -> Option<u64> {
        self.room.measured_in.filter(|_| self.space().and_then(number_of_space).is_none())
    }

    /// Whether the room in use turns out to be of another tracking space than
    /// this one, by what it says itself.
    pub fn is_from_elsewhere(&self, here: &Universe) -> bool {
        self.said().is_some_and(|said| here.id.is_some_and(|id| id != said))
    }

    /// The headset is in this tracking space: use its room.  Returns true
    /// when something changed that has to be saved, or used.
    pub fn enter(&mut self, here: &Universe) -> bool {
        let key = here.key();
        let current = self.universe.as_deref();
        if current == Some(key.as_str()) {
            return false;
        }
        // From before rooms knew where they belong, or nobody's.
        let said = self.said();
        let fits = !self.is_from_elsewhere(here)
            && match current {
                Some(current) => system_of(current) == here.system && (here.id.is_none() || !current.contains(':')),
                // It says where it belongs, or will once the number is known.
                None => said.is_some() || !self.room.has_play_area() || here.system == FIRST_SYSTEM,
            };
        let known = |others: &[Other]| {
            let same = others.iter().position(|o| o.universe == key || here.id.is_some_and(|id| o.universe == only_number(id)));
            // While the number isn't known, the one that was used last; and
            // one that was made before its number was known.
            same.or_else(|| others.iter().position(|o| system_of(&o.universe) == here.system && (here.id.is_none() || !o.universe.contains(':'))))
        };
        if fits && (here.id.is_none() || said.is_some() || !self.others.iter().any(|o| o.universe == key)) {
            if here.id.is_none() {
                // The number comes later.
                return false;
            }
            self.universe = Some(key);
            return true;
        }
        let next = match known(&self.others) {
            Some(at) => {
                let other = self.others.remove(at);
                let universe = if here.id.is_some() { key } else { other.universe };
                Other { universe, room: other.room }
            }
            None => Other { universe: key, room: RoomSetup::default() },
        };
        let before = self.universe.replace(next.universe).unwrap_or_else(|| FIRST_SYSTEM.to_owned());
        let universe = said.map_or(before, only_number);
        let room = std::mem::replace(&mut self.room, next.room);
        if room.has_play_area() {
            self.others.insert(0, Other { universe, room });
            self.others.truncate(MOST);
        }
        true
    }

    /// Whether the room can be used.  Others that can't are dropped, with
    /// what is wrong with them.
    pub fn check(&mut self) -> Result<Vec<String>, String> {
        self.room.check()?;
        let mut problems = Vec::new();
        self.others.retain(|other| other.room.check().map_err(|problem| problems.push(problem)).is_ok());
        Ok(problems)
    }
}

impl From<RoomSetup> for Rooms {
    fn from(room: RoomSetup) -> Self {
        Self { room, ..Self::default() }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn universe(system: &str, id: impl Into<Option<u64>>) -> Universe {
        Universe { system: system.into(), id: id.into() }
    }

    fn floor(height: f32) -> RoomSetup {
        RoomSetup { floor_height: Some(height), ..RoomSetup::default() }
    }

    #[test]
    fn the_number_of_a_space_is_the_one_the_headset_said() {
        let mut rooms = Rooms::default();
        rooms.enter(&universe("lighthouse", 1_234_567_890));
        assert_eq!(rooms.space().and_then(number_of_space), Some(1_234_567_890));
        assert_eq!((number_of_space("lighthouse"), number_of_space("some:name")), (None, None));
    }

    #[test]
    fn other_base_stations_and_headsets_have_rooms_of_their_own() {
        let mut rooms = Rooms::default();
        let (home, friend, other) = (universe("lighthouse", 7), universe("lighthouse", 8), universe("oculus", None));
        assert!(rooms.enter(&home));
        *rooms.room_mut(None) = floor(0.1);
        assert!(!rooms.enter(&home), "nothing changed");
        assert!(rooms.enter(&friend));
        assert!(!rooms.room().has_play_area(), "the old walls would be anywhere: ask again");
        *rooms.room_mut(None) = floor(0.2);
        assert!(rooms.enter(&other));
        assert!(!rooms.room().has_play_area());
        // An empty one isn't kept, the others are.
        assert!(rooms.enter(&home));
        assert_eq!(rooms.room(), &floor(0.1));
        assert_eq!(rooms.others.len(), 1);
        assert!(rooms.enter(&friend));
        assert_eq!(rooms.room(), &floor(0.2));
        rooms.enter(&other);
        *rooms.room_mut(None) = floor(0.3);
        rooms.enter(&universe("lighthouse", 9));
        assert_eq!(rooms.set_up_in("lighthouse"), [8, 7], "the new one isn't set up");
        assert!(rooms.set_up_in("oculus").is_empty(), "it has no number");
    }

    #[test]
    fn rooms_without_a_play_area_differ_by_their_space() {
        let mut rooms = Rooms::default();
        assert_eq!(rooms.space(), None);
        rooms.enter(&universe("lighthouse", 7));
        let home = rooms.space().map(str::to_owned);
        rooms.enter(&universe("lighthouse", 8));
        assert!(!may_be_same_space(home.as_deref(), rooms.space()));
        assert!(may_be_same_space(home.as_deref(), home.as_deref()) && may_be_same_space(None, home.as_deref()));
        assert!(may_be_same_space(Some("lighthouse"), home.as_deref()), "its number came later");
        assert!(!may_be_same_space(Some("oculus"), home.as_deref()));
    }

    #[test]
    fn until_the_base_stations_are_seen_the_last_room_stays() {
        let mut rooms = Rooms::default();
        rooms.enter(&universe("lighthouse", 7));
        *rooms.room_mut(None) = floor(0.1);
        assert!(!rooms.enter(&universe("lighthouse", None)));
        assert_eq!(rooms.room(), &floor(0.1));
        // Another headset, and back, still without a base station.
        rooms.enter(&universe("oculus", 1));
        *rooms.room_mut(None) = floor(0.3);
        assert!(rooms.enter(&universe("lighthouse", None)));
        assert_eq!(rooms.room(), &floor(0.1));
        assert!(!rooms.enter(&universe("lighthouse", 7)), "it is the same one");
        // Made before the number was known: it belongs to the first number.
        let mut rooms = Rooms::default();
        *rooms.room_mut(Some(&universe("lighthouse", None))) = floor(0.4);
        assert!(rooms.enter(&universe("lighthouse", 9)));
        assert_eq!(rooms.room(), &floor(0.4));
        assert!(rooms.enter(&universe("lighthouse", 10)));
        assert!(!rooms.room().has_play_area());
    }

    #[test]
    fn a_room_that_says_where_it_was_measured_is_used_nowhere_else() {
        let imported = |id| RoomSetup { measured_in: Some(id), ..floor(0.5) };
        // Nothing has been tracked yet, or only the kind of tracking is known.
        for early in [None, Some(universe("lighthouse", None))] {
            let mut rooms = Rooms::default();
            rooms.replace(imported(7), early.as_ref()).unwrap();
            assert!(!rooms.enter(&universe("lighthouse", None)), "the number comes later");
            // Programs may change it meanwhile.
            rooms.room_mut(Some(&universe("lighthouse", 8))).origin_mode = crate::TrackingOriginMode::Seated;
            let mut at_home = rooms.clone();
            assert!(!at_home.is_from_elsewhere(&universe("lighthouse", 7)) && at_home.enter(&universe("lighthouse", 7)));
            assert_eq!((at_home.room().floor_height, at_home.space()), (Some(0.5), Some("lighthouse:7")));

            assert!(rooms.is_from_elsewhere(&universe("lighthouse", 8)) && rooms.enter(&universe("lighthouse", 8)));
            assert!(!rooms.room().has_play_area(), "its walls would be anywhere");
            // It waits for its own space, also in the file.
            let mut rooms: Rooms = serde_json::from_str(&serde_json::to_string(&rooms).unwrap()).unwrap();
            assert!(rooms.enter(&universe("some_headset", 7)));
            assert_eq!((rooms.room().floor_height, rooms.space()), (Some(0.5), Some("some_headset:7")));
            assert!(!rooms.is_from_elsewhere(&universe("lighthouse", 8)), "it is known where it belongs");
        }
        // Where the headset is known to be, only its own is taken.
        let mut rooms = Rooms::default();
        assert!(rooms.replace(imported(7), Some(&universe("lighthouse", 8))).is_err());
        assert!(!rooms.room().has_play_area());
        rooms.replace(imported(8), Some(&universe("lighthouse", 8))).unwrap();
        // The user may insist: then it says nothing.
        rooms.replace(floor(0.5), Some(&universe("lighthouse", 8))).unwrap();
        assert_eq!((rooms.room(), rooms.space()), (&floor(0.5), Some("lighthouse:8")));
    }

    #[test]
    fn a_room_from_before_belongs_to_the_first_base_stations() {
        let mut rooms = Rooms::from(floor(0.1));
        assert!(!rooms.enter(&universe("lighthouse", None)));
        assert!(rooms.enter(&universe("lighthouse", 7)));
        assert_eq!(rooms.room(), &floor(0.1));
        // A headset that tracks otherwise doesn't get it, but it is kept.
        let mut rooms = Rooms::from(floor(0.1));
        assert!(rooms.enter(&universe("playstation_vr2", 3)));
        assert!(!rooms.room().has_play_area());
        assert!(rooms.enter(&universe("lighthouse", 7)));
        assert_eq!(rooms.room(), &floor(0.1));
        // One that is changed while a headset is there belongs to that one.
        let mut rooms = Rooms::default();
        *rooms.room_mut(Some(&universe("oculus", 1))) = floor(0.2);
        assert!(!rooms.enter(&universe("oculus", 1)));
        assert_eq!(rooms.room(), &floor(0.2));
    }

    #[test]
    fn they_survive_being_written_and_broken_ones_are_told() {
        let mut rooms = Rooms::from(floor(0.1));
        rooms.enter(&universe("lighthouse", 0xAB));
        rooms.enter(&universe("oculus", 1));
        let text = serde_json::to_string(&rooms).unwrap();
        assert_eq!(serde_json::from_str::<Rooms>(&text).unwrap(), rooms, "{text}");
        assert!(text.contains("lighthouse:ab"));
        assert_eq!(rooms.check(), Ok(Vec::new()));
        rooms.others[0].room.play_area_size.x = f32::NAN;
        assert_eq!(rooms.check().unwrap().len(), 1);
        assert!(rooms.others.is_empty());
        rooms.room.floor_height = Some(f32::INFINITY);
        assert!(rooms.check().is_err());
        // Earlier versions wrote only the room.
        let old = serde_json::to_string(&floor(0.5)).unwrap();
        assert_eq!(serde_json::from_str::<Rooms>(&old).unwrap(), Rooms::from(floor(0.5)));
    }
}
