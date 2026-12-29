//! What programs change that outlives them, and where it is kept.

use std::path::Path;
use std::sync::{Arc, OnceLock, Weak};

use openvrx_compositor::api::ApiError;
use openvrx_config::RuntimeConfig;
use openvrx_drivers::{DriverError, SettingsError};
use openvrx_ipc::session::{AppErrorCode, InstalledDriver, RegisteredApplication, SettingValue};
use openvrx_room_setup::RoomSetup;
use openvrx_sessions::{lock, Host, HostResult};

use crate::daemon::Daemon;
use crate::names;
use crate::room::RoomKeeper;

/// The daemon as [`openvrx_sessions::SessionManager`] sees it.
///
/// SteamVR's settings are those of OpenVRX where both have the same one, and
/// otherwise kept where drivers have theirs.  SteamVR's own file is read but
/// never written.
pub struct DaemonHost {
    /// The room.
    pub room: Arc<RoomKeeper>,
    /// The rest, as soon as it is put together.
    pub daemon: OnceLock<Weak<Daemon>>,
}

impl DaemonHost {
    fn daemon(&self) -> HostResult<Arc<Daemon>> {
        let daemon = self.daemon.get().and_then(Weak::upgrade);
        daemon.ok_or_else(|| ApiError::new(AppErrorCode::Internal, "the runtime is starting or ending"))
    }

    /// Change one of OpenVRX's settings.
    fn apply(daemon: &Daemon, new: RuntimeConfig) -> HostResult<bool> {
        if new == *daemon.settings.current() {
            return Ok(false);
        }
        daemon.apply_settings(new).map_err(|problem| ApiError::new(AppErrorCode::Invalid, problem))?;
        Ok(true)
    }
}

impl Host for DaemonHost {
    fn edit_room(&self, keep: bool, edit: &dyn Fn(&mut RoomSetup)) -> HostResult<()> {
        self.room.edit(keep, edit);
        Ok(())
    }

    fn setting(&self, section: &str, key: &str) -> HostResult<Option<SettingValue>> {
        let daemon = self.daemon()?;
        let config = daemon.settings.current();
        let own = names::read(&config, section, key);
        let chosen = || chosen_binding(&config, &[Some(section.to_owned()), daemon.apps.settings_key(section)], key);
        Ok(own.or_else(chosen).or_else(|| daemon.devices.host.setting(section, key).map(from_driver)))
    }

    fn set_setting(&self, section: &str, key: &str, value: SettingValue) -> HostResult<bool> {
        let daemon = self.daemon()?;
        {
            // So that a calibration that is saved right now isn't undone.
            let _nobody_else = lock(&daemon.headset_tracker);
            let mut config = RuntimeConfig::clone(&daemon.settings.current());
            if let Some(written) = names::write(&mut config, section, key, &value) {
                written.map_err(|problem| ApiError::new(AppErrorCode::Invalid, problem))?;
                return Self::apply(&daemon, config);
            }
        }
        let host = &daemon.devices.host;
        let value = to_driver(value);
        if host.setting(section, key).as_ref() == Some(&value) {
            return Ok(false);
        }
        host.set_setting(section, key, value).map_err(refused)?;
        Ok(true)
    }

    fn remove_setting(&self, section: &str, key: Option<&str>) -> HostResult<bool> {
        let daemon = self.daemon()?;
        let Some(key) = key else {
            return Err(ApiError::new(AppErrorCode::NotImplemented, "settings can only be removed one by one"));
        };
        if let Some(default) = names::read(&RuntimeConfig::default(), section, key) {
            return self.set_setting(section, key, default);
        }
        let before = daemon.devices.host.setting(section, key);
        daemon.devices.host.remove_setting(section, key).map_err(refused)?;
        Ok(daemon.devices.host.setting(section, key) != before)
    }

    fn drivers(&self) -> HostResult<Vec<InstalledDriver>> {
        let daemon = self.daemon()?;
        let describe = |driver: &openvrx_drivers::InstalledDriver| InstalledDriver {
            name: driver.name.clone(),
            folder: driver.root.display().to_string(),
            enabled: daemon.devices.is_chosen(&driver.name),
        };
        Ok(daemon.devices.host.installed().map(describe).collect())
    }

    fn applications(&self) -> HostResult<Vec<RegisteredApplication>> {
        Ok(self.daemon()?.apps.library.registered())
    }

    fn add_manifest(&self, path: &Path, temporary: bool) -> HostResult<()> {
        self.daemon()?.apps.library.add_manifest(path, temporary).map_err(no_application)
    }

    fn remove_manifest(&self, path: &Path) -> HostResult<()> {
        self.daemon()?.apps.library.remove_manifest(path).map_err(no_application)
    }

