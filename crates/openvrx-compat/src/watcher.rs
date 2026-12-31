//! The thread with which the app and the runtime keep to the settings: it
//! holds or lets go of the OpenVR registration, leaves the file that lets
//! programs start the runtime or not, notices SteamVR and keeps it from
//! starting.
//!
//! A runtime without the app keeps SteamVR from starting only while somebody
//! uses it: a game, or an overlay that the user opened.  When SteamVR starts
//! while nobody uses such a runtime, the runtime ends
//! ([`CompatEvent::SteamVrInstead`]): it would only hold on to the headset that
//! SteamVR needs, without a window that says so.

use std::io;
use std::path::PathBuf;
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::thread::JoinHandle;
use std::time::Duration;

use openvrx_apps::RuntimeFiles;
use openvrx_config::compat::CompatConfig;
use openvrx_core::processes::ProcessWatch;
use openvrx_ipc::launch::RuntimeProgram;

use crate::guard::{Gate, Look};
use crate::holders::Role;
use crate::lock::Mark;
use crate::place::app_mark_name;
use crate::steamvr::{self, SteamVrProcess};
use crate::takeover::{Takeover, TakeoverState};

/// How often it looks.
pub const PACE: Duration = Duration::from_secs(2);

/// What the user is told about [`CompatEvent::SteamVrRefused`].
pub const REFUSED: &str =
    "It can't run while OpenVRX is open, or while a game or an overlay you opened uses it. You can change that in OpenVRX's settings, Startup / Shutdown.";

/// Something the user should hear about.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CompatEvent {
    /// SteamVR has started (or ran already when the watcher started).  Only
    /// told when `warn_about_steamvr` is on.
    SteamVrStarted(Vec<SteamVrProcess>),
    /// SteamVR still runs, told at every later look while
    /// `warn_about_steamvr` is on: a warning that couldn't be shown yet (no
    /// dashboard ran) can be shown now.
    SteamVrStillRuns,
    /// SteamVR runs no more.
    SteamVrEnded,
    /// SteamVR had started while OpenVRX was in use and
    /// `keep_steamvr_from_starting` was on, and was closed again.  Told once.
    SteamVrRefused,
    /// SteamVR has started while nobody used this runtime.  The runtime is to
    /// end, so that SteamVR gets the headset.  Only told to a runtime.
    SteamVrInstead,
    /// The registration changed state.
    Takeover(TakeoverState),
}

/// The thread.  Dropping it ends the thread, which lets go of the
/// registration and of SteamVR's programs.
pub struct CompatWatcher {
    stop: Arc<(Mutex<bool>, Condvar)>,
    thread: Option<JoinHandle<()>>,
    /// Tells the runtime that the app is open, until everything else here has
    /// ended.
    _open: Option<Mark>,
}

