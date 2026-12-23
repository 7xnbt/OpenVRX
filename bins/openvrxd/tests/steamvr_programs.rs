//! A program built for SteamVR, started while OpenVRX doesn't run: Valve's
//! `openvr_api.dll` (a copy of a real one) finds OpenVRX through the file of
//! OpenVR runtimes, and OpenVRX's library starts the runtime for it.
//!
//! Needs a real `openvr_api.dll` (SteamVR's, or the one
//! `OPENVRX_TEST_OPENVR_API` names) and OpenVRX's library built next to the
//! tests (`openvrx_openvr.dll`, from building openvrx-openvr); without them
//! the test says so and passes.  The PC's own registration is never touched:
//! `VR_PATHREG_OVERRIDE` names a file of the test.

#![cfg(windows)]

use std::ffi::{c_char, CStr};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use openvrx_client::{AppIdentity, ConnectOptions, RuntimeLink};
use openvrx_compat::{data_folder, runtime_files, same_folder, Role, Takeover, TakeoverState};
use openvrx_ipc::launch::RuntimeProgram;
use openvrx_ipc::protocol::{ClientKind, Request, INSTANCE_VARIABLE};

/// `EVRApplicationType::VRApplication_Utility`.
const UTILITY: i32 = 4;
/// `EVRInitError::VRInitError_Init_ConnectFailed`, OpenVRX's answer when it
/// may not start the runtime.
const CONNECT_FAILED: i32 = 301;

type IsInstalled = unsafe extern "C" fn() -> bool;
type GetRuntimePath = unsafe extern "C" fn(*mut c_char, u32, *mut u32) -> bool;
type Init = unsafe extern "C" fn(*mut i32, i32, *const c_char) -> u32;
type Shutdown = unsafe extern "C" fn();

fn real_loader() -> Option<PathBuf> {
    if let Some(file) = std::env::var_os("OPENVRX_TEST_OPENVR_API") {
        return Some(PathBuf::from(file));
    }
    let program_files = std::env::var_os("ProgramFiles(x86)")?;
    let file = Path::new(&program_files).join(r"Steam\steamapps\common\SteamVR\bin\win64\openvr_api.dll");
    file.is_file().then_some(file)
}

/// OpenVRX's library, built next to the tests.
fn openvrx_library() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    exe.ancestors().skip(1).take(2).map(|folder| folder.join("openvrx_openvr.dll")).find(|file| file.is_file())
}

/// Valve's library, as a program has it.
struct Loader(libloading::Library);

impl Loader {
    fn function<T>(&self, name: &[u8]) -> libloading::Symbol<'_, T> {
        // SAFETY: the caller names the type that openvr.h gives the function.
        unsafe { self.0.get(name) }.unwrap()
    }

    fn is_runtime_installed(&self) -> bool {
        // SAFETY: `bool VR_IsRuntimeInstalled()`.
        unsafe { self.function::<IsInstalled>(b"VR_IsRuntimeInstalled\0")() }
    }

    fn is_hmd_present(&self) -> bool {
        // SAFETY: `bool VR_IsHmdPresent()`.
        unsafe { self.function::<IsInstalled>(b"VR_IsHmdPresent\0")() }
    }

    fn runtime_path(&self) -> PathBuf {
        let mut text = vec![0 as c_char; 1024];
        let mut needed = 0;
        // SAFETY: `bool VR_GetRuntimePath(char*, uint32_t, uint32_t*)`; the buffer has the size given.
        assert!(unsafe { self.function::<GetRuntimePath>(b"VR_GetRuntimePath\0")(text.as_mut_ptr(), 1024, &mut needed) });
        // SAFETY: it ends the text with a zero.
        PathBuf::from(unsafe { CStr::from_ptr(text.as_ptr()) }.to_string_lossy().into_owned())
    }

    /// `VR_Init` as a utility: the error code.
    fn init(&self) -> i32 {
        let mut error = -1;
        // SAFETY: `uint32_t VR_InitInternal2(EVRInitError*, EVRApplicationType, const char*)`.
        unsafe { self.function::<Init>(b"VR_InitInternal2\0")(&mut error, UTILITY, std::ptr::null()) };
        error
    }

    fn shutdown(&self) {
        // SAFETY: `void VR_ShutdownInternal()`.
        unsafe { self.function::<Shutdown>(b"VR_ShutdownInternal\0")() }
    }
}

/// Ends a runtime that a failed test left running: only the processes of
/// this program, a copy that no other test starts.
struct EndLeftovers(PathBuf);

impl Drop for EndLeftovers {
    fn drop(&mut self) {
        use openvrx_compat::process::{list, Process};
        for listed in list().unwrap_or_default().into_iter().filter(|p| p.name.eq_ignore_ascii_case("openvrxd.exe")) {
            if let Some(process) = Process::open(listed.pid, true).filter(|p| p.program().is_some_and(|p| same_folder(&p, &self.0))) {
                eprintln!("ending the runtime the test started (process {})", listed.pid);
                // Nothing more can be done about it here.
                let _ = process.terminate();
            }
        }
    }
}

/// Start of the names of the test's folders.
const FOLDER: &str = "openvrxd-steamvr-programs-";

const PATH_FILE: &str = "{\n\t\"jsonid\" : \"vrpathreg\",\n\t\"runtime\" : \n\t[\n\t\t\"{steamvr}\"\n\t],\n\t\"version\" : 1\n}";

