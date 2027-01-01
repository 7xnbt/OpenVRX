//! A driver's library on Linux.
//!
//! It is never unloaded.  Libraries written in C++ often can't be: the
//! compiler marks parts of them as unique in the process, and the loader
//! then keeps them whatever anybody says.  Threads that a driver leaves
//! behind can't be found either.  So a driver that ran and was stopped can
//! only start again after a restart of the runtime.  One that couldn't
//! start, for instance because its headset wasn't there, may try again in
//! the library that is still loaded; see [`super::STAYS_LOADED`].

use std::ffi::{c_void, CStr, CString};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

use super::{provider_from, InFolder};
use crate::openvr::driver_side::FACTORY_NAME;
use crate::openvr::{HmdDriverFactory, Pointer, ServerProviderVtable};
use crate::sync::lock;

/// Most libraries a driver needs that are looked for here.
const MOST_NEEDED: usize = 32;
/// What the loader says when a library isn't there, after its name.
const NOT_THERE: &str = ": cannot open shared object file";

/// Folders in which libraries that drivers need are looked for too.
static ALSO_IN: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());

/// A driver's library with its provider.
#[derive(Debug)]
pub(crate) struct DriverLibrary {
    pub provider: Pointer<ServerProviderVtable>,
}

impl DriverLibrary {
    /// Load a library and ask for its provider.  This runs its own code, so
    /// anything can happen.  The error is for the user to read.
    pub fn load(file: &Path) -> Result<Self, String> {
        let _there = InFolder::of(file);
        let module = open_with_what_it_needs(file)?;
        // SAFETY: the library is loaded, and the name ends with a zero.
        let factory = unsafe { libc::dlsym(module, FACTORY_NAME.as_ptr().cast()) };
        if factory.is_null() {
            return Err("its library isn't a driver".into());
        }
        // SAFETY: this is what a function of that name is.
        let provider = unsafe { provider_from(std::mem::transmute::<*mut c_void, HmdDriverFactory>(factory)) }?;
        Ok(Self { provider })
    }

    /// It stays, always; the error says so.
    pub fn unload(self, _patience: Duration) -> Result<(), String> {
        Err("OpenVRX doesn't unload drivers on Linux".into())
    }
}

/// Look for what libraries depend on in this folder too.
pub(crate) fn search_also_in(folder: &Path) {
    let mut folders = lock(&ALSO_IN);
    if !folders.iter().any(|known| known == folder) {
        folders.push(folder.to_owned());
    }
}

/// Whether this library is loaded, by whomever.
pub(crate) fn is_loaded(file: &Path) -> bool {
    let Some(name) = c_path(file) else {
        return false;
    };
    // SAFETY: the path ends with a zero.  With this flag nothing is loaded,
    // and the reference is given back at once.
    unsafe {
        let module = libc::dlopen(name.as_ptr(), libc::RTLD_LAZY | libc::RTLD_NOLOAD);
        !module.is_null() && libc::dlclose(module) == 0
    }
}

/// Load a library.  SteamVR starts its server with its own folder in
/// `LD_LIBRARY_PATH`, which can't be changed any more once a program runs.
/// In place of that, a library the loader doesn't find is looked for next to
/// the driver and where [`search_also_in`] said, and loaded first: the
/// loader takes one of that name that is there already.
fn open_with_what_it_needs(file: &Path) -> Result<*mut c_void, String> {
    let mut tried: Vec<(String, PathBuf)> = Vec::new();
    // What is still to be loaded; the last one goes first.
    let mut waiting = vec![file.to_owned()];
    loop {
        let next = waiting.last().map_or(file, PathBuf::as_path);
        let problem = match open(next) {
            Ok(module) if waiting.len() <= 1 => return Ok(module),
            Ok(_) => {
                waiting.pop();
                continue;
            }
            Err(problem) => problem,
        };
        let Some(name) = missing(&problem) else {
            return Err(load_problem(&problem));
        };
        if let Some((_, there)) = tried.iter().find(|(before, _)| before == name) {
            // It was loaded, but doesn't say its own name (it has no `SONAME`),
            // so the loader doesn't know that this is the one.
            let folder = there.parent().unwrap_or(there).display();
            return Err(format!(
                "its library needs {name}, which Linux only takes from {folder} when OpenVRX is started with that folder in LD_LIBRARY_PATH"
            ));
        }
        let found = if tried.len() < MOST_NEEDED { find(name, file) } else { None };
        let Some(found) = found else {
            return Err(format!("its library needs another one that isn't installed ({name})"));
        };
        tracing::debug!(needed = name, found = %found.display(), "a library that a driver needs is loaded first");
        tried.push((name.to_owned(), found.clone()));
        waiting.push(found);
    }
}

