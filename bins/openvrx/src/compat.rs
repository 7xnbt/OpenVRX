//! While the app runs, programs started by Steam or by shortcuts find
//! OpenVRX, and can start its runtime, and SteamVR can't start
//! (openvrx-compat).

use openvrx_compat::{data_folder, runtime_files, CompatEvent, CompatWatcher, Role};
use openvrx_config::RuntimeConfig;
use openvrx_ipc::launch::RuntimeProgram;
use openvrx_ui::Announcements;

/// Get the files ready that lead programs to OpenVRX, and hold the
/// registration and SteamVR's programs as the settings say until the returned
/// watcher is dropped.
pub fn start(libraries: Option<openvrxd::ClientLibraries>, user: Announcements) -> Option<CompatWatcher> {
    if let Err(reason) = openvrx_compat::may_register() {
        tracing::info!("{reason}");
        return None;
    }
    // The runtime writes them too, but programs may be started before it ever ran.
    if let Some(libraries) = libraries {
        if let Err(error) = libraries.write() {
            tracing::error!(%error, "the libraries for VR programs can't be written, so programs may not find OpenVRX");
        }
    }
    if RuntimeProgram::load().is_err() {
        let noted = std::env::current_exe().and_then(|program| RuntimeProgram { program, arguments: vec![crate::mode::DAEMON.into()] }.save());
        if let Err(error) = noted {
            tracing::warn!(%error, "programs won't be able to start the runtime by themselves");
        }
    }
    let path = RuntimeConfig::default_path();
    let settings = move || match openvrx_config::load(&path) {
        Ok(config) => config.compat,
        // A file without the settings, or a broken one: the runtime uses the
        // defaults then, too.
        Err(error) => {
            tracing::debug!(%error, "the settings can't be read");
            Default::default()
        }
    };
    let tell = move |event: CompatEvent| match event {
        CompatEvent::SteamVrRefused => user.warn("SteamVR was closed again", openvrx_compat::REFUSED),
        // The app's window shows that by itself.
        CompatEvent::SteamVrStillRuns => {}
        event => tracing::info!(?event, "standing in for SteamVR"),
    };
    match CompatWatcher::start(Role::App, runtime_files(), data_folder(), settings, || false, tell) {
        Ok(watcher) => Some(watcher),
        Err(error) => {
            tracing::error!(%error, "programs started by Steam or shortcuts may not find OpenVRX");
            None
        }
    }
}
