//! A driver's library: loading it, and getting rid of it again.

use std::ffi::CStr;
use std::io;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::ptr::null_mut;
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{FreeLibrary, ERROR_BAD_EXE_FORMAT, ERROR_MOD_NOT_FOUND, HMODULE};
use windows_sys::Win32::System::LibraryLoader::{
    AddDllDirectory, GetModuleHandleExW, GetModuleHandleW, GetProcAddress, LoadLibraryExW, GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS,
    GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT, LOAD_LIBRARY_SEARCH_DEFAULT_DIRS, LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR,
};
use windows_sys::Win32::System::ProcessStatus::{K32GetModuleInformation, MODULEINFO};
use windows_sys::Win32::System::Threading::GetCurrentProcess;

use crate::interfaces::functions_led_into;
use crate::openvr::driver_side::{call, FACTORY_NAME, SERVER_PROVIDER};
use crate::openvr::numbers::{init_error, init_error_text};
use crate::openvr::{wide, HmdDriverFactory, Pointer, ServerProviderVtable};
use crate::sync::lock;
use crate::system;

/// Most interfaces that are read from a driver's list.
const MOST_INTERFACES: usize = 200;
/// How long the threads of a driver that was cleaned up may take to end.
const THREADS_END: Duration = Duration::from_millis(500);
/// How long others that use a driver's library may take to let go of it.
pub(crate) const LET_GO: Duration = Duration::from_millis(500);
/// Time between two looks at either.
const LOOK_AGAIN: Duration = Duration::from_millis(10);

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

/// A driver's library with its provider.  It stays loaded when this is
/// dropped; only [`DriverLibrary::unload`] gets rid of it.
#[derive(Debug)]
pub(crate) struct DriverLibrary {
    module: HMODULE,
    /// Where in memory it is.
    range: Range<usize>,
    pub provider: Pointer<ServerProviderVtable>,
}

impl DriverLibrary {
    /// Load a library and ask for its provider.  This runs its own code, so
    /// anything can happen.  The error is for the user to read.
    pub fn load(file: &Path) -> Result<Self, String> {
        // What it depends on is looked for next to it, among Windows' own
        // libraries, and where `search_also_in` said.
        let flags = LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_DEFAULT_DIRS;
        let _there = InFolder::of(file);
        // SAFETY: the path ends with a zero.  Loading runs the library's
        // code, which is what the user installed the driver for.
        let module = unsafe { LoadLibraryExW(wide(file.as_os_str()).as_ptr(), null_mut(), flags) };
        if module.is_null() {
            return Err(load_problem(&io::Error::last_os_error()));
        }
        // SAFETY: it has just been loaded.
        let found = unsafe { provider(module) }.and_then(|provider| Ok(Self { module, range: range_of(module)?, provider }));
        if found.is_err() {
            // SAFETY: nothing of it is used any more.
            unsafe { FreeLibrary(module) };
        }
        found
    }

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

    /// Unload it, as SteamVR does right after `Cleanup`.  Not if that would
    /// end in a crash; the error says why it stays loaded.  `patience` is for
    /// others that still use it.
    pub fn unload(self, patience: Duration) -> Result<(), String> {
        let replaced = functions_led_into(&self.range);
        if !replaced.is_empty() {
            return Err(format!("it still replaces functions of OpenVRX ({})", replaced.join(", ")));
        }
        let start = Instant::now();
        loop {
            match system::threads_started_in(&self.range) {
                Ok(0) => break,
                Ok(_) if start.elapsed() < THREADS_END => std::thread::sleep(LOOK_AGAIN),
                Ok(count) => return Err(format!("it didn't end its threads ({count} are left)")),
                Err(error) => return Err(format!("it can't be told whether its threads have ended: {error}")),
            }
        }
        // SAFETY: the driver was cleaned up, no thread of it is left, and
        // nothing here leads into it any more.
        if unsafe { FreeLibrary(self.module) } == 0 {
            return Err(format!("Windows can't unload it: {}", io::Error::last_os_error()));
        }
        // Some have a reference of their own, like a thread of Windows' that
        // is about to end.  It isn't for us to give back.
        let start = Instant::now();
        while self.is_there() {
            if start.elapsed() >= patience {
                return Err("something still uses its library".into());
            }
            std::thread::sleep(LOOK_AGAIN);
        }
        Ok(())
    }

