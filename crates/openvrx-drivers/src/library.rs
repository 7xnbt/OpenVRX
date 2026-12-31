//! A driver's library: loading it, and getting rid of it again.

use std::ffi::CStr;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};
use std::time::Duration;

use crate::openvr::driver_side::{call, SERVER_PROVIDER};
use crate::openvr::numbers::{init_error, init_error_text};
use crate::openvr::{HmdDriverFactory, Pointer, ServerProviderVtable};
use crate::sync::lock;

#[cfg(any(target_os = "linux", target_os = "macos"))]
mod linux;
#[cfg(windows)]
mod windows;

#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(crate) use linux::{is_loaded, search_also_in, DriverLibrary};
#[cfg(windows)]
pub(crate) use windows::{is_loaded, search_also_in, DriverLibrary};

/// Whether libraries are never unloaded.  Then a driver that couldn't start
/// gets its next try in the library that is loaded already.
pub(crate) const STAYS_LOADED: bool = cfg!(not(windows));
/// Most interfaces that are read from a driver's list.
const MOST_INTERFACES: usize = 200;
/// How long others that use a driver's library may take to let go of it.
pub(crate) const LET_GO: Duration = Duration::from_millis(500);

/// The current folder of the process is a driver's while its library loads,
/// as in SteamVR.  Libraries that come with a driver count on it: the one for
/// the camera of a Vive notes the folder when it is loaded, and finds the
/// filter that hands it the pictures only there.  Without it the camera runs
/// and no picture ever comes.
struct InFolder {
    before: PathBuf,
    /// The folder is the whole process's: one library at a time.
    _turn: MutexGuard<'static, ()>,
}

impl InFolder {
    /// Go to the folder of a library.  `None` if that isn't possible, which
    /// is logged; the library may not need it.
    fn of(file: &Path) -> Option<Self> {
        static TURN: Mutex<()> = Mutex::new(());
        let turn = lock(&TURN);
        let folder = file.parent()?;
        let moved = std::env::current_dir().and_then(|before| std::env::set_current_dir(folder).map(|()| before));
        match moved {
            Ok(before) => Some(Self { before, _turn: turn }),
            Err(error) => {
                tracing::warn!(folder = %folder.display(), %error, "a driver can't be loaded from its own folder; parts of it may not work");
                None
            }
        }
    }
}

impl Drop for InFolder {
    fn drop(&mut self) {
        if let Err(error) = std::env::set_current_dir(&self.before) {
            tracing::warn!(folder = %self.before.display(), %error, "OpenVRX can't go back to the folder it was started in");
        }
    }
}

impl DriverLibrary {
    /// The interfaces the driver says it was built with.
    pub fn interfaces(&self) -> Vec<String> {
        // SAFETY: the library is loaded, so its provider is alive.  The
        // answer is a list of texts that ends with null, or null.
        unsafe {
            let list = call!(self.provider, get_interface_versions);
            if list.is_null() {
                return Vec::new();
            }
            (0..MOST_INTERFACES)
                .map(|place| list.add(place).read())
                .take_while(|text| !text.is_null())
                .map(|text| CStr::from_ptr(text).to_string_lossy().into_owned())
                .collect()
        }
    }
}

/// Ask a library for its provider through the function it exports.
///
/// # Safety
/// It must be that function, and the library must be loaded.
unsafe fn provider_from(factory: HmdDriverFactory) -> Result<Pointer<ServerProviderVtable>, String> {
    let mut error = init_error::NONE;
    let provider = Pointer::new(factory(SERVER_PROVIDER.as_ptr(), &mut error));
    match provider {
        Some(provider) if error == init_error::NONE => Ok(provider),
        _ if error == init_error::NONE || error == init_error::INTERFACE_NOT_FOUND => {
            Err(format!("it doesn't have the interface {}, so it's for another version of SteamVR", SERVER_PROVIDER.to_string_lossy()))
        }
        _ => Err(in_words(error)),
    }
}

/// Whether these are the words of [`in_words`] for a driver that only misses
/// its headset, which is no fault of anything.
pub fn without_headset(problem: &str) -> bool {
    use init_error::{HMD_NOT_FOUND, HMD_NOT_FOUND_PRESENCE_FAILED, WIRELESS_HMD_NOT_CONNECTED};
    [HMD_NOT_FOUND, HMD_NOT_FOUND_PRESENCE_FAILED, WIRELESS_HMD_NOT_CONNECTED].iter().any(|error| problem == in_words(*error))
}

/// What an `EVRInitError` from a driver means, with its number.
pub(crate) fn in_words(error: i32) -> String {
    init_error_text(error).map_or_else(|| format!("it failed with error {error}"), |text| format!("{text} (error {error})"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn errors_are_told_in_words() {
        assert_eq!(in_words(init_error::HMD_NOT_FOUND), "its headset isn't connected (error 108)");
        assert_eq!(in_words(4711), "it failed with error 4711");
        assert!(without_headset(&in_words(init_error::HMD_NOT_FOUND)) && !without_headset(&in_words(4711)));
    }
}
