//! Standing in for SteamVR while the runtime runs (openvrx-compat): the
//! runtime is the PC's OpenVR runtime as the settings say, and the user hears
//! when SteamVR runs at the same time.

use std::sync::{Arc, Mutex, Weak};

use openvrx_compat::{data_folder, CompatEvent, CompatWatcher, Role, TakeoverState};
use openvrx_sessions::lock;

use crate::daemon::Daemon;

/// Topic of the problem about SteamVR.
const STEAMVR: &str = "steamvr";
/// What the user is told when SteamVR runs too.
const STEAMVR_TEXT: &str = "SteamVR is running too. Both use the headset, so they get in each other's way. \
                            Close SteamVR in OpenVRX's window: Settings, Startup / Shutdown.";
/// Topic of the problem about the OpenVR registration.
const REGISTRATION: &str = "openvr-registration";

/// Start the watcher.  Without it everything else works, so a failure is
/// only logged.
pub fn start(daemon: &Arc<Daemon>) -> Option<CompatWatcher> {
    if let Err(reason) = openvrx_compat::may_register() {
        // A runtime of tests: it leaves the PC's registration and the
        // other runtime's files alone.
        tracing::info!("{reason}");
        return None;
    }
    let weak = Arc::downgrade(daemon);
    let settings = {
        let weak = Weak::clone(&weak);
        // The settings once the runtime is gone don't matter: the watcher
        // ends with it.
        move || weak.upgrade().map(|daemon| daemon.settings.current().compat.clone()).unwrap_or_default()
    };
    let notice = Mutex::new(None);
    let tell = move |event: CompatEvent| {
        let Some(daemon) = weak.upgrade() else { return };
        heard(&daemon, &notice, event);
    };
    match CompatWatcher::start(Role::Runtime, daemon.apps.files().clone(), data_folder(), settings, tell) {
        Ok(watcher) => Some(watcher),
        Err(error) => {
            tracing::error!(%error, "programs started by Steam or shortcuts may not find OpenVRX");
            None
        }
    }
}

fn heard(daemon: &Daemon, notice: &Mutex<Option<u32>>, event: CompatEvent) {
    match event {
        CompatEvent::SteamVrStarted(processes) => {
            let names: Vec<&str> = processes.iter().map(|p| p.name.as_str()).collect();
            tracing::warn!(?names, "SteamVR runs at the same time as OpenVRX");
            daemon.set_problem(STEAMVR, Some(STEAMVR_TEXT.into()));
            let shown = daemon.sessions.runtime_notice("OpenVRX", STEAMVR_TEXT);
            if let Some(old) = std::mem::replace(&mut *lock(notice), shown) {
                daemon.sessions.remove_runtime_notice(old);
            }
        }
        CompatEvent::SteamVrStillRuns => {
            let mut shown = lock(notice);
            if shown.is_none() {
                *shown = daemon.sessions.runtime_notice("OpenVRX", STEAMVR_TEXT);
            }
        }
        CompatEvent::SteamVrEnded => {
            daemon.set_problem(STEAMVR, None);
            if let Some(old) = lock(notice).take() {
                daemon.sessions.remove_runtime_notice(old);
            }
        }
        CompatEvent::Takeover(TakeoverState::Displaced { .. }) => daemon.set_problem(
            REGISTRATION,
            Some("SteamVR has made itself the PC's OpenVR runtime. OpenVRX takes its place back when SteamVR ends.".into()),
        ),
        CompatEvent::Takeover(TakeoverState::Failed(reason)) => {
            daemon.set_problem(REGISTRATION, Some(format!("Programs started by Steam may not find OpenVRX: {reason}")))
        }
        CompatEvent::Takeover(TakeoverState::Active | TakeoverState::Off) => daemon.set_problem(REGISTRATION, None),
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_app_finds_the_files_where_the_runtime_writes_them() {
        let written = crate::apps::Apps::new();
        assert_eq!(written.files(), &openvrx_compat::runtime_files());
    }
}
