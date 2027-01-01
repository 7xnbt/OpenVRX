//! What the driver of openhouse needs to know about OpenVRX.
//!
//! openhouse (<https://github.com/YusufOzmen01/openhouse>) takes the place of
//! SteamVR's `lighthouse` driver.  Inside SteamVR it uses the rooms SteamVR
//! has; anywhere else it makes a room of its own, in which the play area the
//! user has set up doesn't count.  OpenVRX keeps its rooms by the same numbers
//! as SteamVR, so it can offer them: openhouse is told by environment
//! variables, which its documentation describes.
//!
//! * `LH_STEAMVR_ROOMS`: use the rooms that are there.
//! * `LH_CHAPERONE`: a file with the numbers of those that are set up.
//! * `LH_STEAM_CONFIG_DIR`: where the base stations' calibration is.  It's the
//!   folder OpenVRX keeps for the driver, so that SteamVR's own files stay as
//!   they are (see [`crate::config_folder`]).
//!
//! What the user has set themself stays, and so does their choice in
//! openhouse's settings to keep its room apart.

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};

use crate::config_folder;
use crate::driver::{Driver, Shared};
use crate::sync::lock;

const ROOMS: &str = "LH_STEAMVR_ROOMS";
const SET_UP: &str = "LH_CHAPERONE";
const FOLDER: &str = "LH_STEAM_CONFIG_DIR";

/// Whether a driver's library is openhouse's: that one knows the variables.
/// The files beside it tell nothing, because they stay when the user goes back
/// to SteamVR's own.
fn is_openhouse(library: &Path) -> bool {
    let has_its_name = library.file_stem().is_some_and(|name| name == "driver_lighthouse");
    has_its_name && std::fs::read(library).is_ok_and(|bytes| bytes.windows(ROOMS.len()).any(|part| part == ROOMS.as_bytes()))
}

/// openhouse's own settings.
fn settings_file() -> Option<PathBuf> {
    let variable = |name: &str| std::env::var_os(name).filter(|value| !value.is_empty()).map(PathBuf::from);
    let folder = if cfg!(windows) {
        variable("APPDATA")?
    } else {
        variable("XDG_CONFIG_HOME").or_else(|| Some(variable("HOME")?.join(".config")))?
    };
    Some(folder.join("lh/settings.json"))
}

/// Whether openhouse is to use rooms that are there, by the text of its
/// settings.  It does unless the user has turned that off.
fn wants_rooms(settings: &str) -> bool {
    let settings: serde_json::Value = serde_json::from_str(settings.trim_start_matches('\u{feff}')).unwrap_or_default();
    settings.get("useSteamVRRooms").and_then(serde_json::Value::as_bool).unwrap_or(true)
}

/// A file like SteamVR's `chaperone_info.vrchap`, as far as openhouse reads
/// it.
fn list_of(rooms: &[u64]) -> String {
    let rooms: Vec<_> = rooms.iter().map(|number| serde_json::json!({ "universeID": number.to_string() })).collect();
    serde_json::json!({ "universes": rooms }).to_string()
}

/// What the variables are to be.
fn variables(folder: &Path, list: &Path, rooms: bool) -> Vec<(&'static str, OsString)> {
    let mut variables = vec![(FOLDER, folder.into())];
    if rooms {
        variables.extend([(ROOMS, "1".into()), (SET_UP, list.into())]);
    }
    variables
}

/// Get everything ready for a driver whose library is loaded next, if it is
/// openhouse's.  Runs on the drivers' thread.
pub(crate) fn prepare(shared: &Shared, driver: &Driver, library: &Path) {
    if !is_openhouse(library) {
        return;
    }
    let folder = match config_folder::prepare(&shared.data.join("config"), driver.name(), shared.places.steamvr_config.as_deref()) {
        Ok(folder) => folder,
        // It was logged when the driver's properties were set.
        Err(_) => return,
    };
    let rooms = lock(&shared.rooms).clone();
    let wanted = settings_file().and_then(|file| std::fs::read_to_string(file).ok()).is_none_or(|text| wants_rooms(&text));
    let list = shared.data.join("openhouse-rooms.json");
    if let Err(error) = std::fs::write(&list, list_of(&rooms)) {
        tracing::warn!(path = %list.display(), %error, "openhouse won't know which rooms are set up");
    }
    for (name, value) in variables(&folder, &list, wanted) {
        // SAFETY: see `offer`; the drivers' thread is about to load the only
        // code that reads these.
        unsafe { offer(&mut lock(&shared.offered), name, &value) };
    }
    tracing::info!(driver = driver.name(), set_up = rooms.len(), wanted, "this is openhouse's driver; it is told about OpenVRX's rooms");
}

/// Set a variable, unless the user has.  `ours` are those set here before.
///
/// # Safety
/// Nobody may read this variable at the same time.
unsafe fn offer(ours: &mut Vec<&'static str>, name: &'static str, value: &OsStr) {
    if !ours.contains(&name) {
        if std::env::var_os(name).is_some() {
            tracing::info!(name, "the user has set this variable; it stays");
            return;
        }
        ours.push(name);
    }
    #[cfg(windows)]
    runtimes::set(name, value);
    std::env::set_var(name, value);
}

