//! The thread with which the app and the runtime keep to the settings: it
//! holds or lets go of the OpenVR registration, leaves the file that lets
//! programs start the runtime or not, and notices SteamVR.

use std::io;
use std::path::PathBuf;
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::thread::JoinHandle;
use std::time::Duration;

use openvrx_apps::RuntimeFiles;
use openvrx_config::compat::CompatConfig;
use openvrx_ipc::launch::RuntimeProgram;

use crate::holders::Role;
use crate::steamvr::{self, SteamVrProcess};
use crate::takeover::{Takeover, TakeoverState};

/// How often it looks.
pub const PACE: Duration = Duration::from_secs(2);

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
    /// The registration changed state.
    Takeover(TakeoverState),
}

/// The thread.  Dropping it ends the thread, which lets go of the
/// registration.
pub struct CompatWatcher {
    stop: Arc<(Mutex<bool>, Condvar)>,
    thread: Option<JoinHandle<()>>,
}

impl CompatWatcher {
    /// Start it.  `settings` is asked at every look; `tell` hears what
    /// happened, on the watcher's thread.
    pub fn start(
        role: Role,
        files: RuntimeFiles,
        data: PathBuf,
        settings: impl Fn() -> CompatConfig + Send + 'static,
        tell: impl Fn(CompatEvent) + Send + 'static,
    ) -> io::Result<Self> {
        let stop = Arc::new((Mutex::new(false), Condvar::new()));
        let stopped = Arc::clone(&stop);
        let thread = std::thread::Builder::new().name("compat".into()).spawn(move || {
            let mut takeover = Takeover::new(role, files, data);
            let mut steamvr_ran = false;
            let mut programs_may_start = None;
            loop {
                let config = settings();
                if programs_may_start != Some(config.start_runtime_for_programs) {
                    match RuntimeProgram::set_programs_may_start(config.start_runtime_for_programs) {
                        Ok(()) => programs_may_start = Some(config.start_runtime_for_programs),
                        Err(error) => tracing::warn!(%error, "whether programs may start the runtime can't be noted"),
                    }
                }
                let processes = steamvr::processes().unwrap_or_else(|error| {
                    tracing::warn!(%error, "the running processes can't be listed");
                    Vec::new()
                });
                let steamvr_runs = steamvr::runs(&processes);
                let before = takeover.state().clone();
                let after = takeover.update(config.act_as_steamvr, steamvr_runs).clone();
                if after != before {
                    tell(CompatEvent::Takeover(after));
                }
                if steamvr_runs != steamvr_ran {
                    steamvr_ran = steamvr_runs;
                    if !steamvr_runs {
                        tell(CompatEvent::SteamVrEnded);
                    } else if config.warn_about_steamvr {
                        tell(CompatEvent::SteamVrStarted(processes));
                    }
                } else if steamvr_runs && config.warn_about_steamvr {
                    tell(CompatEvent::SteamVrStillRuns);
                }
                let (flag, signal) = &*stopped;
                let guard = flag.lock().unwrap_or_else(PoisonError::into_inner);
                let (guard, _) = signal.wait_timeout_while(guard, PACE, |stop| !*stop).unwrap_or_else(PoisonError::into_inner);
                if *guard {
                    break;
                }
            }
            if let Err(error) = takeover.release() {
                tracing::error!("the OpenVR registration couldn't be put back: {error}");
            }
        })?;
        Ok(Self { stop, thread: Some(thread) })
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