    fn set_auto_launch(&self, key: &str, enabled: bool) -> HostResult<()> {
        self.daemon()?.apps.library.set_auto_launch(key, enabled).map_err(no_application)
    }

    fn launch(&self, key: &str, instance: Option<&str>, overrides: &[(String, String)], arguments: &str) -> HostResult<Option<u32>> {
        let daemon = self.daemon()?;
        let launched = daemon.apps.library.launch_registered(key, instance, overrides, arguments, daemon.apps.files());
        launched.map(|launched| Some(daemon.launched(launched))).map_err(no_application)
    }

    fn settings_key(&self, key: &str) -> Option<String> {
        self.daemon().ok()?.apps.settings_key(key)
    }

    fn is_game(&self, key: &str) -> bool {
        self.daemon().is_ok_and(|daemon| daemon.apps.library.application(key).is_some_and(|application| application.is_game))
    }
}

/// The binding file the user chose in OpenVRX for a program and a kind of
/// controller, as SteamVR's setting `<controller type>_CurrentURL` in the
/// program's section: that is where a program's OpenVR library looks.
/// `sections` are the names the program may go by; the first with a choice
/// counts.
fn chosen_binding(config: &RuntimeConfig, sections: &[Option<String>], key: &str) -> Option<SettingValue> {
    const SUFFIX: &str = "_currenturl";
    let key = key.to_lowercase();
    let kind = key.strip_suffix(SUFFIX).filter(|kind| !kind.is_empty())?;
    let profile = |section: &str| config.applications.iter().find(|(key, _)| key.eq_ignore_ascii_case(section)).map(|(_, profile)| profile);
    let chosen = sections.iter().flatten().filter_map(|section| profile(section)).find_map(|profile| {
        profile.bindings.iter().find(|(chosen, _)| chosen.eq_ignore_ascii_case(kind)).map(|(_, file)| file)
    })?;
    Some(SettingValue::Text(chosen.display().to_string()))
}

fn no_application(error: openvrx_apps::AppError) -> ApiError {
    ApiError::new(error.code(), error.to_string())
}

fn refused(error: DriverError) -> ApiError {
    let code = match &error {
        DriverError::Settings(SettingsError::NotAllowed(_)) => AppErrorCode::NotAllowed,
        _ => AppErrorCode::Internal,
    };
    ApiError::new(code, error.to_string())
}

fn from_driver(value: openvrx_drivers::SettingValue) -> SettingValue {
    match value {
        openvrx_drivers::SettingValue::Bool(value) => SettingValue::Bool(value),
        openvrx_drivers::SettingValue::Int32(value) => SettingValue::Int(value),
        openvrx_drivers::SettingValue::Float(value) => SettingValue::Float(value),
        openvrx_drivers::SettingValue::String(value) => SettingValue::Text(value),
    }
}

fn to_driver(value: SettingValue) -> openvrx_drivers::SettingValue {
    match value {
        SettingValue::Bool(value) => openvrx_drivers::SettingValue::Bool(value),
        SettingValue::Int(value) => openvrx_drivers::SettingValue::Int32(value),
        SettingValue::Float(value) => openvrx_drivers::SettingValue::Float(value),
        SettingValue::Text(value) => openvrx_drivers::SettingValue::String(value),
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use openvrx_config::ApplicationProfile;

    use super::*;

    #[test]
    fn the_users_binding_is_found_under_any_name_of_the_program() {
        let mut config = RuntimeConfig::default();
        let mut profile = ApplicationProfile::default();
        profile.bindings.insert("knuckles".into(), PathBuf::from(r"C:\Bindings\mine.json"));
        config.applications.insert("steam.app.620980".into(), profile);
        let ask = |sections: &[Option<String>], key: &str| chosen_binding(&config, sections, key);
        let mine = Some(SettingValue::Text(r"C:\Bindings\mine.json".into()));
        assert_eq!(ask(&[Some("Steam.App.620980".into())], "knuckles_CurrentURL"), mine);
        assert_eq!(ask(&[Some("portal2.exe".into()), None, Some("steam.app.620980".into())], "knuckles_currenturl"), mine);
        assert_eq!(ask(&[Some("steam.app.620980".into())], "oculus_touch_CurrentURL"), None, "another kind of controller");
        assert_eq!(ask(&[Some("steam.app.620980".into())], "knuckles_Other"), None);
        assert_eq!(ask(&[Some("steam.app.1".into())], "knuckles_CurrentURL"), None);
        assert_eq!(ask(&[Some("steam.app.620980".into())], "_CurrentURL"), None);
    }
}
