//! A driver's library on Windows.

use std::io;
use std::ops::Range;
use std::path::Path;
use std::ptr::null_mut;
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{FreeLibrary, ERROR_BAD_EXE_FORMAT, ERROR_MOD_NOT_FOUND, HMODULE};
use windows_sys::Win32::System::LibraryLoader::{
    AddDllDirectory, GetModuleHandleExW, GetModuleHandleW, GetProcAddress, LoadLibraryExW, GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS,
    GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT, LOAD_LIBRARY_SEARCH_DEFAULT_DIRS, LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR,
};
use windows_sys::Win32::System::ProcessStatus::{K32GetModuleInformation, MODULEINFO};
use windows_sys::Win32::System::Threading::GetCurrentProcess;

use super::{provider_from, InFolder};
use crate::interfaces::functions_led_into;
use crate::openvr::driver_side::FACTORY_NAME;
use crate::openvr::{wide, HmdDriverFactory, Pointer, ServerProviderVtable};
use crate::system;

/// How long the threads of a driver that was cleaned up may take to end.
const THREADS_END: Duration = Duration::from_millis(500);
/// Time between two looks at whether they have, or whether it is gone.
const LOOK_AGAIN: Duration = Duration::from_millis(10);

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
    provider_from(std::mem::transmute::<unsafe extern "system" fn() -> isize, HmdDriverFactory>(factory))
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
}
