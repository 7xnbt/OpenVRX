//! SteamVR's processes: whether SteamVR runs, and closing it when the user
//! asks for that.
//!
//! The names are those of the programs in SteamVR's `bin\win64` and
//! `bin\vrwebhelper\win64` folders (SteamVR 2.19.7 on the PC this was written
//! on).  A process counts as SteamVR's when it has one of these names and its
//! program lies in a folder that has `bin\win64\vrserver.exe`, so that other
//! programs with the same name are left alone.  On Linux the names are the
//! same without `.exe`, and the folder is `bin/linux64`.

use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::place::server_in;
use crate::process::{self, Process};

/// Programs of SteamVR that run while it runs.
#[cfg(windows)]
pub const PROGRAMS: [&str; 9] = [
    "vrserver.exe",
    "vrmonitor.exe",
    "vrcompositor.exe",
    "vrdashboard.exe",
    "vrstartup.exe",
    "vrwebhelper.exe",
    "vrprismhost.exe",
    "vrserverhelper.exe",
    "vrservice.exe",
];
/// Programs of SteamVR that run while it runs.
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub const PROGRAMS: [&str; 9] = [
    "vrserver",
    "vrmonitor",
    "vrcompositor",
    "vrdashboard",
    "vrstartup",
    "vrwebhelper",
    "vrprismhost",
    "vrserverhelper",
    "vrservice",
];

/// The ones whose presence means that SteamVR runs; the others are helpers
/// that may outlive it for a moment.
#[cfg(windows)]
const CORE: [&str; 4] = ["vrserver.exe", "vrmonitor.exe", "vrcompositor.exe", "vrstartup.exe"];
/// The ones whose presence means that SteamVR runs; the others are helpers
/// that may outlive it for a moment.
#[cfg(any(target_os = "linux", target_os = "macos"))]
const CORE: [&str; 4] = ["vrserver", "vrmonitor", "vrcompositor", "vrstartup"];

/// The program whose window is SteamVR's; closing it ends SteamVR.
#[cfg(windows)]
const MONITOR: &str = "vrmonitor.exe";
/// The program whose window is SteamVR's; closing it ends SteamVR.
#[cfg(any(target_os = "linux", target_os = "macos"))]
const MONITOR: &str = "vrmonitor";

/// A process of SteamVR.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SteamVrProcess {
    /// Its number.
    pub pid: u32,
    /// Its program's file name.
    pub name: String,
    /// Its program.
    pub program: PathBuf,
}

/// SteamVR's processes that run now.
pub fn processes() -> io::Result<Vec<SteamVrProcess>> {
    let mut found = Vec::new();
    for listed in process::list()? {
        let Some(name) = PROGRAMS.iter().find(|name| name.eq_ignore_ascii_case(&listed.name)) else { continue };
        // One that has just ended can still be listed.
        let running = Process::open(listed.pid, false).filter(Process::is_running);
        let Some(program) = running.and_then(|process| process.program()) else { continue };
        if install_of(&program).is_some() {
            found.push(SteamVrProcess { pid: listed.pid, name: (*name).to_owned(), program });
        }
    }
    Ok(found)
}

/// Whether SteamVR runs, judged from `processes`.
pub fn runs(processes: &[SteamVrProcess]) -> bool {
    processes.iter().any(|process| CORE.iter().any(|name| name.eq_ignore_ascii_case(&process.name)))
}

/// SteamVR's folder for a program of it: the closest folder above it that has
/// `bin\win64\vrserver.exe`.
pub fn install_of(program: &Path) -> Option<PathBuf> {
    program.ancestors().skip(1).take(5).find(|folder| server_in(folder).is_file()).map(Path::to_owned)
}

/// How closing went.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Closed {
    /// Processes that ended after SteamVR's window was asked to close.
    pub ended: Vec<SteamVrProcess>,
    /// Processes that had to be ended by force.
    pub forced: Vec<SteamVrProcess>,
    /// Processes that still run, with the reason.
    pub failed: Vec<(SteamVrProcess, String)>,
}

/// Close SteamVR: ask its window to close as the close button does (on Linux
/// its program is asked to end), give it `grace` to end, then end what is
/// left by force.  Only on the user's
/// request.
pub fn close(grace: Duration) -> io::Result<Closed> {
    close_where(grace, |_| true)
}

