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

    /// The same, to change it.  `here` is the tracking space of the headset
    /// that is there, even if it isn't sure yet: a room that had none is
    /// measured in this one.
    pub fn room_mut(&mut self, here: Option<&Universe>) -> &mut RoomSetup {
        if self.universe.is_none() {
            self.universe = here.map(Universe::key);
        }
        &mut self.room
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
        let fits = match current {
            Some(current) => system_of(current) == here.system && (here.id.is_none() || !current.contains(':')),
            None => !self.room.has_play_area() || here.system == FIRST_SYSTEM,
        };
        let known = |others: &[Other]| {
            let same = others.iter().position(|o| o.universe == key);
            // While the number isn't known, the one that was used last; and
            // one that was made before its number was known.
            same.or_else(|| others.iter().position(|o| system_of(&o.universe) == here.system && (here.id.is_none() || !o.universe.contains(':'))))
        };
        if fits && (here.id.is_none() || !self.others.iter().any(|o| o.universe == key)) {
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
        let universe = self.universe.replace(next.universe).unwrap_or_else(|| FIRST_SYSTEM.to_owned());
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