impl CompatWatcher {
    /// Start it.  `settings` is asked at every look; `tell` hears what
    /// happened, on the watcher's thread.  `programs` says whether a game, or
    /// an overlay that the user opened, uses the runtime; only the runtime is
    /// asked, as the app is in use for as long as it is open.
    pub fn start(
        role: Role,
        files: RuntimeFiles,
        data: PathBuf,
        settings: impl Fn() -> CompatConfig + Send + 'static,
        programs: impl Fn() -> bool + Send + 'static,
        tell: impl Fn(CompatEvent) + Send + 'static,
    ) -> io::Result<Self> {
        let open = (role == Role::App).then(|| Mark::set(&app_mark_name())).and_then(|mark| {
            mark.inspect_err(|error| tracing::warn!(%error, "a runtime can't see that the app is open, and may let SteamVR start")).ok()
        });
        let stop = Arc::new((Mutex::new(false), Condvar::new()));
        let stopped = Arc::clone(&stop);
        let thread = std::thread::Builder::new().name("compat".into()).spawn(move || {
            let mut watch = Watch::new(Takeover::new(role, files, data));
            let mut programs_may_start = None;
            let mut unlisted = false;
            let mut list = Sparing::default();
            loop {
                let config = settings();
                if programs_may_start != Some(config.start_runtime_for_programs) {
                    match RuntimeProgram::set_programs_may_start(config.start_runtime_for_programs) {
                        Ok(()) => programs_may_start = Some(config.start_runtime_for_programs),
                        Err(error) => tracing::warn!(%error, "whether programs may start the runtime can't be noted"),
                    }
                }
                let used = role != Role::Runtime || programs() || Mark::is_set(&app_mark_name());
                match watch.look(&config, used, || list.processes(steamvr::processes), &tell) {
                    Ok(()) => unlisted = false,
                    // Every two seconds the same would fill the log.
                    Err(error) if !std::mem::replace(&mut unlisted, true) => {
                        tracing::warn!(%error, "the running processes can't be listed, so nothing is done about SteamVR for now")
                    }
                    Err(_) => {}
                }
                let (flag, signal) = &*stopped;
                let guard = flag.lock().unwrap_or_else(PoisonError::into_inner);
                let (guard, _) = signal.wait_timeout_while(guard, PACE, |stop| !*stop).unwrap_or_else(PoisonError::into_inner);
                if *guard {
                    break;
                }
            }
            if let Err(error) = watch.takeover.release() {
                tracing::error!("the OpenVR registration couldn't be put back: {error}");
            }
        })?;
        Ok(Self { stop, thread: Some(thread), _open: open })
    }
}

/// Lists SteamVR's processes only when that may say something new: it takes
/// time that a game may need.
#[derive(Default)]
struct Sparing {
    programs: ProcessWatch,
    /// SteamVR didn't run when they were listed last.
    none: bool,
}

impl Sparing {
    fn processes(&mut self, list: impl FnOnce() -> io::Result<Vec<SteamVrProcess>>) -> io::Result<Vec<SteamVrProcess>> {
        if !self.programs.changed() && self.none {
            return Ok(Vec::new());
        }
        self.none = false;
        let found = list()?;
        self.none = found.is_empty();
        Ok(found)
    }
}

/// What the thread remembers from one look to the next.
struct Watch {
    takeover: Takeover,
    gate: Gate,
    /// The user has heard that SteamVR was closed again.
    refusal_told: bool,
    /// Whether SteamVR ran at the last look; `None` before the first one.
    ran: Option<bool>,
    /// The runtime ends because of the SteamVR that runs.
    leaving: bool,
}

impl Watch {
    fn new(takeover: Takeover) -> Self {
        Self { takeover, gate: Gate::default(), refusal_told: false, ran: None, leaving: false }
    }

    /// Look at SteamVR once and do what the settings say.  `used`: somebody
    /// uses this part of OpenVRX.  `list` lists SteamVR's processes.  When it
    /// can't, nothing is done or told: whether SteamVR runs isn't known, and
    /// a guess could close one that the user started before.  The same goes
    /// for a list that fails while SteamVR is being closed.
    fn look(
        &mut self,
        config: &CompatConfig,
        used: bool,
        mut list: impl FnMut() -> io::Result<Vec<SteamVrProcess>>,
        tell: &impl Fn(CompatEvent),
    ) -> io::Result<()> {
        let mut processes = list()?;
        let look = self.gate.look(config.keep_steamvr_from_starting && used, &processes)?;
        if let Look::Closed(closed) = &look {
            if closed.failed.is_empty() && !std::mem::replace(&mut self.refusal_told, true) {
                tell(CompatEvent::SteamVrRefused);
            }
            processes = list()?;
        }
        let runs = steamvr::runs(&processes);
        let before = self.takeover.state().clone();
        let after = self.takeover.update(config.act_as_steamvr, runs).clone();
        if after != before {
            tell(CompatEvent::Takeover(after));
        }
        if look == Look::OtherCloses {
            // It is gone at the next look, or this part closes it then.
            return Ok(());
        }
        let before = self.ran.replace(runs);
        if runs != before.unwrap_or(false) {
            if !runs {
                self.leaving = false;
                tell(CompatEvent::SteamVrEnded);
            } else if !used && before.is_some() {
                self.leaving = true;
                tell(CompatEvent::SteamVrInstead);
            } else if config.warn_about_steamvr {
                tell(CompatEvent::SteamVrStarted(processes));
            }
        } else if runs && config.warn_about_steamvr && !self.leaving {
            tell(CompatEvent::SteamVrStillRuns);
        }
        Ok(())
    }
}

