//! Keeping SteamVR from starting while OpenVRX is in use: while the app is open,
//! or a game, or an overlay that the user opened, uses the runtime.
//!
//! Windows starts a program by opening its file, and refuses to when somebody
//! else has the file open without sharing it.  [`StartGuard`] opens the
//! programs that SteamVR starts with in that way.  No file is changed, and
//! Windows closes them with the process, however that one ends.  Only one
//! process can have a file like that: of the app and the runtime, one has it
//! and the other tries again at every look, so it takes over when the first
//! one ends.
//!
//! What still works meanwhile: asking whether the files are there, SteamVR's
//! libraries, drivers and other files, and a SteamVR that runs already.
//! What doesn't: Steam can't replace the files, so an update of SteamVR waits.
//!
//! [`Gate`] decides when to hold them, and closes a SteamVR that got through
//! in a moment in which nobody did.  On Linux that is all there is: nothing
//! can be held, so SteamVR starts, and is closed at the next look.

#[cfg(any(target_os = "linux", target_os = "macos"))]
mod linux;
#[cfg(windows)]
mod windows;

use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

#[cfg(any(target_os = "linux", target_os = "macos"))]
pub use linux::StartGuard;
#[cfg(windows)]
pub use windows::StartGuard;

use crate::lock::lock;
use crate::place::{closing_lock_name, same_folder, steamvr_folders, SteamVrFolders};
use crate::steamvr::{self, Closed, SteamVrProcess};

/// The programs in SteamVR's `bin\win64` that it starts with: `vrstartup.exe`
/// for Steam and shortcuts, `vrmonitor.exe` for links, `vrserver.exe` for
/// programs that use OpenVR, `vrcompositor.exe` for vrserver.
#[cfg(windows)]
pub const START_PROGRAMS: [&str; 4] = ["vrstartup.exe", "vrmonitor.exe", "vrserver.exe", "vrcompositor.exe"];
/// The programs in SteamVR's `bin/linux64` that it starts with.  macOS has no
/// SteamVR.
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub const START_PROGRAMS: [&str; 4] = ["vrstartup", "vrmonitor", "vrserver", "vrcompositor"];

/// How long a SteamVR that got through may take to close by itself.
const GRACE: Duration = Duration::from_secs(3);
/// How often it is looked up where SteamVR is installed.
const LOOK_UP: Duration = Duration::from_secs(30);

/// What a look at SteamVR came to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Look {
    /// Nothing had to be done.  A SteamVR that runs was there before OpenVRX
    /// or is allowed to run.
    Nothing,
    /// SteamVR had started although it shouldn't have, and was closed.
    Closed(Closed),
    /// The same, and another part of OpenVRX is closing it right now.
    OtherCloses,
}

/// Keeps SteamVR closed while OpenVRX is in use, except one that ran before.
pub(crate) struct Gate {
    guard: StartGuard,
    folders: SteamVrFolders,
    looked_up: Option<Instant>,
    /// SteamVR didn't run at the last look and wasn't allowed to start.
    shut: bool,
    /// Closes the SteamVR in a folder; tests have their own.
    pub(crate) close_in: fn(&Path, Duration) -> io::Result<Closed>,
}

impl Default for Gate {
    fn default() -> Self {
        Self {
            guard: StartGuard::default(),
            folders: SteamVrFolders::default(),
            looked_up: None,
            shut: false,
            close_in: steamvr::close_in,
        }
    }
}

impl Gate {
    /// One that knows only the SteamVR in `install`.
    #[cfg(test)]
    pub(crate) fn of_test(install: PathBuf) -> Self {
        Self { folders: SteamVrFolders { installs: vec![install], only_these: true }, looked_up: Some(Instant::now()), ..Self::default() }
    }

