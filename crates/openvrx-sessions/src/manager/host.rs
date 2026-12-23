//! What the manager asks of the program it runs in.

use std::path::Path;

use openvrx_compositor::api::ApiError;
use openvrx_ipc::session::{AppErrorCode, InstalledDriver, RegisteredApplication, SettingValue};
use openvrx_room_setup::RoomSetup;

/// What came of it, with the error the program behind it gets.
pub type HostResult<T> = Result<T, ApiError>;

fn missing<T>(what: &str) -> HostResult<T> {
    Err(ApiError::new(AppErrorCode::NotImplemented, format!("this runtime has no {what}")))
}

/// What the manager asks of the program it runs in: everything that outlives
/// the programs, and therefore has to be kept somewhere.
///
/// A runtime that lacks something leaves out the functions for it, and
/// programs are told so.
pub trait Host: Send + Sync {
    /// Change the room.  `edit` gets the present one and may be called more
    /// than once.  A change that isn't to be kept counts until the runtime
    /// ends or a kept one takes its place.  The result comes back through
    /// [`super::SessionManager::set_room`].
    fn edit_room(&self, keep: bool, edit: &dyn Fn(&mut RoomSetup)) -> HostResult<()>;

    /// Read a setting by SteamVR's names.  `None` when it has no value and
    /// no default.
    fn setting(&self, _section: &str, _key: &str) -> HostResult<Option<SettingValue>> {
        missing("settings for other programs")
    }

    /// Change a setting.  Returns whether that made a difference.
    fn set_setting(&self, _section: &str, _key: &str, _value: SettingValue) -> HostResult<bool> {
        missing("settings for other programs")
    }

    /// Let the default of a setting, or of everything in a section, count
    /// again.  Returns whether that made a difference.
    fn remove_setting(&self, _section: &str, _key: Option<&str>) -> HostResult<bool> {
        missing("settings for other programs")
    }

    /// The drivers that are installed.
    fn drivers(&self) -> HostResult<Vec<InstalledDriver>> {
        Ok(Vec::new())
    }

    /// The applications that are registered.  Their processes don't have to
    /// be filled in.
    fn applications(&self) -> HostResult<Vec<RegisteredApplication>> {
        missing("list of applications")
    }

    /// Register the applications a manifest describes.
    fn add_manifest(&self, _path: &Path, _temporary: bool) -> HostResult<()> {
        missing("list of applications")
    }

    /// Forget the applications of a manifest.
    fn remove_manifest(&self, _path: &Path) -> HostResult<()> {
        missing("list of applications")
    }

    /// Start an application with the runtime, or don't any more.
    fn set_auto_launch(&self, _key: &str, _enabled: bool) -> HostResult<()> {
        missing("list of applications")
    }

    /// Start an application.  `instance` and `overrides` make one from a
    /// template.  Returns its process when there is one already.
    fn launch(&self, _key: &str, _instance: Option<&str>, _overrides: &[(String, String)], _arguments: &str) -> HostResult<Option<u32>> {
        missing("list of applications")
    }

    /// The key that the user's settings for a program are kept under, if
    /// that's another than `key`, which the program gave itself.  It is asked
    /// often and must not wait, nor call the manager.
    fn settings_key(&self, _key: &str) -> Option<String> {
        None
    }

    /// Whether a program is known for sure to be a game, and no tool with
    /// which the user may be making something.  It must not wait, nor call the
    /// manager.
    fn is_game(&self, _key: &str) -> bool {
        false
    }
}
