//! The system's side on Linux: processes through `/proc`, threads through
//! their niceness.

use std::io;
use std::sync::OnceLock;

/// The program that is SteamVR's server.
pub(crate) const STEAMVR_SERVER: &str = "vrserver";
/// The Steam client's program.
pub(crate) const STEAM_CLIENT: &str = "steam";

/// How much of a program's name Linux keeps for a process.
const NAME_KEPT: usize = 15;
/// How nice the drivers' thread and those somebody waits for are.  Below 0
/// it needs a right that not every user has.
const FIRST: i32 = -5;
/// The same for threads nobody waits for.
const LAST: i32 = 19;
/// Where the time a process started is in its `stat`, counted from the entry
/// after its name.
const STARTED: usize = 19;

/// What `/proc` says about a process: its name, and what comes after it.
struct Stat {
    name: Vec<u8>,
    /// The first entry is the state, a letter.
    rest: Vec<String>,
}

impl Stat {
    /// `None` when there is no such process, or it has ended and only waits
    /// for its parent to notice.
    fn of(id: u32) -> Option<Self> {
        let text = std::fs::read(format!("/proc/{id}/stat")).ok()?;
        // The name is in brackets and may have some itself.
        let start = text.iter().position(|byte| *byte == b'(')?;
        let end = text.iter().rposition(|byte| *byte == b')')?;
        let name = text.get(start + 1..end)?.to_vec();
        let rest: Vec<String> = String::from_utf8_lossy(&text[end + 1..]).split_whitespace().map(str::to_owned).collect();
        let over = matches!(rest.first()?.as_str(), "Z" | "X" | "x");
        (!over).then_some(Self { name, rest })
    }
}

/// Whether a program with this file name is running, whoever started it.
pub(crate) fn program_runs(name: &str) -> io::Result<bool> {
    let name = &name.as_bytes()[..name.len().min(NAME_KEPT)];
    for entry in std::fs::read_dir("/proc")? {
        let id = entry?.file_name().to_str().and_then(|name| name.parse().ok());
        if id.and_then(Stat::of).is_some_and(|process| process.name == name) {
            return Ok(true);
        }
    }
    Ok(false)
}

/// When the process with this id was started.  Together with its id that is
/// unique; ids alone are used again.  `None` if there is no such process.
///
/// Linux counts from the start of the PC, so a number for that is part of
/// it: notes about processes outlive the PC being turned off.
pub(crate) fn process_start(id: u32) -> Option<u64> {
    let ticks: u64 = Stat::of(id)?.rest.get(STARTED)?.parse().ok()?;
    Some((this_boot() << 40) | (ticks & ((1 << 40) - 1)))
}

/// A number of 24 bits that is another one each time the PC starts.
fn this_boot() -> u64 {
    static NUMBER: OnceLock<u64> = OnceLock::new();
    *NUMBER.get_or_init(|| {
        let id = std::fs::read_to_string("/proc/sys/kernel/random/boot_id").unwrap_or_default();
        id.get(..6).and_then(|digits| u64::from_str_radix(digits, 16).ok()).unwrap_or(0)
    })
}

/// Nanoseconds of the monotonic clock, by which programs on Linux tell how
/// much time has passed.
pub(crate) fn clock_ticks() -> i64 {
    let mut now = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    // SAFETY: it's a place for the value.  The call can't fail for a clock
    // that every Linux has.
    unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut now) };
    now.tv_sec * 1_000_000_000 + now.tv_nsec
}

/// A value of [`clock_ticks`] in nanoseconds of the clock all of OpenVRX's
/// processes share, which is the same one.
pub(crate) fn ticks_to_ns(ticks: i64) -> u64 {
    u64::try_from(ticks).unwrap_or(0)
}

/// Linux wakes a sleeping thread within a tenth of a millisecond of the time
/// it asked for, so there is nothing to ask for here as there is on Windows.
pub(crate) struct FineTimer;

impl FineTimer {
    pub fn start() -> Self {
        Self
    }
}

/// Make the calling thread this nice to others.  Returns whether it is.
fn be_nice(niceness: i32) -> bool {
    // SAFETY: a plain call.  On Linux the niceness belongs to a thread, and
    // `0` is the calling one.
    unsafe { libc::setpriority(libc::PRIO_PROCESS, 0, niceness) == 0 }
}

/// Let the calling thread go before those of games: for short work somebody
/// waits for, such as turning a camera picture into colours.  Without the
/// right to do so it keeps its priority, which only matters on a very busy
/// processor.
pub(crate) fn come_first() {
    be_nice(FIRST);
}

/// Let the calling thread go after all others: for work nobody waits for.
pub(crate) fn go_last() {
    be_nice(LAST);
}

/// The state of a thread on which SteamVR's drivers feel at home.  It ends
/// when this is dropped, on the same thread.
pub(crate) struct DriversThreadSetup;

impl DriversThreadSetup {
    /// Prepare the calling thread.
    pub fn enter() -> Self {
        if !be_nice(FIRST) {
            let error = io::Error::last_os_error();
            tracing::info!(%error, "the drivers' thread gets no higher priority; poses may come late while the processor is very busy");
        }
        Self
    }
}

impl Drop for DriversThreadSetup {
    fn drop(&mut self) {
        be_nice(0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn this_program_runs_and_a_made_up_one_does_not() {
        let this = std::env::current_exe().unwrap();
        assert!(program_runs(&this.file_name().unwrap().to_string_lossy()).unwrap());
        assert!(!program_runs("no-such-program").unwrap());
    }

    #[test]
    fn a_process_has_one_start_time() {
        let this = process_start(std::process::id()).unwrap();
        assert_eq!(process_start(std::process::id()), Some(this));
        assert_ne!(this & ((1 << 40) - 1), 0);
        let mut other = std::process::Command::new("sleep").arg("60").spawn().unwrap();
        assert!(process_start(other.id()).is_some_and(|start| start >= this));
        other.kill().unwrap();
        // Nobody has asked for its end yet, so it still has its number.
        std::thread::sleep(std::time::Duration::from_millis(100));
        assert_eq!(process_start(other.id()), None);
        other.wait().unwrap();
        assert_eq!(process_start(other.id()), None);
    }

    #[test]
    fn the_clock_runs() {
        let before = clock_ticks();
        std::thread::sleep(std::time::Duration::from_millis(2));
        assert!((2_000_000..2_000_000_000).contains(&(clock_ticks() - before)));
        assert!(openvrx_core::time::shared_now_ns() >= ticks_to_ns(before));
    }
}
