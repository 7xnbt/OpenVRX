//! The library that this code is part of: the file that a program has loaded.

use std::ffi::{CStr, CString, OsStr};
use std::os::unix::ffi::OsStrExt;
use std::path::PathBuf;

/// Keep the library in memory until the process ends.
///
/// Whoever loaded it lets go of it when the program leaves VR, but programs
/// keep addresses of functions, other threads may still be in here, and the
/// log and graphics objects may be in use.
pub fn stay_loaded() {
    let Some(name) = name() else {
        tracing::warn!("the library can't keep itself loaded: the system doesn't say what it is");
        return;
    };
    // SAFETY: the name ends with a zero, and the library is loaded already, so
    // nothing of it runs again.  The reference is never given back.
    let kept = unsafe { libc::dlopen(name.as_ptr(), libc::RTLD_NOW | libc::RTLD_NOLOAD | libc::RTLD_NODELETE) };
    // A test is a program and not a library; that never goes away anyway.
    if kept.is_null() && std::env::current_exe().ok() != path() {
        tracing::warn!(?name, "the library can't keep itself loaded");
    }
}

/// Where the library is.
pub fn path() -> Option<PathBuf> {
    // The loader keeps the name that the program used, which can be relative or
    // a link.
    std::fs::canonicalize(OsStr::from_bytes(name()?.as_bytes())).ok()
}

/// The library's name for the loader.
fn name() -> Option<CString> {
    let mut found = libc::Dl_info { dli_fname: std::ptr::null(), dli_fbase: std::ptr::null_mut(), dli_sname: std::ptr::null(), dli_saddr: std::ptr::null_mut() };
    // SAFETY: an address inside the library, and a structure to fill.  The
    // name belongs to the loader and stays as long as the library.
    unsafe {
        let known = libc::dladdr(name as *const libc::c_void, &mut found) != 0 && !found.dli_fname.is_null();
        known.then(|| CStr::from_ptr(found.dli_fname).to_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_test_is_its_own_library() {
        assert_eq!(path(), std::env::current_exe().ok().and_then(|path| path.canonicalize().ok()));
        stay_loaded();
    }
}
