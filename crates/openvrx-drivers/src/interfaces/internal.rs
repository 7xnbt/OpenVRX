//! `IVRServerInternal_XXX`: an interface Valve keeps for its own drivers.
//!
//! No header describes it.  The `lighthouse` driver doesn't start without
//! it, though, and calls it without looking whether it got one.  What is
//! here comes from watching which of its functions that driver of
//! SteamVR 2.19.7 calls, and what it does with the answers.  Steam Link's
//! driver (`vrlink`) calls about twenty more; those of the capabilities
//! (50 to 52) follow what SteamVR's server does in them.
//!
//! The few that are understood give a true answer.  All others answer 0,
//! which is no object, no, and nothing at once, and are mentioned in the
//! log, so that a driver that needs more of them can be recognized.

use std::hint::black_box;
use std::sync::atomic::AtomicU64;
use std::sync::OnceLock;

use super::{serve, Call};
use crate::openvr::host_side::This;
use crate::sync::lock;
use crate::system;

/// How many functions SteamVR 2.19.7 has in it.
const SLOTS: usize = 81;

/// The interface's functions.  What most of their arguments are is unknown;
/// the caller cleans up after a call, so they don't have to be declared.  The
/// first three after the object come in registers and are passed on, for the
/// functions that are understood.
#[repr(C)]
pub(super) struct InternalVtable([unsafe extern "system" fn(This, usize, usize, usize) -> usize; SLOTS]);

macro_rules! table {
    ($($slot:literal)*) => {
        InternalVtable([$(slot::<$slot>),*])
    };
}

pub(super) static TABLE: InternalVtable = table![
    0 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18 19 20 21 22 23 24 25 26 27 28 29 30 31 32 33 34 35 36 37 38 39 40
    41 42 43 44 45 46 47 48 49 50 51 52 53 54 55 56 57 58 59 60 61 62 63 64 65 66 67 68 69 70 71 72 73 74 75 76 77 78 79 80
];

/// Returns the address of a structure.  The driver looks at a list in it,
/// whose beginning and end are at 0x20 and 0x28, and which may be empty.
const LIST: usize = 14;
/// Returns an object or null; the driver does without.
const OBJECT: usize = 31;
/// Returns nothing.  It gives the object back.
const NOTHING: usize = 32;
/// Returns the moment all times are counted from, as a value of the
/// performance counter.  Nobody has seen yet which clock a driver for Linux
/// takes it for; the monotonic one is the likely one.
const CLOCK_ZERO: usize = 34;
/// `(bit, set, default) -> bool`: whether a bit of a set of capabilities is
/// on; the default when nobody said anything about that set.
const CAPABILITY: usize = 50;
/// `(set, *mask) -> bool`: change one of the four sets that can be changed.
/// Says whether it was another one before.
const SET_CAPABILITIES: usize = 51;
/// `(*out, set) -> *out`: a set of capabilities.  It is returned the way a
/// structure is, by writing it where the caller says and answering with that
/// place, which the caller reads at once: 0 there would take it down.
///
/// On Linux a structure of 8 bytes comes back in a register, so there it is
/// `(set) -> mask`.  That follows from the rules for C++; no driver for Linux
/// has been seen calling it yet.
const CAPABILITIES: usize = 52;

unsafe extern "system" fn slot<const SLOT: usize>(this: This, first: usize, second: usize, third: usize) -> usize {
    // The number keeps the functions apart, as the name does elsewhere.
    serve(this, "IVRServerInternal_XXX", 0, |call| answer(call, black_box(SLOT), [first, second, third]))
}

