//! Programs that expect SteamVR, running with OpenVRX.
//!
//! What such programs look at: Valve's `openvr_api.dll` in each
//! program uses the first OpenVR runtime in `openvrpaths.vrpath` and loads
//! its `bin\vrclient_x64.dll`; that library starts the runtime when it
//! doesn't run.  Steam doesn't start SteamVR for a game; the game's library
//! does.  So:
//!
//! * [`Takeover`] makes OpenVRX that first runtime while the app or the
//!   runtime runs, and puts back what was there when the last of them ends,
//!   also after a crash ([`repair`]).  SteamVR goes in front of it whenever
//!   SteamVR starts; that is noticed, and OpenVRX goes in front again once
//!   SteamVR has ended.
//! * OpenVRX's library starts the runtime for programs (openvrx-openvr,
//!   `start.rs`); [`CompatWatcher`] leaves the file that allows or forbids
//!   that, as the user set it.
//! * [`steamvr`] tells whether SteamVR runs and closes it when the user asks.
//! * [`StartGuard`] keeps SteamVR from starting while the app is open, or a
//!   game, or an overlay that the user opened, uses the runtime.  Apart from
//!   programs that use SteamVR's library, Steam itself starts it: it listens
//!   for controllers that are turned on ("watchdog_controller" in SteamVR's
//!   logs), which also happens when a game uses OpenVRX.  A runtime that
//!   nobody uses makes way for a SteamVR that starts
//!   ([`CompatEvent::SteamVrInstead`]).  Linux has no way to refuse a start:
//!   there SteamVR starts and is closed again.
//! * [`openxr`] makes OpenVRX the OpenXR runtime, which needs administrator
//!   rights on Windows and therefore a button.
//!
//! Nothing here pretends to be SteamVR by name: none of the games that were
//! looked at checks for SteamVR's process or window names, only some VR tools
//! do.
//!
//! The file of OpenVR runtimes comes from [`openvrx_apps::openvr_path_file`],
//! which honours `VR_PATHREG_OVERRIDE` like the programs do, and OpenVRX's
//! own folder from `OPENVRX_HOME`; a runtime for tests (`OPENVRX_INSTANCE`)
//! only touches a file named by `VR_PATHREG_OVERRIDE` ([`may_register`]).

#![cfg(any(windows, target_os = "linux", target_os = "macos"))]

mod guard;
mod holders;
mod lock;
pub mod openxr;
mod place;
pub mod process;
pub mod steamvr;
mod takeover;
mod watcher;

pub use guard::{StartGuard, START_PROGRAMS};
pub use holders::{Holder, Role};
pub use place::{data_folder, may_register, openxr_data_folder, runtime_files, same_folder};
pub use takeover::{registration, repair, Registration, Takeover, TakeoverState};
pub use watcher::{CompatEvent, CompatWatcher, PACE, REFUSED};

/// The word that makes `openvrx.exe` run [`command`].
pub const MODE: &str = "compat";

/// `openvrx compat ...`: what OpenVRX runs with administrator rights on
/// Windows.
/// Returns the exit code.
pub fn command(arguments: &[String]) -> i32 {
    use openvrx_core::logging;
    // It runs without a window, so the reason for a failure has to be in a file.
    if let Err(error) = logging::init_tracing_with_file("info", &logging::log_dir().join("compat.log")) {
        logging::init_tracing("info");
        tracing::warn!(%error, "the log file can't be opened");
    }
    openxr::command(arguments)
}
