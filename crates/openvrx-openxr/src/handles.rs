//! Handles that can't crash anybody.
//!
//! A handle is a number a program passes back to us.  Programs pass ones of
//! objects they destroyed, of another type, or numbers they made up, so a
//! handle is looked up in a table and never used as a pointer:
//!
//! ```text
//! bits 56..64  which table (the type of the object)
//! bits 24..56  how often the place in the table was used before
//! bits  0..24  place in the table, from 1
//! ```
//!
//! Objects are reference counted.  Destroying one while another thread still
//! works with it only takes it out of the table.

use std::sync::{Arc, RwLock, RwLockReadGuard, RwLockWriteGuard};

use crate::error::{Failure, Outcome};
use crate::sys::XrResult;

const PLACE_BITS: u32 = 24;
const MAX_PLACES: usize = (1 << PLACE_BITS) - 1;

struct Place<T> {
    uses: u32,
    object: Option<Arc<T>>,
}

struct Places<T> {
    all: Vec<Place<T>>,
    free: Vec<usize>,
}

/// All objects of one type.
pub struct Table<T> {
    tag: u8,
    what: &'static str,
    places: RwLock<Places<T>>,
}

impl<T> Table<T> {
    /// An empty table.  `tag` must be another one for every table and not 0.
    pub const fn new(tag: u8, what: &'static str) -> Self {
        Self { tag, what, places: RwLock::new(Places { all: Vec::new(), free: Vec::new() }) }
    }

    fn read(&self) -> RwLockReadGuard<'_, Places<T>> {
        self.places.read().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn write(&self) -> RwLockWriteGuard<'_, Places<T>> {
        self.places.write().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn handle(&self, index: usize, uses: u32) -> u64 {
        u64::from(self.tag) << 56 | u64::from(uses) << PLACE_BITS | (index as u64 + 1)
    }

    /// Place and number of uses, if the handle belongs to this table.
    fn decode(&self, handle: u64) -> Option<(usize, u32)> {
        let place = (handle & MAX_PLACES as u64) as usize;
        (handle >> 56 == u64::from(self.tag) && place > 0).then(|| (place - 1, (handle >> PLACE_BITS) as u32))
    }

    fn unknown(&self, handle: u64) -> Failure {
        let why = match (handle, self.decode(handle)) {
            (0, _) => format!("XR_NULL_HANDLE is not {}", self.what),
            (_, None) => format!("{handle:#x} is not {}", self.what),
            (_, Some(_)) => format!("{handle:#x} is {} that was destroyed", self.what),
        };
        Failure::new(XrResult::ERROR_HANDLE_INVALID, why)
    }

    /// Add an object that is told its own handle.  `make` must not use this
    /// table.
    pub fn insert_with(&self, make: impl FnOnce(u64) -> T) -> Outcome<(u64, Arc<T>)> {
        let mut places = self.write();
        let index = match places.free.pop() {
            Some(index) => index,
            None if places.all.len() >= MAX_PLACES => {
                return Err(Failure::new(XrResult::ERROR_LIMIT_REACHED, format!("there are too many of: {}", self.what)));
            }
            None => {
                places.all.push(Place { uses: 0, object: None });
                places.all.len() - 1
            }
        };
        let handle = self.handle(index, places.all[index].uses);
        let object = Arc::new(make(handle));
        places.all[index].object = Some(object.clone());
        Ok((handle, object))
    }

    /// Add an object.
    pub fn insert(&self, object: T) -> Outcome<u64> {
        self.insert_with(|_| object).map(|(handle, _)| handle)
    }

    /// The object behind a handle.
    pub fn get(&self, handle: u64) -> Outcome<Arc<T>> {
        let found = self.decode(handle).and_then(|(index, uses)| {
            let places = self.read();
            places.all.get(index).filter(|place| place.uses == uses).and_then(|place| place.object.clone())
        });
        found.ok_or_else(|| self.unknown(handle))
    }

    /// Take an object out of the table.
    pub fn remove(&self, handle: u64) -> Outcome<Arc<T>> {
        let taken = self.decode(handle).and_then(|(index, uses)| {
            let mut places = self.write();
            let object = places.all.get_mut(index).filter(|place| place.uses == uses).and_then(Place::take)?;
            places.free.push(index);
            Some(object)
        });
        taken.ok_or_else(|| self.unknown(handle))
    }