fn answer(call: &Call, slot: usize, arguments: [usize; 3]) -> usize {
    /// The structure with an empty list.  The driver only reads it.  It has
    /// more room than that takes, and may be written to without harm.
    static EMPTY: [AtomicU64; 128] = [const { AtomicU64::new(0) }; 128];
    if matches!(slot, CAPABILITY | SET_CAPABILITIES | CAPABILITIES) {
        call.driver.first_call(&format!("{} function {slot}", call.function), || "capabilities, as SteamVR keeps them".into());
    }
    match slot {
        LIST => EMPTY.as_ptr() as usize,
        OBJECT | NOTHING => 0,
        CLOCK_ZERO => clock_zero(),
        CAPABILITY => {
            let masks = *lock(&call.shared.capabilities);
            let (bit, set, default) = (arguments[0] as u32, arguments[1] as u32 as i32, arguments[2] as u8);
            usize::from(capability(&masks, bit, set, default != 0))
        }
        SET_CAPABILITIES => {
            let (set, mask) = (arguments[0] as u32 as i32, arguments[1] as *const u64);
            let Some(place) = usize::try_from(set).ok().filter(|set| *set < 4).filter(|_| !mask.is_null()) else {
                call.complain(|| format!("it changes the set of capabilities {set}, which can't be changed"));
                return 0;
            };
            // SAFETY: the driver passes the mask it wants, or null.
            let mask = unsafe { mask.read_unaligned() };
            let mut masks = lock(&call.shared.capabilities);
            tracing::debug!(driver = call.driver.name(), set, mask = format_args!("{mask:#x}"), "a driver says what can be done");
            usize::from(std::mem::replace(&mut masks[place], mask) != mask)
        }
        CAPABILITIES => capabilities(call, arguments),
        _ => {
            let function = format!("{} function {slot}", call.function);
            call.driver.complain(&function, || "it's answered with 0, because nobody knows what it's for".into());
            0
        }
    }
}

#[cfg(windows)]
fn capabilities(call: &Call, arguments: [usize; 3]) -> usize {
    let (out, set) = (arguments[0] as *mut u64, arguments[1] as u32 as i32);
    if out.is_null() {
        call.complain(|| "it asks for capabilities without a place for them".into());
        return 0;
    }
    let masks = *lock(&call.shared.capabilities);
    // SAFETY: the caller's place for the answer.
    unsafe { out.write_unaligned(mask(&masks, set)) };
    out as usize
}

#[cfg(not(windows))]
fn capabilities(call: &Call, arguments: [usize; 3]) -> usize {
    mask(&lock(&call.shared.capabilities), arguments[0] as u32 as i32) as usize
}

/// One of the sets of capabilities.  Four are said by somebody; 4 to 6 are
/// what two of them have in common, as in SteamVR's server.
fn mask(masks: &[u64; 4], set: i32) -> u64 {
    match set {
        0..=3 => masks[set as usize],
        4 => masks[0] & masks[1],
        5 => masks[0] & masks[2],
        6 => masks[1] & masks[3],
        _ => 0,
    }
}

/// Whether a bit of a set is on.  A set that is empty hasn't been said yet:
/// then it's the caller's default.
fn capability(masks: &[u64; 4], bit: u32, set: i32, default: bool) -> bool {
    let mask = mask(masks, set);
    if mask == 0 {
        default
    } else {
        bit < 64 && mask & (1 << bit) != 0
    }
}

/// The clock drivers use, when somebody first asked: the performance counter
/// on Windows, the nanoseconds of the monotonic clock on Linux.
fn clock_zero() -> usize {
    static ZERO: OnceLock<i64> = OnceLock::new();
    *ZERO.get_or_init(system::clock_ticks) as usize
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capabilities_are_said_and_combined_as_in_steamvr() {
        let masks = [0b0110, 0b0011, 0b0100, 0];
        assert_eq!((mask(&masks, 4), mask(&masks, 5), mask(&masks, 6)), (0b0010, 0b0100, 0));
        assert_eq!((mask(&masks, -1), mask(&masks, 7)), (0, 0));
        assert!(capability(&masks, 1, 0, false) && !capability(&masks, 0, 0, true));
        assert!(capability(&masks, 5, 3, true) && !capability(&masks, 5, 3, false), "nothing said yet");
        assert!(!capability(&masks, 64, 0, true));
    }

    #[test]
    fn the_clock_has_one_beginning() {
        let zero = clock_zero();
        assert!(zero > 0);
        assert_eq!(clock_zero(), zero);
        assert_eq!(size_of::<InternalVtable>(), SLOTS * 8);
    }
}