/// [`close`] for the SteamVR in one folder only, when a PC has more than
/// one.
pub fn close_in(install: &Path, grace: Duration) -> io::Result<Closed> {
    close_where(grace, |program| install_of(program).is_some_and(|folder| crate::same_folder(&folder, install)))
}

fn close_where(grace: Duration, chosen: impl Fn(&Path) -> bool) -> io::Result<Closed> {
    let of_it = || -> io::Result<Vec<SteamVrProcess>> { Ok(processes()?.into_iter().filter(|p| chosen(&p.program)).collect()) };
    let before = of_it()?;
    let mut closed = Closed::default();
    if before.is_empty() {
        return Ok(closed);
    }
    let mut asked = 0;
    let is_monitor = |p: &&SteamVrProcess| p.name.eq_ignore_ascii_case(MONITOR);
    // Any program can be asked there, not only one with a window.
    let ask_all = cfg!(not(windows)) && !before.iter().any(|p| is_monitor(&p));
    for monitor in before.iter().filter(|p| ask_all || is_monitor(p)) {
        asked += Process::open(monitor.pid, false).map_or(0, |process| process.close_windows());
    }
    tracing::info!(processes = before.len(), windows = asked, "closing SteamVR");
    let deadline = Instant::now() + if asked > 0 { grace } else { Duration::ZERO };
    let still = |list: &[SteamVrProcess]| -> io::Result<Vec<SteamVrProcess>> {
        let now = of_it()?;
        Ok(list.iter().filter(|p| now.iter().any(|n| n.pid == p.pid && n.program == p.program)).cloned().collect())
    };
    let mut left = still(&before)?;
    while !left.is_empty() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(200));
        left = still(&left)?;
    }
    closed.ended = before.iter().filter(|p| !left.contains(p)).cloned().collect();
    for process in left {
        match Process::open(process.pid, true).map(|handle| handle.terminate()) {
            Some(Ok(())) => closed.forced.push(process),
            // It may have ended in the meantime.
            None if !still(std::slice::from_ref(&process))?.is_empty() => {
                closed.failed.push((process, "it can't be opened; it may run with administrator rights".into()))
            }
            None => closed.ended.push(process),
            Some(Err(error)) => closed.failed.push((process, error.to_string())),
        }
    }
    for (process, reason) in &closed.failed {
        tracing::warn!(pid = process.pid, name = process.name, reason, "a part of SteamVR couldn't be ended");
    }
    tracing::info!(ended = closed.ended.len(), forced = closed.forced.len(), failed = closed.failed.len(), "SteamVR was closed");
    Ok(closed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_program_counts_only_inside_a_steamvr_folder() {
        let folder = std::env::temp_dir().join(format!("openvrx-compat-install-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        let install = folder.join("SteamVR");
        let server = server_in(&install);
        std::fs::create_dir_all(server.parent().unwrap()).unwrap();
        std::fs::write(&server, b"").unwrap();
        assert_eq!(install_of(&server.with_file_name(MONITOR)), Some(install.clone()));
        let helper = install.join("bin").join("vrwebhelper").join(crate::place::PROGRAM_FOLDER).join("vrwebhelper.exe");
        assert_eq!(install_of(&helper), Some(install));
        assert_eq!(install_of(&folder.join("Elsewhere").join("vrserver.exe")), None);
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn helpers_alone_are_not_steamvr() {
        let process = |name: &str| SteamVrProcess { pid: 1, name: name.into(), program: PathBuf::new() };
        let named = |name: &str| process(PROGRAMS.iter().find(|program| program.trim_end_matches(".exe") == name).unwrap());
        assert!(!runs(&[named("vrwebhelper"), named("vrdashboard")]));
        assert!(runs(&[named("vrwebhelper"), named("vrserver")]));
        assert!(!runs(&[]));
    }

    #[test]
    fn looking_at_the_processes_of_this_pc_works() {
        // Whatever runs: the list can be made, and only has SteamVR's names.
        for process in processes().unwrap() {
            assert!(PROGRAMS.contains(&process.name.as_str()), "{process:?}");
        }
    }
}