    /// Whether it is still loaded after it was given back.
    fn is_there(&self) -> bool {
        let mut there = null_mut();
        let flags = GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT;
        // SAFETY: with these flags the address is only looked up, and no
        // reference is taken.
        let found = unsafe { GetModuleHandleExW(flags, self.module.cast(), &mut there) };
        found != 0 && there == self.module
    }
}

/// Have Windows look for what libraries depend on in this folder too.
pub(crate) fn search_also_in(folder: &Path) {
    // SAFETY: the path ends with a zero.
    if unsafe { AddDllDirectory(wide(folder.as_os_str()).as_ptr()) }.is_null() {
        let error = io::Error::last_os_error();
        tracing::warn!(folder = %folder.display(), %error, "drivers that need libraries of SteamVR may not load");
    }
}

/// Whether this library is loaded, by whomever.
pub(crate) fn is_loaded(file: &Path) -> bool {
    // SAFETY: the path ends with a zero, and no reference is taken.
    !unsafe { GetModuleHandleW(wide(file.as_os_str()).as_ptr()) }.is_null()
}

/// Ask a library for its provider.
///
/// # Safety
/// The library must be loaded.
unsafe fn provider(module: HMODULE) -> Result<Pointer<ServerProviderVtable>, String> {
    let Some(factory) = GetProcAddress(module, FACTORY_NAME.as_ptr()) else {
        return Err("its library isn't a driver".into());
    };
    let factory: HmdDriverFactory = std::mem::transmute(factory);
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

fn load_problem(error: &io::Error) -> String {
    match error.raw_os_error().map(|code| code as u32) {
        Some(ERROR_MOD_NOT_FOUND) => "its library needs another one that isn't installed".into(),
        Some(ERROR_BAD_EXE_FORMAT) => "its library is damaged, or isn't one for 64-bit Windows".into(),
        _ => format!("its library can't be loaded: {error}"),
    }
}

/// Where a library is in memory.
fn range_of(module: HMODULE) -> Result<Range<usize>, String> {
    let mut info = MODULEINFO { lpBaseOfDll: null_mut(), SizeOfImage: 0, EntryPoint: null_mut() };
    // SAFETY: the handle of this process needs no care, and the size is that
    // of the structure.
    let known = unsafe { K32GetModuleInformation(GetCurrentProcess(), module, &mut info, size_of::<MODULEINFO>() as u32) };
    if known == 0 {
        return Err(format!("Windows doesn't tell where its library is: {}", io::Error::last_os_error()));
    }
    let start = info.lpBaseOfDll as usize;
    Ok(start..start + info.SizeOfImage as usize)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::TempFolder;

    #[test]
    fn files_that_arent_drivers_are_refused_with_the_reason() {
        let temp = TempFolder::new("library");
        let text = temp.path().join("driver_text.dll");
        std::fs::write(&text, "this is no library").unwrap();
        assert!(DriverLibrary::load(&text).unwrap_err().contains("damaged"));
        assert!(DriverLibrary::load(&temp.path().join("driver_missing.dll")).is_err());

        // A library that every Windows has and nothing here uses.
        let windows = std::path::PathBuf::from(std::env::var_os("SystemRoot").unwrap()).join("System32");
        let other = windows.join("avicap32.dll");
        if !other.is_file() || is_loaded(&other) {
            eprintln!("skipped: there is no library to try it with");
            return;
        }
        assert_eq!(DriverLibrary::load(&other).unwrap_err(), "its library isn't a driver");
        assert!(!is_loaded(&other), "it's unloaded again");
    }

    #[test]
    fn errors_are_told_in_words() {
        assert_eq!(in_words(init_error::HMD_NOT_FOUND), "its headset isn't connected (error 108)");
        assert_eq!(in_words(4711), "it failed with error 4711");
        assert!(without_headset(&in_words(init_error::HMD_NOT_FOUND)) && !without_headset(&in_words(4711)));
    }
}