/// The C libraries' own copies of the environment.  They are made when a
/// library is loaded and don't follow Windows'.
#[cfg(windows)]
mod runtimes {
    use std::ffi::{c_char, CString, OsStr};
    use std::ptr::null_mut;

    use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32};

    use crate::openvr::wide;

    /// Set a variable in each of them.  openhouse takes what it reads for
    /// UTF-8, whatever language Windows has.
    ///
    /// # Safety
    /// Nobody may read this variable at the same time.
    pub unsafe fn set(name: &str, value: &OsStr) {
        let (Ok(name), Some(Ok(value))) = (CString::new(name), value.to_str().map(CString::new)) else {
            tracing::warn!(name, "the value isn't text that openhouse can read");
            return;
        };
        for library in ["msvcrt.dll", "ucrtbase.dll"] {
            // They are parts of Windows, and stay loaded: a driver needs them.
            let module = LoadLibraryExW(wide(OsStr::new(library)).as_ptr(), null_mut(), LOAD_LIBRARY_SEARCH_SYSTEM32);
            if module.is_null() {
                continue;
            }
            let Some(put) = GetProcAddress(module, c"_putenv_s".as_ptr().cast()) else { continue };
            let put = std::mem::transmute::<unsafe extern "system" fn() -> isize, unsafe extern "C" fn(*const c_char, *const c_char) -> i32>(put);
            let error = put(name.as_ptr(), value.as_ptr());
            if error != 0 {
                tracing::warn!(library, error, "a variable for openhouse can't be set");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::TempFolder;

    #[test]
    fn it_is_known_by_what_it_reads() {
        let temp = TempFolder::new("openhouse");
        let library = temp.path().join("driver_lighthouse.dll");
        assert!(!is_openhouse(&library), "there is none");
        std::fs::write(&library, "\0HmdDriverFactory\0").unwrap();
        // What openhouse leaves behind when the user goes back.
        for left in ["driver_lighthouse.dll.stock", "driver_lighthouse.dll.openhouse"] {
            std::fs::write(temp.path().join(left), "\0LH_STEAMVR_ROOMS\0").unwrap();
        }
        assert!(!is_openhouse(&library));
        std::fs::write(&library, "\0HmdDriverFactory\0LH_STEAMVR_ROOMS\0").unwrap();
        assert!(is_openhouse(&library));
    }

    /// With the real files: OVX_OPENHOUSE and OVX_STOCK name them.
    #[test]
    #[ignore = "needs both drivers"]
    fn the_real_ones_are_told_apart() {
        let file = |name: &str| PathBuf::from(std::env::var_os(name).expect("it names a file"));
        assert!(is_openhouse(&file("OVX_OPENHOUSE")));
        assert!(!is_openhouse(&file("OVX_STOCK")));
    }

    #[test]
    fn the_user_can_keep_its_room_apart() {
        for yes in ["", "{}", r#"{"useSteamVRRooms": true}"#, r#"{"useSteamVRRooms": "no"}"#, "broken"] {
            assert!(wants_rooms(yes), "{yes}");
        }
        assert!(!wants_rooms(r#"{"hideLostDevices": true, "useSteamVRRooms": false}"#));
        let (folder, list) = (Path::new("config"), Path::new("list"));
        assert_eq!(variables(folder, list, false), [(FOLDER, "config".into())]);
        assert_eq!(variables(folder, list, true), [(FOLDER, "config".into()), (ROOMS, "1".into()), (SET_UP, "list".into())]);
    }

    #[test]
    fn rooms_are_listed_as_steamvr_lists_them() {
        assert_eq!(list_of(&[1_782_475_452]), r#"{"universes":[{"universeID":"1782475452"}]}"#);
        assert_eq!(list_of(&[]), r#"{"universes":[]}"#);
    }

    #[test]
    fn variables_reach_the_c_library_and_those_of_the_user_stay() {
        let mut ours = Vec::new();
        std::env::set_var("LH_TEST_OF_THE_USER", "theirs");
        // SAFETY: only this test knows these variables.
        unsafe {
            offer(&mut ours, "LH_TEST_OF_THE_USER", OsStr::new("ours"));
            offer(&mut ours, "LH_TEST_OF_OURS", OsStr::new("first"));
            offer(&mut ours, "LH_TEST_OF_OURS", OsStr::new("Zo\u{eb}"));
        }
        assert_eq!(std::env::var("LH_TEST_OF_THE_USER").unwrap(), "theirs");
        assert_eq!(std::env::var("LH_TEST_OF_OURS").unwrap(), "Zo\u{eb}");
        assert_eq!(ours, ["LH_TEST_OF_OURS"]);
        #[cfg(windows)]
        // SAFETY: the function is that of the C library, and the text ends
        // with a zero.
        unsafe {
            use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
            let module = GetModuleHandleW(crate::openvr::wide(OsStr::new("msvcrt.dll")).as_ptr());
            let get = GetProcAddress(module, c"getenv".as_ptr().cast()).unwrap();
            let get = std::mem::transmute::<unsafe extern "system" fn() -> isize, unsafe extern "C" fn(*const i8) -> *const i8>(get);
            let value = std::ffi::CStr::from_ptr(get(c"LH_TEST_OF_OURS".as_ptr()));
            assert_eq!(value.to_str().unwrap(), "Zo\u{eb}", "as UTF-8");
        }
    }
}
