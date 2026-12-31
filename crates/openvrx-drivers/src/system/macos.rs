//! The system's side on macOS, where no driver runs: only what the rest of the
//! crate asks for all the same.

use std::io;

use openvrx_core::processes::{ids, program_of, Process};

/// The program that is SteamVR's server.
pub(crate) const STEAMVR_SERVER: &str = "vrserver";
/// The Steam client's program.
pub(crate) const STEAM_CLIENT: &str = "steam_osx";

/// Whether a program with this file name is running.
pub(crate) fn program_runs(name: &str) -> io::Result<bool> {
    let ids = ids().ok_or_else(|| io::Error::other("macOS listed no process at all"))?;
    Ok(ids.into_iter().filter_map(program_of).any(|program| program.file_name().is_some_and(|file| file == name)))
}

/// When the process with this id was started.  Together with its id that is
/// unique; ids alone are used again.  `None` if there is no such process.
pub(crate) fn process_start(id: u32) -> Option<u64> {
    Process::open(id).map(|process| process.started())
}

/// Nanoseconds of the clock that all of OpenVRX's processes share.
pub(crate) fn clock_ticks() -> i64 {
    i64::try_from(openvrx_core::time::shared_now_ns()).unwrap_or(i64::MAX)
}

/// A value of [`clock_ticks`] in nanoseconds of the same clock.
pub(crate) fn ticks_to_ns(ticks: i64) -> u64 {
    u64::try_from(ticks).unwrap_or(0)
}

/// Nothing is asked for: no driver's thread sleeps here.
pub(crate) struct FineTimer;

impl FineTimer {
    pub fn start() -> Self {
        Self
    }
}

/// Nothing to do: only cameras of headsets need it.
pub(crate) fn come_first() {}

/// Nothing to do, as for [`come_first`].
pub(crate) fn go_last() {}

/// The state of a thread on which SteamVR's drivers feel at home: nothing, as
/// none runs here.
pub(crate) struct DriversThreadSetup;

impl DriversThreadSetup {
    /// Prepare the calling thread.
    pub fn enter() -> Self {
        Self
    }
}