    /// Look at SteamVR's `processes`, as they are now.  `keep`: SteamVR is to
    /// stay closed, because the user wants that and OpenVRX is in use.
    ///
    /// Fails when SteamVR's processes couldn't be listed while it was being
    /// closed.  Then nothing is let go, and the next look tries again.
    pub(crate) fn look(&mut self, keep: bool, processes: &[SteamVrProcess]) -> io::Result<Look> {
        if !keep {
            self.open();
            return Ok(Look::Nothing);
        }
        if self.looked_up.is_none_or(|then| then.elapsed() >= LOOK_UP) {
            self.looked_up = Some(Instant::now());
            self.folders = steamvr_folders();
        }
        if !steamvr::runs(processes) {
            self.guard.hold(&self.folders.installs);
            self.shut = true;
            return Ok(Look::Nothing);
        }
        let mut running: Vec<PathBuf> = processes.iter().filter_map(|p| steamvr::install_of(&p.program)).collect();
        running.sort();
        running.dedup_by(|a, b| same_folder(a, b));
        running.retain(|folder| !self.folders.only_these || self.folders.installs.iter().any(|known| same_folder(known, folder)));
        if !self.shut || running.is_empty() {
            // It ran before OpenVRX, or before the user wanted this: the
            // user is asked about it.  Its own parts must be able to start.
            self.open();
            return Ok(Look::Nothing);
        }
        self.close(&running)
    }

    /// Close a SteamVR that shouldn't have started.
    fn close(&mut self, running: &[PathBuf]) -> io::Result<Look> {
        // The app and the runtime notice it at the same time.
        let _closing = match lock(&closing_lock_name(), Duration::ZERO) {
            Ok(locked) => locked,
            Err(error) => {
                tracing::debug!(%error, "SteamVR isn't closed from here");
                return Ok(Look::OtherCloses);
            }
        };
        // First, or its parts start each other again.
        self.guard.hold(running);
        let mut all = Closed::default();
        for install in running {
            tracing::warn!(install = %install.display(), "SteamVR has started while OpenVRX is in use; it is closed again");
            let closed = (self.close_in)(install, GRACE)
                .inspect_err(|error| tracing::warn!(%error, "SteamVR's processes can't be listed; closing it is tried again"))?;
            all.ended.extend(closed.ended);
            all.forced.extend(closed.forced);
            all.failed.extend(closed.failed);
        }
        if !all.failed.is_empty() {
            // It stays, so it is treated like one that ran before.
            self.open();
        }
        Ok(Look::Closed(all))
    }