/// Where a library that a driver needs is, if it's in one of our places.
fn find(name: &str, driver: &Path) -> Option<PathBuf> {
    let beside = driver.parent().map(Path::to_owned);
    let places: Vec<PathBuf> = beside.into_iter().chain(lock(&ALSO_IN).iter().cloned()).collect();
    places.into_iter().map(|folder| folder.join(name)).find(|file| file.is_file())
}

/// Load one library.  Everything it needs has to be there at once, so that
/// nothing is missing in the middle of a call, and its names don't count for
/// other libraries.  The error is in the loader's words.
fn open(file: &Path) -> Result<*mut c_void, String> {
    let name = c_path(file).ok_or("its path has a zero in it")?;
    // SAFETY: the path ends with a zero.  Loading runs the library's code,
    // which is what the user installed the driver for.  The text of an error
    // stays until the next call on this thread.
    unsafe {
        let module = libc::dlopen(name.as_ptr(), libc::RTLD_NOW | libc::RTLD_LOCAL | libc::RTLD_NODELETE);
        if !module.is_null() {
            return Ok(module);
        }
        let problem = libc::dlerror();
        Err(if problem.is_null() { "the loader doesn't say why".into() } else { CStr::from_ptr(problem).to_string_lossy().into_owned() })
    }
}

fn c_path(file: &Path) -> Option<CString> {
    CString::new(file.as_os_str().as_bytes()).ok()
}

/// The library that isn't there, if that is what the loader says.  It puts
/// the name first.
fn missing(problem: &str) -> Option<&str> {
    problem.split_once(NOT_THERE).map(|(name, _)| name).filter(|name| !name.contains('/'))
}

fn load_problem(problem: &str) -> String {
    let damaged = ["invalid ELF header", "file too short", "wrong ELF class", "cannot read file data", "only ET_DYN and ET_EXEC can be loaded"];
    if damaged.iter().any(|words| problem.contains(words)) {
        "its library is damaged, or isn't one for 64-bit Linux".into()
    } else {
        format!("its library can't be loaded: {problem}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::TempFolder;

    #[test]
    fn files_that_arent_drivers_are_refused_with_the_reason() {
        let temp = TempFolder::new("library");
        let text = temp.path().join("driver_text.so");
        std::fs::write(&text, "this is no library, and long enough for the loader to look at what it begins with").unwrap();
        assert!(DriverLibrary::load(&text).unwrap_err().contains("damaged"));
        std::fs::write(&text, "").unwrap();
        assert!(DriverLibrary::load(&text).unwrap_err().contains("damaged"));
        assert!(DriverLibrary::load(&temp.path().join("driver_missing.so")).is_err());
        assert!(!is_loaded(&text));

        // This program can't live without it.
        let maps = std::fs::read_to_string("/proc/self/maps").unwrap();
        let Some(other) = maps.lines().filter_map(|line| line.split_whitespace().nth(5)).find(|path| path.contains("/libc.so")) else {
            eprintln!("skipped: there is no library to try it with");
            return;
        };
        assert_eq!(DriverLibrary::load(Path::new(other)).unwrap_err(), "its library isn't a driver");
        assert!(is_loaded(Path::new(other)));
    }

    #[test]
    fn the_loaders_words_are_understood() {
        let words = "libopenvr_api.so: cannot open shared object file: No such file or directory";
        assert_eq!(missing(words), Some("libopenvr_api.so"));
        assert_eq!(missing("/a/driver_b.so: cannot open shared object file: No such file or directory"), None);
        assert_eq!(missing("/a/driver_b.so: undefined symbol: what"), None);
        assert!(load_problem("/a/driver_b.so: undefined symbol: what").ends_with("undefined symbol: what"));
    }
}