#[test]
fn a_program_for_steamvr_finds_openvrx_and_starts_it() {
    let (Some(valve), Some(ours)) = (real_loader(), openvrx_library()) else {
        eprintln!("skipped: needs a real openvr_api.dll (OPENVRX_TEST_OPENVR_API) and openvrx_openvr.dll built next to the tests");
        return;
    };
    // OpenVRX's library stays loaded in this process until it ends, so each
    // run removes the folders that earlier runs had to leave behind.
    for earlier in std::fs::read_dir(std::env::temp_dir()).into_iter().flatten().flatten() {
        if earlier.file_name().to_string_lossy().starts_with(FOLDER) {
            // One of a test that runs at this moment stays.
            let _ = std::fs::remove_dir_all(earlier.path());
        }
    }
    let folder = std::env::temp_dir().join(format!("{FOLDER}{}", std::process::id()));
    let (home, steamvr, path_file) = (folder.join("OpenVRX"), folder.join("SteamVR"), folder.join(r"openvr\openvrpaths.vrpath"));
    std::fs::create_dir_all(steamvr.join(r"bin\win64")).unwrap();
    std::fs::create_dir_all(path_file.parent().unwrap()).unwrap();
    let original = PATH_FILE.replace("{steamvr}", &steamvr.display().to_string().replace('\\', "\\\\"));
    std::fs::write(&path_file, &original).unwrap();
    std::env::set_var("OPENVRX_HOME", &home);
    // The user has turned on "Act as SteamVR"; it is off by default.
    std::fs::create_dir_all(&home).unwrap();
    std::fs::write(home.join("openvrx.toml"), "[compat]\nact_as_steamvr = true\n").unwrap();
    std::env::set_var(INSTANCE_VARIABLE, format!("steamvr-programs-{}", std::process::id()));
    std::env::set_var("VR_PATHREG_OVERRIDE", &path_file);
    std::env::remove_var("VR_OVERRIDE");

    // What the runtime leaves for programs.
    let client = runtime_files().openvr_folder.join("bin");
    std::fs::create_dir_all(&client).unwrap();
    std::fs::copy(&ours, client.join("vrclient_x64.dll")).unwrap();
    std::fs::write(client.join("version.txt"), b"test").unwrap();
    let runtime = folder.join("openvrxd.exe");
    std::fs::copy(env!("CARGO_BIN_EXE_openvrxd"), &runtime).unwrap();
    let _leftovers = EndLeftovers(runtime.clone());
    RuntimeProgram { program: runtime.clone(), arguments: vec!["--simulate".into(), "vive".into(), "--no-compositor".into()] }.save().unwrap();

    let mut takeover = Takeover::new(Role::Test, runtime_files(), data_folder());
    assert_eq!(takeover.update(true, false), &TakeoverState::Active);
    let copy = folder.join(r"game\openvr_api.dll");
    std::fs::create_dir_all(copy.parent().unwrap()).unwrap();
    std::fs::copy(&valve, &copy).unwrap();
    // SAFETY: Valve's library; loading it runs nothing but its C runtime.
    let loader = Loader(unsafe { libloading::Library::new(&copy) }.unwrap());

    assert!(loader.is_runtime_installed());
    assert!(same_folder(&loader.runtime_path(), &runtime_files().openvr_folder), "{:?}", loader.runtime_path());
    // Without OpenVRX the answer comes from what is plugged into this PC, as
    // SteamVR's does; asking starts nothing.
    eprintln!("a headset before OpenVRX runs: {}", loader.is_hmd_present());
    assert!(!RuntimeLink::is_running());

    // The user doesn't want programs to start it.
    RuntimeProgram::set_programs_may_start(false).unwrap();
    assert_eq!(loader.init(), CONNECT_FAILED);
    assert!(!RuntimeLink::is_running());

    RuntimeProgram::set_programs_may_start(true).unwrap();
    let started = Instant::now();
    let error = loader.init();
    let log = || std::fs::read_to_string(home.join(r"logs\openvrxd.log")).unwrap_or_default();
    assert_eq!(error, 0, "{}", log());
    assert!(RuntimeLink::is_running());
    eprintln!("VR_Init with the runtime started for it took {:?}", started.elapsed());
    let deadline = Instant::now() + Duration::from_secs(10);
    while !loader.is_hmd_present() {
        assert!(Instant::now() < deadline, "no headset\n{}", log());
        std::thread::sleep(Duration::from_millis(50));
    }
    loader.shutdown();

    // End the runtime that was started for the program.
    let identity = AppIdentity { app_key: "steamvr.programs.test".into(), ..AppIdentity::current() };
    let options = ConnectOptions { identity, client: ClientKind::ControlPanel, start_runtime: false, timeout: Duration::from_secs(10) };
    let panel = RuntimeLink::connect(&options).unwrap();
    panel.request(Request::Shutdown).unwrap();
    drop(panel);
    let deadline = Instant::now() + Duration::from_secs(20);
    while RuntimeLink::is_running() {
        assert!(Instant::now() < deadline, "the runtime doesn't end\n{}", log());
        std::thread::sleep(Duration::from_millis(50));
    }
    // The runtime held the registration as well, and lets go before it ends.
    while openvrx_compat::registration(&runtime_files(), &data_folder()).holders.len() > 1 {
        assert!(Instant::now() < deadline, "the runtime doesn't let go\n{}", log());
        std::thread::sleep(Duration::from_millis(50));
    }
    assert_eq!(takeover.release(), Ok(Some(openvrx_apps::Restored::AsItWas)));
    assert_eq!(std::fs::read_to_string(&path_file).unwrap(), original);
    assert!(log().contains("OpenVRX is the PC's OpenVR runtime"), "the runtime took part\n{}", log());
    drop(loader);
    // OpenVRX's library and its log stay open until this process ends; the
    // next run removes the rest.
    let _ = std::fs::remove_dir_all(&folder);
}