    fn open(&mut self) {
        self.guard.release();
        self.shut = false;
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    fn install(name: &str, programs: &[&str]) -> PathBuf {
        let folder = std::env::temp_dir().join(format!("openvrx-compat-guard-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(folder.join(r"bin\win64")).unwrap();
        for program in programs {
            std::fs::write(folder.join(r"bin\win64").join(program), b"a program").unwrap();
        }
        folder
    }

    #[test]
    fn two_guards_take_turns_and_nothing_else_is_in_the_way() {
        let steamvr = install("turns", &["vrserver.exe", "vrstartup.exe", "vrserver_other.exe"]);
        let server = steamvr.join(r"bin\win64\vrserver.exe");
        let installs = [steamvr.clone()];
        let (mut first, mut second) = (StartGuard::default(), StartGuard::default());
        assert!(first.hold(&installs));
        assert!(first.hold(&installs), "holding on is fine");
        assert_eq!(first.held().count(), 2, "only what is there, and only start programs");
        assert!(!second.hold(&installs));
        assert_eq!(second.held().count(), 0);
        assert!(std::fs::read(&server).is_err(), "nobody can open it");
        assert!(server.is_file() && std::fs::metadata(&server).unwrap().len() == 9, "but everybody can ask about it");
        assert_eq!(steamvr::install_of(&server), Some(steamvr.clone()));
        assert!(std::fs::read(steamvr.join(r"bin\win64\vrserver_other.exe")).is_ok());

        first.release();
        assert!(second.hold(&installs));
        assert!(!first.hold(&installs));
        drop(second);
        assert_eq!(std::fs::read(&server).unwrap(), b"a program", "nothing has changed in it");
        std::fs::remove_dir_all(&steamvr).unwrap();
    }

    #[test]
    fn a_steamvr_that_ran_before_is_left_alone() {
        let steamvr = install("before", &["vrserver.exe"]);
        let server = steamvr.join(r"bin\win64\vrserver.exe");
        let mut gate = Gate::of_test(steamvr.clone());
        // No process with this number has anything to do with SteamVR.
        let running = [SteamVrProcess { pid: 0, name: "vrserver.exe".into(), program: server.clone() }];
        assert_eq!(gate.look(true, &running).unwrap(), Look::Nothing);
        assert!(std::fs::read(&server).is_ok(), "its parts can still start each other");
        assert_eq!(gate.look(true, &[]).unwrap(), Look::Nothing);
        assert!(std::fs::read(&server).is_err(), "once it has ended it can't come back");
        assert_eq!(gate.look(false, &[]).unwrap(), Look::Nothing);
        assert!(std::fs::read(&server).is_ok(), "the user has turned it off");
        assert_eq!(gate.look(false, &running).unwrap(), Look::Nothing);
        assert_eq!(gate.look(true, &running).unwrap(), Look::Nothing, "it was allowed to start");
        drop(gate);
        std::fs::remove_dir_all(&steamvr).unwrap();
    }

    #[test]
    fn a_test_never_reaches_beyond_its_own_steamvr() {
        let ours = install("ours", &["vrserver.exe"]);
        let other = install("other", &["vrserver.exe"]);
        let mut gate = Gate::of_test(ours.clone());
        assert_eq!(gate.look(true, &[]).unwrap(), Look::Nothing);
        let running = [SteamVrProcess { pid: 0, name: "vrserver.exe".into(), program: other.join(r"bin\win64\vrserver.exe") }];
        assert_eq!(gate.look(true, &running).unwrap(), Look::Nothing);
        drop(gate);
        std::fs::remove_dir_all(&ours).unwrap();
        std::fs::remove_dir_all(&other).unwrap();
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests_linux {
    use super::*;
    use crate::place::server_in;

    fn install(name: &str) -> PathBuf {
        let folder = std::env::temp_dir().join(format!("openvrx-compat-guard-{name}-{}", std::process::id()));
        std::fs::create_dir_all(server_in(&folder).parent().unwrap()).unwrap();
        std::fs::write(server_in(&folder), b"a program").unwrap();
        folder
    }

    #[test]
    fn nothing_is_held_and_nobody_is_told_otherwise() {
        let steamvr = install("none");
        let mut guard = StartGuard::default();
        assert!(!guard.hold(std::slice::from_ref(&steamvr)));
        assert_eq!(guard.held().count(), 0);
        assert!(guard.hold(&[]), "without a SteamVR there is nothing to hold");
        guard.release();
        std::fs::remove_dir_all(&steamvr).unwrap();
    }

    #[test]
    fn only_a_steamvr_that_started_while_it_shouldnt_is_closed() {
        let steamvr = install("gate");
        let running = [SteamVrProcess { pid: 0, name: "vrserver".into(), program: server_in(&steamvr) }];
        let mut gate = Gate::of_test(steamvr.clone());
        gate.close_in = |_, _| Ok(Closed::default());
        assert_eq!(gate.look(true, &running).unwrap(), Look::Nothing, "it ran before");
        assert_eq!(gate.look(true, &[]).unwrap(), Look::Nothing);
        assert!(matches!(gate.look(true, &running).unwrap(), Look::Closed(_)));
        assert_eq!(gate.look(false, &running).unwrap(), Look::Nothing, "the user has turned it off");
        assert_eq!(gate.look(true, &running).unwrap(), Look::Nothing, "it was allowed to start");
        std::fs::remove_dir_all(&steamvr).unwrap();
    }
}
