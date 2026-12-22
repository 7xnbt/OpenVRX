//! What Valve's `openvr_api.dll` in a program sees while OpenVRX holds the
//! registration: a copy of a real one, found on this PC, asked through its
//! exported functions.  Without one the test says so and passes.
#![cfg(windows)]

mod common;

use std::ffi::{c_char, CStr};
use std::path::{Path, PathBuf};

use common::Pc;
use openvrx_compat::{data_folder, runtime_files, same_folder, Role, Takeover, TakeoverState};

type IsInstalled = unsafe extern "C" fn() -> bool;
type GetRuntimePath = unsafe extern "C" fn(*mut c_char, u32, *mut u32) -> bool;

/// A real `openvr_api.dll`: the one `OPENVRX_TEST_OPENVR_API` names, or
/// SteamVR's in a usual Steam folder.
fn real_loader() -> Option<PathBuf> {
    if let Some(file) = std::env::var_os("OPENVRX_TEST_OPENVR_API") {
        return Some(PathBuf::from(file));
    }
    let program_files = std::env::var_os("ProgramFiles(x86)")?;
    let file = Path::new(&program_files).join(r"Steam\steamapps\common\SteamVR\bin\win64\openvr_api.dll");
    file.is_file().then_some(file)
}

struct Loader {
    library: libloading::Library,
}

impl Loader {
    /// Load a copy, so that the original is never locked or changed.
    fn copy_of(file: &Path, folder: &Path) -> Self {
        let copy = folder.join("loader").join("openvr_api.dll");
        std::fs::create_dir_all(copy.parent().unwrap()).unwrap();
        std::fs::copy(file, &copy).unwrap();
        // SAFETY: Valve's library; loading it runs nothing but its C runtime.
        Self { library: unsafe { libloading::Library::new(&copy) }.unwrap() }
    }

    fn is_runtime_installed(&self) -> bool {
        // SAFETY: the function has this type (openvr.h, `VR_IsRuntimeInstalled`).
        unsafe { (self.library.get::<IsInstalled>(b"VR_IsRuntimeInstalled\0").unwrap())() }
    }

    fn runtime_path(&self) -> Option<PathBuf> {
        let mut text = vec![0 as c_char; 1024];
        let mut needed = 0u32;
        // SAFETY: the function has this type (openvr.h, `VR_GetRuntimePath`); the buffer has its size.
        let found = unsafe { (self.library.get::<GetRuntimePath>(b"VR_GetRuntimePath\0").unwrap())(text.as_mut_ptr(), 1024, &mut needed) };
        // SAFETY: the loader ends the text with a zero.
        found.then(|| PathBuf::from(unsafe { CStr::from_ptr(text.as_ptr()) }.to_string_lossy().into_owned()))
    }
}

#[test]
fn programs_find_openvrx_while_it_holds_the_registration_and_steamvr_afterwards() {
    let Some(file) = real_loader() else {
        eprintln!("skipped: no openvr_api.dll on this PC (OPENVRX_TEST_OPENVR_API names one)");
        return;
    };
    let pc = Pc::new("loader");
    let loader = Loader::copy_of(&file, &pc.folder);
    assert!(loader.is_runtime_installed());
    assert!(same_folder(&loader.runtime_path().unwrap(), &pc.steamvr));

    let mut takeover = Takeover::new(Role::Test, runtime_files(), data_folder());
    assert_eq!(takeover.update(true, false), &TakeoverState::Active);
    assert!(loader.is_runtime_installed());
    assert!(same_folder(&loader.runtime_path().unwrap(), &runtime_files().openvr_folder), "{:?}", loader.runtime_path());

    takeover.release().unwrap();
    assert!(same_folder(&loader.runtime_path().unwrap(), &pc.steamvr));
    assert_eq!(pc.paths(), pc.original);
}