impl Drop for CompatWatcher {
    fn drop(&mut self) {
        let (flag, signal) = &*self.stop;
        *flag.lock().unwrap_or_else(PoisonError::into_inner) = true;
        signal.notify_all();
        if let Some(thread) = self.thread.take() {
            if thread.join().is_err() {
                tracing::error!("the compat thread panicked; the OpenVR registration is put right the next time OpenVRX starts");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use super::*;
    use crate::place::server_in;

    const SERVER: &str = crate::START_PROGRAMS[2];

    /// Looks at a made-up list of processes.  The registration isn't touched:
    /// tests don't ask for it.
    struct Looks {
        watch: Watch,
        server: PathBuf,
        folder: PathBuf,
    }

    impl Looks {
        fn new(name: &str) -> Self {
            let folder = std::env::temp_dir().join(format!("openvrx-compat-watch-{name}-{}", std::process::id()));
            // What an earlier run left behind.
            let _ = std::fs::remove_dir_all(&folder);
            let server = server_in(&folder.join("SteamVR"));
            std::fs::create_dir_all(server.parent().unwrap()).unwrap();
            std::fs::write(&server, b"a program").unwrap();
            let files = RuntimeFiles {
                openxr_manifest: folder.join("openxr.json"),
                openvr_folder: folder.join("client"),
                config: folder.join("config"),
                logs: folder.join("logs"),
            };
            let mut watch = Watch::new(Takeover::new(Role::Test, files, folder.join("compat")));
            // It has nothing of this PC to put right.
            watch.takeover.others_are_fine();
            watch.gate = Gate::of_test(folder.join("SteamVR"));
            Self { watch, server, folder }
        }

        /// What is told when SteamVR runs or doesn't.
        fn look(&mut self, used: bool, runs: bool) -> Vec<CompatEvent> {
            // No process with this number has anything to do with SteamVR.
            let process = SteamVrProcess { pid: 0, name: SERVER.into(), program: self.server.clone() };
            self.listed(used, || Ok(if runs { vec![process.clone()] } else { Vec::new() })).unwrap()
        }

        fn listed(&mut self, used: bool, list: impl FnMut() -> io::Result<Vec<SteamVrProcess>>) -> io::Result<Vec<CompatEvent>> {
            let told = RefCell::new(Vec::new());
            self.watch.look(&CompatConfig::default(), used, list, &|event| told.borrow_mut().push(event))?;
            Ok(told.into_inner())
        }

        /// Whether SteamVR's server can't be started where that is expected.
        /// Linux has no way to do that, so there it never is held.
        fn is_held_as_expected(&self, expected: bool) -> bool {
            std::fs::read(&self.server).is_err() == (expected && cfg!(windows))
        }
    }

    impl Drop for Looks {
        fn drop(&mut self) {
            self.watch.gate = Gate::default();
            // Only tidying up.
            let _ = std::fs::remove_dir_all(&self.folder);
        }
    }

    #[test]
    fn programs_are_only_listed_when_they_may_have_changed() {
        let mut sparing = Sparing::default();
        let mut listed = 0;
        let mut look = |sparing: &mut Sparing, runs: bool| {
            let process = SteamVrProcess { pid: 0, name: SERVER.into(), program: PathBuf::new() };
            let found = sparing.processes(|| {
                listed += 1;
                Ok(if runs { vec![process] } else { Vec::new() })
            });
            (found.unwrap().len(), listed)
        };
        assert_eq!(look(&mut sparing, false), (0, 1));
        // This PC may start a program at any moment, but not every time.
        let (_, after) = (0..50).map(|_| look(&mut sparing, false)).last().unwrap();
        assert!(after < 25, "listed {after} times");
        // While it runs, or nobody knows, every look counts.
        sparing.none = false;
        assert_eq!(look(&mut sparing, true), (1, after + 1));
        assert_eq!(look(&mut sparing, true), (1, after + 2));
        assert!(sparing.processes(|| Err(io::Error::other("no list this time"))).is_err());
        assert_eq!(look(&mut sparing, false), (0, after + 3));
    }

    #[test]
    fn a_list_that_fails_changes_nothing() {
        let mut looks = Looks::new("unlisted");
        let failing = || Err(io::Error::other("no list this time"));
        assert!(matches!(looks.look(true, true)[..], [CompatEvent::SteamVrStarted(_)]), "it ran before");
        assert!(looks.listed(true, failing).is_err());
        assert!(looks.is_held_as_expected(false), "whether it still runs isn't known");
        assert_eq!(looks.look(true, true), [CompatEvent::SteamVrStillRuns], "it isn't taken for one that got through");
        assert_eq!(looks.look(true, false), [CompatEvent::SteamVrEnded]);
        assert!(looks.is_held_as_expected(true));
        assert!(looks.listed(true, failing).is_err());
        assert!(looks.is_held_as_expected(true), "nor is it let go");
    }

    #[test]
    fn a_steamvr_that_got_through_is_closed_at_the_next_look_when_a_list_fails() {
        let mut looks = Looks::new("unclosed");
        assert_eq!(looks.look(true, false), []);
        assert!(looks.is_held_as_expected(true));
        looks.watch.gate.close_in = |_, _| Err(io::Error::other("no list this time"));
        let process = SteamVrProcess { pid: 0, name: SERVER.into(), program: looks.server.clone() };
        assert!(looks.listed(true, || Ok(vec![process.clone()])).is_err());
        assert!(looks.is_held_as_expected(true), "nothing is let go");
        looks.watch.gate.close_in = |_, _| Ok(steamvr::Closed::default());
        // The made-up list doesn't know that it has ended.
        assert!(looks.look(true, true).contains(&CompatEvent::SteamVrRefused), "it isn't taken for one that ran before");
        assert!(looks.is_held_as_expected(true));
    }

    #[test]
    fn a_runtime_that_nobody_uses_makes_way_for_steamvr() {
        let mut looks = Looks::new("unused");
        assert_eq!(looks.look(true, false), []);
        assert!(looks.is_held_as_expected(true), "a program is connected");
        assert_eq!(looks.look(false, false), []);
        assert!(looks.is_held_as_expected(false), "the last one has left");
        assert_eq!(looks.look(false, true), [CompatEvent::SteamVrInstead]);
        assert_eq!(looks.look(false, true), [], "told once, and without a warning about both running");
        assert_eq!(looks.look(false, false), [CompatEvent::SteamVrEnded]);
        assert_eq!(looks.look(false, true), [CompatEvent::SteamVrInstead], "the next one");
    }

    #[test]
    fn a_steamvr_from_before_an_unused_runtime_doesnt_end_it() {
        let mut looks = Looks::new("before");
        assert!(matches!(looks.look(false, true)[..], [CompatEvent::SteamVrStarted(_)]), "the user started OpenVRX after it");
        assert_eq!(looks.look(false, true), [CompatEvent::SteamVrStillRuns]);
        // A program that comes now doesn't close it, either.
        assert_eq!(looks.look(true, true), [CompatEvent::SteamVrStillRuns]);
        assert!(looks.is_held_as_expected(false));
    }
}
