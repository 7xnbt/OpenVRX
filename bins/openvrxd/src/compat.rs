//! Standing in for SteamVR while the runtime runs (openvrx-compat): the
//! runtime is the PC's OpenVR runtime as the settings say, SteamVR can't start
//! while the app is open or a game, or an overlay that the user opened, uses
//! the runtime, and the user hears when it runs at the same time all the same.
//! A runtime that nobody uses ends when SteamVR starts.

use std::sync::{Arc, Mutex, Weak};

use openvrx_compat::{data_folder, CompatEvent, CompatWatcher, Role, TakeoverState, REFUSED};
use openvrx_core::events::{NotificationLevel, RuntimeEvent};
use openvrx_ipc::server::Clients;
use openvrx_ipc::session::AppKind;
use openvrx_ipc::ClientKind;
use openvrx_sessions::lock;

use crate::daemon::Daemon;

/// Topic of the problem about SteamVR.
const STEAMVR: &str = "steamvr";
/// What the user is told when SteamVR runs too.
const STEAMVR_TEXT: &str = "SteamVR is running too. Both use the headset, so they get in each other's way. \
                            Close SteamVR in OpenVRX's window: Settings, Startup / Shutdown.";
/// Topic of the problem about the OpenVR registration.
const REGISTRATION: &str = "openvr-registration";

/// Start the watcher; `clients` are the ones connected to the runtime.
/// Without it everything else works, so a failure is only logged.
pub fn start(daemon: &Arc<Daemon>, clients: Clients) -> Option<CompatWatcher> {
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
    let programs = {
        let weak = Weak::clone(&weak);
        move || weak.upgrade().is_some_and(|daemon| uses_vr(&daemon, &clients))
    };
    let notice = Mutex::new(None);
    let tell = move |event: CompatEvent| {
        let Some(daemon) = weak.upgrade() else { return };
        heard(&daemon, &notice, event);
    };
    match CompatWatcher::start(Role::Runtime, daemon.apps.files().clone(), data_folder(), settings, programs, tell) {
        Ok(watcher) => Some(watcher),
        Err(error) => {
            tracing::error!(%error, "programs started by Steam or shortcuts may not find OpenVRX");
            None
        }
    }
}

/// Whether a game, or an overlay that the user opened, uses the runtime.
/// OpenVRX's own programs don't count.
fn uses_vr(daemon: &Daemon, clients: &Clients) -> bool {
    clients.list().iter().filter(|client| client.kind == ClientKind::Application).any(|client| {
        // One without a session counts: an OpenXR game connects long before
        // it draws.  So does a tool that draws nothing and got no session,
        // because nobody knows what it is: rather that than a game that loses
        // its runtime.
        let Some((kind, key)) = daemon.sessions.program_on(client.id) else { return true };
        is_use(kind, || daemon.apps.starts_along(&key))
    })
}

/// Whether a program of this kind is a use of VR by the user.  Those that
/// draw nothing aren't: drivers start such tools, which stay as long as the
/// runtime does.  Neither are overlays that the runtime started by itself.
/// With any of them, a runtime would never be unused.
fn is_use(kind: AppKind, starts_along: impl FnOnce() -> bool) -> bool {
    match kind {
        AppKind::Scene => true,
        AppKind::Overlay => !starts_along(),
        AppKind::Background | AppKind::Utility => false,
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
        CompatEvent::SteamVrRefused => {
            let text = format!("SteamVR was closed again. {REFUSED}");
            // The headset may not be running, and the app not be open.
            daemon.sessions.runtime_notice("OpenVRX", &text);
            daemon.runtime.events().publish(RuntimeEvent::Notification { level: NotificationLevel::Warning, text });
        }
        CompatEvent::SteamVrInstead => {
            tracing::info!("SteamVR has started while no game and no overlay that the user opened runs, and the app isn't open: the runtime ends, so that SteamVR gets the headset");
            daemon.stop();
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
    use super::*;

    #[test]
    fn games_and_overlays_that_the_user_opened_use_vr() {
        for along in [false, true] {
            assert!(is_use(AppKind::Scene, || along));
            assert_eq!(is_use(AppKind::Overlay, || along), !along);
            assert!(!is_use(AppKind::Background, || along));
            assert!(!is_use(AppKind::Utility, || along));
        }
    }

    #[test]
    fn the_app_finds_the_files_where_the_runtime_writes_them() {
        let written = crate::apps::Apps::new();
        assert_eq!(written.files(), &openvrx_compat::runtime_files());
    }
}