    /// Take out all objects `which` picks.  They are returned so that they
    /// are dropped when the table isn't locked any more.
    pub fn remove_where(&self, which: impl Fn(&T) -> bool) -> Vec<Arc<T>> {
        let mut places = self.write();
        let Places { all, free } = &mut *places;
        let mut removed = Vec::new();
        for (index, place) in all.iter_mut().enumerate() {
            if place.object.as_deref().is_some_and(&which) {
                removed.extend(place.take());
                free.push(index);
            }
        }
        removed
    }

    /// All objects.
    pub fn all(&self) -> Vec<Arc<T>> {
        self.read().all.iter().filter_map(|place| place.object.clone()).collect()
    }
}

impl<T> Place<T> {
    fn take(&mut self) -> Option<Arc<T>> {
        let object = self.object.take()?;
        self.uses = self.uses.wrapping_add(1);
        Some(object)
    }
}

/// The tables and the handles that belong to them.
macro_rules! tables {
    ($($table:ident: $handle:ident => $object:ty, $tag:literal, $what:literal;)*) => {$(
        #[doc = concat!("The place of ", $what, ".")]
        pub static $table: Table<$object> = Table::new($tag, $what);

        impl crate::sys::$handle {
            /// The object behind the handle.
            pub(crate) fn get(self) -> Outcome<Arc<$object>> {
                $table.get(self.0)
            }
        }
    )*};
}

tables! {
    INSTANCES: XrInstance => crate::instance::Instance, 1, "an instance";
    SESSIONS: XrSession => crate::session::Session, 2, "a session";
    SPACES: XrSpace => crate::space::Space, 3, "a space";
    SWAPCHAINS: XrSwapchain => crate::swapchain::Swapchain, 4, "a swapchain";
    ACTION_SETS: XrActionSet => crate::input::ActionSet, 5, "an action set";
    ACTIONS: XrAction => crate::input::Action, 6, "an action";
    HAND_TRACKERS: XrHandTrackerEXT => crate::hands::HandTracker, 8, "a hand tracker";
}

/// The place of a messenger.  Programs never do anything with one but
/// destroy it.
pub static MESSENGERS: Table<crate::debug::Messenger> = Table::new(7, "a messenger");

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_handle_of_a_living_object_is_accepted() {
        let table: Table<&str> = Table::new(9, "a thing");
        let first = table.insert("first").unwrap();
        let second = table.insert("second").unwrap();
        assert_eq!((*table.get(first).unwrap(), *table.get(second).unwrap()), ("first", "second"));
        assert_eq!(*table.remove(first).unwrap(), "first");
        for wrong in [first, 0, 1, u64::MAX, second + 1, second ^ (1 << 56), second ^ (1 << 30)] {
            assert_eq!(table.get(wrong).unwrap_err().code, XrResult::ERROR_HANDLE_INVALID, "{wrong:#x}");
            assert!(table.remove(wrong).is_err(), "{wrong:#x}");
        }
        assert_eq!(*table.get(second).unwrap(), "second");
    }

    #[test]
    fn a_reused_place_has_a_new_handle() {
        let table: Table<u32> = Table::new(9, "a thing");
        let old = table.insert(1).unwrap();
        table.remove(old).unwrap();
        let new = table.insert(2).unwrap();
        assert_ne!(old, new);
        assert_eq!(old & MAX_PLACES as u64, new & MAX_PLACES as u64, "the place is used again");
        assert!(table.get(old).is_err());
        assert!(table.get(old).unwrap_err().text.contains("destroyed"));
        assert_eq!(*table.get(new).unwrap(), 2);
    }

    #[test]
    fn an_object_in_use_outlives_its_handle() {
        let table: Table<String> = Table::new(9, "a thing");
        let (handle, _) = table.insert_with(|handle| format!("{handle:#x}")).unwrap();
        let used = table.get(handle).unwrap();
        drop(table.remove(handle).unwrap());
        assert_eq!(*used, format!("{handle:#x}"));
    }

    #[test]
    fn children_go_together() {
        let table: Table<(u32, u32)> = Table::new(9, "a thing");
        let handles: Vec<u64> = (0..10).map(|i| table.insert((i % 2, i)).unwrap()).collect();
        let removed = table.remove_where(|thing| thing.0 == 1);
        assert_eq!(removed.iter().map(|t| t.1).collect::<Vec<_>>(), [1, 3, 5, 7, 9]);
        assert_eq!(table.all().len(), 5);
        assert!(table.get(handles[1]).is_err() && table.get(handles[2]).is_ok());
    }
}
