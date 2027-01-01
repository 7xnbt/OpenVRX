//! `IVRSettings`, `IVRApplications` and the small interfaces.
//!
//! Where SteamVR's answer is fixed here, SteamVR 2.19.7 was asked the same
//! question.

#[macro_use]
mod common;

use std::ffi::{c_char, c_void, CStr};
use std::time::Duration;

use common::{text, written, Form, Interface, Library, BACKGROUND, OVERLAY, SCENE};
use openvrx_ipc::session::{InstalledDriver, RegisteredApplication};
use openvrx_openvr::types::{Event, NO_DEVICE};
use openvrx_sessions::testing::{TestRuntime, HEADSET, LEFT};

/// Read a setting in all four ways, each with its error.
fn all(settings: &Interface, section: &CStr, key: &CStr) -> [(i32, String); 4] {
    let mut errors = [-1i32; 4];
    let (s, k) = (section.as_ptr(), key.as_ptr());
    let mut buffer = [7u8; 32];
    let flag = call!(settings, GetBool(s, k, &mut errors[0]) -> bool);
    let whole = call!(settings, GetInt32(s, k, &mut errors[1]) -> i32);
    let number = call!(settings, GetFloat(s, k, &mut errors[2]) -> f32);
    call!(settings, GetString(s, k, buffer.as_mut_ptr(), 32u32, &mut errors[3]));
    let values = [flag.to_string(), whole.to_string(), number.to_string(), written(&buffer)];
    let mut values = values.into_iter();
    errors.map(|error| (error, values.next().unwrap()))
}

#[test]
fn settings_are_read_and_changed() {
    let library = Library::load();
    let _test = TestRuntime::start();
    let tool = library.start(BACKGROUND).unwrap();
    let values = |bool: &str, int: &str, float: &str, text: &str| [bool, int, float, text].map(|value| (0, value.to_owned()));
    for form in Form::BOTH {
        for version in ["IVRSettings_002", "IVRSettings_003"] {
            let settings = tool.interface(version, form);
            let none = std::ptr::null_mut::<i32>();
            let (section, key) = (c"driver_x", c"value");
            assert_eq!(all(&settings, section, key), [(5, "false"), (5, "0"), (5, "0"), (5, "")].map(|(code, v)| (code, v.to_owned())));
            let mut error = -1i32;
            call!(settings, SetFloat(section.as_ptr(), key.as_ptr(), 1.5f32, &mut error));
            assert_eq!((error, all(&settings, section, key)), (0, values("true", "1", "1.5", "1.500000")));
            call!(settings, SetBool(section.as_ptr(), key.as_ptr(), false, none));
            assert_eq!(all(&settings, section, key), values("false", "0", "0", "0"));
            call!(settings, SetInt32(section.as_ptr(), key.as_ptr(), 255i32, none));
            assert_eq!(all(&settings, section, key), values("true", "255", "255", "255"));
            call!(settings, SetString(section.as_ptr(), key.as_ptr(), c"Grüße".as_ptr(), none));
            assert_eq!(all(&settings, section, key)[3], (0, "Grüße".into()));
            let mut short = [7u8; 4];
            call!(settings, GetString(section.as_ptr(), key.as_ptr(), short.as_mut_ptr(), 3u32, &mut error));
            assert_eq!((error, short[0], short[3]), (5, 0, 7), "a buffer that is too small");

            call!(settings, RemoveKeyInSection(section.as_ptr(), key.as_ptr(), &mut error));
            assert_eq!((error, all(&settings, section, key)[0].0), (0, 5));
            call!(settings, SetInt32(section.as_ptr(), key.as_ptr(), 1i32, none));
            call!(settings, RemoveSection(section.as_ptr(), none));
            assert_eq!(all(&settings, section, key)[0].0, 5);
            assert_eq!(text(call!(settings, GetSettingsErrorNameFromEnum(5i32) -> *const c_char)), "VRSettingsError_UnsetSettingHasNoDefault");
            assert_eq!(all(&settings, c"", c"")[0].0, 5);
            call!(settings, GetString(std::ptr::null::<c_char>(), std::ptr::null::<c_char>(), short.as_mut_ptr(), 4u32, none));
        }
    }

    // The first version asks with what to answer when nothing is set.
    let old = tool.object("IVRSettings_001");
    let (s, k) = (c"mine".as_ptr(), c"missing".as_ptr());
    let (mut error, mut buffer) = (0i32, [7u8; 16]);
    assert!(call!(old, GetBool(s, k, true, &mut error) -> bool));
    assert_eq!((error, call!(old, GetInt32(s, k, 42i32, &mut error) -> i32)), (5, 42));
    assert_eq!(call!(old, GetFloat(s, k, 0.25f32, &mut error) -> f32), 0.25);
    call!(old, GetString(s, k, buffer.as_mut_ptr(), 16u32, c"default".as_ptr(), &mut error));
    assert_eq!(written(&buffer), "default");
    call!(old, SetInt32(s, k, 7i32, &mut error));
    assert_eq!((call!(old, GetInt32(s, k, 42i32, &mut error) -> i32), error), (7, 0));
    assert!(call!(old, Sync(true, &mut error) -> bool));
}

#[test]
fn programs_hear_of_changed_settings() {
    let library = Library::load();
    let _test = TestRuntime::start();
    let tool = library.start(BACKGROUND).unwrap();
    let (settings, system) = (tool.object("IVRSettings_003"), tool.object("IVRSystem_022"));
    call!(settings, SetBool(c"steamvr".as_ptr(), c"motionSmoothing".as_ptr(), true, std::ptr::null_mut::<i32>()));
    let mut kinds = Vec::new();
    let mut event = Event::default();
    while call!(system, PollNextEvent(&mut event, size_of::<Event>() as u32) -> bool) {
        kinds.push(event.kind);
    }
    assert!(kinds.contains(&857), "{kinds:?}");
}

fn property(applications: &Interface, key: &CStr, id: i32) -> (i32, u32, String) {
    let (mut error, mut buffer) = (-1i32, [7u8; 300]);
    let size = call!(applications, GetApplicationPropertyString(key.as_ptr(), id, buffer.as_mut_ptr(), 300u32, &mut error) -> u32);
    (error, size, written(&buffer))
}

fn music() -> RegisteredApplication {
    RegisteredApplication {
        key: "tool.music".into(),
        name: "Music".into(),
        manifest: r"C:\Music\app.vrmanifest".into(),
        binary: r"C:\Music\music.exe".into(),
        working_directory: r"C:\Music".into(),
        dashboard_overlay: true,
        last_launch: 1_700_000_000,
        ..Default::default()
    }
}

#[test]
fn applications_are_listed() {
    let library = Library::load();
    let test = TestRuntime::start();
    let template = RegisteredApplication { key: "theater".into(), name: "Theater".into(), template: true, hidden: true, ..Default::default() };
    test.set_applications(vec![music(), template]);
    let game = library.start(SCENE).unwrap();
    let pid = std::process::id();
    for form in Form::BOTH {
        let applications = game.interface("IVRApplications_008", form);
        // The two, and this program, which isn't registered.
        assert_eq!(call!(applications, GetApplicationCount() -> u32), 3);
        let key = |index: u32, room: u32| {
            let mut buffer = [7u8; 128];
            let code = call!(applications, GetApplicationKeyByIndex(index, buffer.as_mut_ptr(), room) -> i32);
            (code, written(&buffer))
        };
        assert_eq!((key(0, 128), key(1, 128)), ((0, "tool.music".into()), (0, "theater".into())));
        assert_eq!((key(0, 3), key(3, 128)), ((200, String::new()), (103, String::new())));
        let mut buffer = [7u8; 128];
        assert_eq!(call!(applications, GetApplicationKeyByProcessId(pid, buffer.as_mut_ptr(), 128u32) -> i32), 0);
        let own = written(&buffer);
        assert_eq!(key(2, 128), (0, own.clone()));
        assert_eq!(call!(applications, GetApplicationKeyByProcessId(4u32, buffer.as_mut_ptr(), 128u32) -> i32), 104);
        let own = std::ffi::CString::new(own).unwrap();
        assert_eq!(call!(applications, GetApplicationProcessId(own.as_ptr()) -> u32), pid);
        assert_eq!(property(&applications, &own, 13).2, std::env::current_exe().unwrap().to_string_lossy());

        assert!(call!(applications, IsApplicationInstalled(c"tool.music".as_ptr()) -> bool));
        assert!(!call!(applications, IsApplicationInstalled(c"nonsense".as_ptr()) -> bool));
        assert_eq!(property(&applications, c"tool.music", 0), (0, 6, "Music".into()));
        assert_eq!(property(&applications, c"tool.music", 11), (0, 7, "binary".into()));
        assert_eq!(property(&applications, c"tool.music", 52), (201, 1, String::new()));
        assert_eq!(property(&applications, c"tool.music", 99), (202, 1, String::new()));
        assert_eq!(property(&applications, c"nonsense", 0), (104, 1, String::new()));
        let mut error = -1i32;
        assert!(call!(applications, GetApplicationPropertyBool(c"tool.music".as_ptr(), 60i32, &mut error) -> bool));
        assert_eq!(call!(applications, GetApplicationPropertyUint64(c"tool.music".as_ptr(), 70i32, &mut error) -> u64), 1_700_000_000);
        assert_eq!(error, 0);
        assert!(!call!(applications, GetApplicationPropertyBool(c"nonsense".as_ptr(), 60i32, &mut error) -> bool));
        assert_eq!(error, 104);

        let name = |code: i32| text(call!(applications, GetApplicationsErrorNameFromEnum(code) -> *const c_char));
        assert_eq!((name(0), name(101)), ("VRApplicationError_None".into(), "VRApplicationError_NoManifest".into()));
        // Files that programs open, which no application does.
        assert!(!call!(applications, GetDefaultApplicationForMimeType(c"vr/game_theater".as_ptr(), buffer.as_mut_ptr(), 128u32) -> bool));
        assert_eq!(call!(applications, GetApplicationsThatSupportMimeType(c"vr/x".as_ptr(), buffer.as_mut_ptr(), 128u32) -> u32), 0);
        assert_eq!(call!(applications, LaunchApplicationFromMimeType(c"vr/x".as_ptr(), c"".as_ptr()) -> i32), 102);
        assert_eq!(call!(applications, GetApplicationLaunchArguments(1u32, buffer.as_mut_ptr(), 128u32) -> u32), 0);
    }
}

#[test]
fn manifests_come_and_go() {
    let library = Library::load();
    let _test = TestRuntime::start();
    let tool = library.start(OVERLAY).unwrap();
    let applications = tool.object("IVRApplications_007");
    let installed = |key: &CStr| call!(applications, IsApplicationInstalled(key.as_ptr()) -> bool);
    assert!(!installed(c"my.tool"));
    assert_eq!(call!(applications, IdentifyApplication(0u32, c"my.tool".as_ptr()) -> i32), 104, "SteamVR wants the manifest first");
    assert_eq!(call!(applications, AddApplicationManifest(c"".as_ptr(), false) -> i32), 203);
    let manifest = if cfg!(windows) { c"C:\\tool\\my.tool.vrmanifest" } else { c"/tool/my.tool.vrmanifest" };
    assert_eq!(call!(applications, AddApplicationManifest(manifest.as_ptr(), false) -> i32), 0);
    assert!(installed(c"my.tool"));

    assert_eq!(call!(applications, IdentifyApplication(0u32, c"my.tool".as_ptr()) -> i32), 0);
    let mut buffer = [0u8; 64];
    let pid = std::process::id();
    assert_eq!(call!(applications, GetApplicationKeyByProcessId(pid, buffer.as_mut_ptr(), 64u32) -> i32), 0);
    assert_eq!((written(&buffer).as_str(), call!(applications, GetApplicationProcessId(c"my.tool".as_ptr()) -> u32)), ("my.tool", pid));
    assert_eq!(call!(applications, GetApplicationCount() -> u32), 1, "it is no stranger any more");

    let auto = || call!(applications, GetApplicationAutoLaunch(c"my.tool".as_ptr()) -> bool);
    assert!(!auto());
    assert_eq!(call!(applications, SetApplicationAutoLaunch(c"my.tool".as_ptr(), true) -> i32), 0);
    assert!(auto());
    assert_eq!(call!(applications, SetApplicationAutoLaunch(c"nonsense".as_ptr(), true) -> i32), 104);
    assert_eq!(call!(applications, RemoveApplicationManifest(manifest.as_ptr()) -> i32), 0);
    assert!(!auto());
}

#[repr(C)]
struct Override {
    key: *const c_char,
    value: *const c_char,
}

#[test]
fn applications_are_started() {
    let library = Library::load();
    let test = TestRuntime::start();
    let template = RegisteredApplication { key: "theater".into(), template: true, ..Default::default() };
    let game = RegisteredApplication { key: "steam.app.42".into(), url: "steam://launch/42/VR".into(), ..Default::default() };
    let running = RegisteredApplication { key: "running".into(), pid: Some(4), ..Default::default() };
    test.set_applications(vec![music(), template, game, running]);
    let tool = library.start(BACKGROUND).unwrap();
    let applications = tool.object("IVRApplications_008");
    let launch = |key: &CStr| call!(applications, LaunchApplication(key.as_ptr()) -> i32);
    let check = |key: &CStr| call!(applications, PerformApplicationPrelaunchCheck(key.as_ptr()) -> i32);
    for (key, code) in [(c"steam.app.42", 0), (c"theater", 114), (c"running", 106), (c"nonsense", 104)] {
        assert_eq!((check(key), launch(key)), (code, code), "{key:?}");
    }
    let overlay = |key: &CStr| call!(applications, LaunchDashboardOverlay(key.as_ptr()) -> i32);
    assert_eq!((overlay(c"tool.music"), overlay(c"steam.app.42")), (0, 108));
    let pairs = [Override { key: c"arguments".as_ptr(), value: c"-movie \"a b\"".as_ptr() }, Override { key: c"name".as_ptr(), value: std::ptr::null() }];
    let make = |template: &CStr, key: &CStr| {
        call!(applications, LaunchTemplateApplication(template.as_ptr(), key.as_ptr(), pairs.as_ptr(), 2u32) -> i32)
    };
    assert_eq!((make(c"theater", c"theater.film"), make(c"steam.app.42", c"x"), make(c"theater", c"")), (0, 108, 203));
    assert!(!call!(applications, CancelApplicationLaunch(c"steam.app.42".as_ptr()) -> bool));

    let launches = test.launches();
    assert_eq!(launches.iter().map(|launch| launch.key.as_str()).collect::<Vec<_>>(), ["steam.app.42", "tool.music", "theater"]);
    assert_eq!(launches[2].instance.as_deref(), Some("theater.film"));
    let pair = |a: &str, b: &str| (a.to_owned(), b.to_owned());
    assert_eq!(launches[2].overrides, [pair("arguments", "-movie \"a b\""), pair("name", "")]);
}

/// The process that `LaunchInternalProcess` starts below: it tells what it
/// was given through the name of a file.
#[test]
fn a_program_can_go_on_in_another_process() {
    let library = Library::load();
    let _test = TestRuntime::start();
    let launcher = library.start(OVERLAY).unwrap();
    let applications = launcher.object("IVRApplications_008");
    let start = |binary: &CStr, arguments: &CStr| {
        call!(applications, LaunchInternalProcess(binary.as_ptr(), arguments.as_ptr(), c"".as_ptr()) -> i32)
    };
    assert_eq!(start(if cfg!(windows) { c"C:\\nowhere\\nothing.exe" } else { c"/nowhere/nothing" }, c""), 109);
    assert_eq!(start(c"", c""), 203);

    let folder = std::env::temp_dir().join(format!("openvrx-internal-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    let file = folder.join("key.txt");
    let (shell, arguments) = if cfg!(windows) {
        (std::env::var("ComSpec").unwrap(), format!("/d /c echo %OPENVRX_APP_KEY%> \"{}\"", file.display()))
    } else {
        ("/bin/sh".to_owned(), format!("-c 'echo $OPENVRX_APP_KEY > \"{}\"'", file.display()))
    };
    let arguments = std::ffi::CString::new(arguments).unwrap();
    let shell = std::ffi::CString::new(shell).unwrap();
    assert_eq!(start(&shell, &arguments), 0);
    let written_key = || std::fs::read_to_string(&file).unwrap_or_default().trim().to_owned();
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while written_key().is_empty() && std::time::Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    let mut buffer = [0u8; 128];
    assert_eq!(call!(applications, GetApplicationKeyByProcessId(std::process::id(), buffer.as_mut_ptr(), 128u32) -> i32), 0);
    assert_eq!(written_key(), written(&buffer));
    std::fs::remove_file(&file).unwrap();
    std::fs::remove_dir(&folder).unwrap();

    // A process that is there already belongs to it too.
    assert_eq!(call!(applications, RegisterSubprocess(std::process::id()) -> i32), 0);
}

#[test]
fn the_running_game_is_known() {
    let library = Library::load();
    let _test = TestRuntime::start();
    {
        let tool = library.start(BACKGROUND).unwrap();
        let applications = tool.object("IVRApplications_007");
        assert_eq!(call!(applications, GetSceneApplicationState() -> i32), 0);
        assert_eq!(call!(applications, GetCurrentSceneProcessId() -> u32), 0);
    }
    let game = library.start(SCENE).unwrap();
    let applications = game.object("IVRApplications_007");
    assert_eq!(call!(applications, GetSceneApplicationState() -> i32), 1, "it hasn't drawn anything yet");
    assert_eq!(call!(applications, GetCurrentSceneProcessId() -> u32), std::process::id());
    let mut buffer = [7u8; 128];
    assert_eq!(call!(applications, GetStartingApplication(buffer.as_mut_ptr(), 128u32) -> i32), 0);
    assert!(!written(&buffer).is_empty());
    let compositor = game.object("IVRCompositor_028");
    let nothing = std::ptr::null_mut::<c_void>();
    assert_eq!(call!(compositor, WaitGetPoses(nothing, 0u32, nothing, 0u32) -> i32), 0);
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(call!(applications, GetSceneApplicationState() -> i32), 3);
    assert_eq!(call!(game.object("IVRApplications_006"), GetTransitionState() -> i32), 0);
    let name = text(call!(applications, GetSceneApplicationStateNameFromEnum(3i32) -> *const c_char));
    assert_eq!(name, "EVRSceneApplicationState_Running");
}

#[test]
fn the_display_is_described() {
    let library = Library::load();
    let test = TestRuntime::start();
    let game = library.start(SCENE).unwrap();
    for form in Form::BOTH {
        let display = game.interface("IVRExtendedDisplay_001", form);
        let (mut x, mut y, mut width, mut height) = (9i32, 9i32, 9u32, 9u32);
        call!(display, GetWindowBounds(&mut x, &mut y, &mut width, &mut height));
        assert_eq!([x, y, width as i32, height as i32], [0, 0, 2160, 1200]);
        call!(display, GetEyeOutputViewport(1i32, &mut x, &mut y, &mut width, &mut height));
        assert_eq!([x, y, width as i32, height as i32], [1080, 0, 1080, 1200]);
        let (mut adapter, mut output) = (9i32, 9i32);
        call!(display, GetDXGIOutputInfo(&mut adapter, &mut output));
        assert!((0..9).contains(&adapter) && output == -1, "{adapter} {output}");
    }
    let view = game.object("IVRHeadsetView_001");
    let (mut width, mut height) = (9u32, 9u32);
    call!(view, SetHeadsetViewSize(640u32, 480u32));
    call!(view, GetHeadsetViewSize(&mut width, &mut height));
    assert_eq!((width, height), (0, 0), "there is no such picture");
    assert_eq!(call!(view, GetHeadsetViewAspectRatio() -> f32), 1.8);
    drop(test);
}

#[test]
fn drivers_are_listed() {
    let library = Library::load();
    let test = TestRuntime::start();
    let folder = std::env::temp_dir().join(format!("openvrx-driver-{}", std::process::id()));
    std::fs::create_dir_all(folder.join("resources/icons")).unwrap();
    std::fs::write(folder.join("resources/icons/ready.png"), b"a picture").unwrap();
    let driver = |name: &str, enabled| InstalledDriver { name: name.into(), folder: folder.to_string_lossy().into_owned(), enabled };
    test.set_drivers(vec![driver("htc", true), driver("oasis", false)]);
    let tool = library.start(BACKGROUND).unwrap();
    for form in Form::BOTH {
        let manager = tool.interface("IVRDriverManager_001", form);
        let mut buffer = [7u8; 64];
        assert_eq!(call!(manager, GetDriverCount() -> u32), 2);
        assert_eq!(call!(manager, GetDriverName(1u32, buffer.as_mut_ptr(), 64u32) -> u32), 6);
        assert_eq!(written(&buffer), "oasis");
        assert_eq!(call!(manager, GetDriverName(2u32, buffer.as_mut_ptr(), 64u32) -> u32), 0);
        assert_eq!([0u32, 1, 2].map(|index| call!(manager, IsEnabled(index) -> bool)), [true, false, false]);

        let resources = tool.interface("IVRResources_001", form);
        let mut path = [7u8; 400];
        let name = c"{htc}/icons/ready.png".as_ptr();
        let size = call!(resources, GetResourceFullPath(name, c"".as_ptr(), path.as_mut_ptr(), 400u32) -> u32);
        let path = written(&path);
        assert_eq!((path.len() + 1, std::fs::read(&path).unwrap().as_slice()), (size as usize, b"a picture".as_slice()));
        assert_eq!(call!(resources, LoadSharedResource(name, std::ptr::null_mut::<u8>(), 0u32) -> u32), 9);
        assert_eq!(call!(resources, LoadSharedResource(name, buffer.as_mut_ptr(), 64u32) -> u32), 9);
        assert_eq!(&buffer[..9], b"a picture");
        assert_eq!(call!(resources, LoadSharedResource(c"{htc}/nothing".as_ptr(), buffer.as_mut_ptr(), 64u32) -> u32), 0);
        assert_eq!(call!(resources, GetResourceFullPath(c"{x}/y".as_ptr(), c"".as_ptr(), buffer.as_mut_ptr(), 64u32) -> u32), 6);
        assert_eq!(written(&buffer), "{x}/y");
    }
    std::fs::remove_dir_all(&folder).unwrap();
}

#[test]
fn drivers_can_be_asked() {
    let library = Library::load();
    let _test = TestRuntime::start();
    let tool = library.start(BACKGROUND).unwrap();
    for interface in [tool.object("IVRSystem_019"), tool.object("IVRDebug_001"), tool.table("IVRDebug_001")] {
        let mut buffer = [7u8; 32];
        let ask = |device: u32, out: &mut [u8], room: u32| {
            call!(interface, DriverDebugRequest(device, c"hello".as_ptr(), out.as_mut_ptr(), room) -> u32)
        };
        assert_eq!((ask(HEADSET, &mut buffer, 32), written(&buffer)), (16, "you said: hello".into()));
        assert_eq!((ask(HEADSET, &mut buffer, 9), written(&buffer)), (16, "you said".into()), "cut off");
        assert_eq!((ask(LEFT, &mut buffer, 32), written(&buffer)), (1, String::new()));
        assert_eq!(ask(NO_DEVICE, &mut buffer, 32), 1);
    }
    let debug = tool.object("IVRDebug_001");
    let mut handle = 0u64;
    assert_eq!(call!(debug, EmitVrProfilerEvent(c"now".as_ptr()) -> i32), 0);
    assert_eq!(call!(debug, BeginVrProfilerEvent(&mut handle) -> i32), 0);
    assert_eq!((handle != 0, call!(debug, FinishVrProfilerEvent(handle, c"loading".as_ptr()) -> i32)), (true, 0));
}

#[repr(C)]
#[derive(Clone, Copy)]
struct PropertyRead {
    id: i32,
    buffer: *mut c_void,
    room: u32,
    tag: u32,
    needed: u32,
    error: i32,
}

#[test]
fn properties_are_read_together() {
    let library = Library::load();
    let _test = TestRuntime::start();
    let tool = library.start(BACKGROUND).unwrap();
    let properties = tool.object("IVRProperties_001");
    let container = call!(properties, TrackedDeviceToPropertyContainer(HEADSET) -> u64);
    assert_ne!(container, 0);
    assert_eq!(call!(properties, TrackedDeviceToPropertyContainer(40u32) -> u64), 0);
    let (mut serial, mut class, mut short) = ([7u8; 32], 0i32, [7u8; 2]);
    let read = |id: i32, buffer: *mut c_void, room: u32| PropertyRead { id, buffer, room, tag: 0, needed: 0, error: -1 };
    let mut batch = [
        read(1002, serial.as_mut_ptr().cast(), 32),
        read(1029, (&raw mut class).cast(), 4),
        read(1002, short.as_mut_ptr().cast(), 2),
        read(9999, serial.as_mut_ptr().cast(), 0),
    ];
    assert_eq!(call!(properties, ReadPropertyBatch(container, batch.as_mut_ptr(), 2u32) -> i32), 0);
    assert_eq!((written(&serial).as_str(), batch[0].tag, batch[0].needed, class), ("TEST-HMD", 5, 9, 1));
    assert_eq!(call!(properties, ReadPropertyBatch(container, batch.as_mut_ptr(), 4u32) -> i32), 3, "the first error");
    assert_eq!((batch[2].error, batch[2].needed, batch[3].error), (3, 9, 4));
    assert_eq!(call!(properties, ReadPropertyBatch(0u64, batch.as_mut_ptr(), 1u32) -> i32), 15);
    assert_eq!(call!(properties, WritePropertyBatch(container, batch.as_mut_ptr(), 1u32) -> i32), 10);
    assert_eq!(text(call!(properties, GetPropErrorNameFromEnum(3i32) -> *const c_char)), "TrackedProp_BufferTooSmall");
}

#[test]
fn no_headset_has_cameras() {
    let library = Library::load();
    let _test = TestRuntime::start();
    let game = library.start(SCENE).unwrap();
    for version in ["IVRTrackedCamera_003", "IVRTrackedCamera_006"] {
        let camera = game.object(version);
        let mut has = true;
        assert_eq!(call!(camera, HasCamera(0u32, &mut has) -> i32), 0);
        assert!(!has);
        let mut handle = 0u64;
        assert_eq!(call!(camera, AcquireVideoStreamingService(0u32, &mut handle) -> i32), 105);
        assert_eq!(text(call!(camera, GetCameraErrorNameFromEnum(105i32) -> *const c_char)), "VRTrackedCameraError_NotSupportedForThisDevice");
    }
    let anchors = game.object("IVRSpatialAnchors_001");
    let mut anchor = 0u32;
    assert_eq!(call!(anchors, CreateSpatialAnchorFromDescriptor(c"x".as_ptr(), &mut anchor) -> i32), 1);
}

/// Interfaces that parts of SteamVR use among themselves.  Programs that try
/// them have to get along without.
#[test]
fn some_interfaces_are_not_there() {
    let library = Library::load();
    let _test = TestRuntime::start();
    let tool = library.start(BACKGROUND).unwrap();
    for name in ["IVRIOBuffer_002", "IVRPaths_001", "IVRBlockQueue_005", "IVRIPCResourceManagerClient_002", "IVRControlPanel_006"] {
        assert_eq!(tool.get(name), Err(105), "{name}");
    }
}

/// Where no SteamVR is installed there are no models, but every question gets
/// an answer.
#[test]
fn a_model_that_nobody_has_is_reported() {
    let library = Library::load();
    let _test = TestRuntime::start();
    let game = library.start(SCENE).unwrap();
    for version in ["IVRRenderModels_005", "IVRRenderModels_006"] {
        let models = game.object(version);
        let (name, mut model) = (c"no such model", std::ptr::null_mut::<c_void>());
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
        let error = loop {
            let error = call!(models, LoadRenderModel_Async(name.as_ptr(), &mut model) -> i32);
            if error != 100 {
                break error;
            }
            assert!(std::time::Instant::now() < deadline);
            std::thread::sleep(std::time::Duration::from_millis(2));
        };
        assert_eq!((error, model), (301, std::ptr::null_mut()));
        assert_eq!(call!(models, LoadTexture_Async(-1i32, &mut model) -> i32), 300);
        call!(models, FreeRenderModel(std::ptr::null_mut::<c_void>()));
        assert_eq!(call!(models, GetComponentCount(name.as_ptr()) -> u32), 0);
        let mut state = [7.0f32; 25];
        let nothing = std::ptr::null::<c_void>();
        assert!(!call!(models, GetComponentState(name.as_ptr(), c"tip".as_ptr(), nothing, nothing, state.as_mut_ptr()) -> bool));
        assert_eq!((&state[..5], state[24].to_bits()), (&[1.0, 0.0, 0.0, 0.0, 0.0][..], 0));
        assert_eq!(text(call!(models, GetRenderModelErrorNameFromEnum(301i32) -> *const c_char)), "VRRenderModelError_InvalidModel (301)");
        let count = call!(models, GetRenderModelCount() -> u32);
        let mut room = [9u8; 300];
        assert_eq!(call!(models, GetRenderModelName(count, room.as_mut_ptr(), 300u32) -> u32), 0);
    }
}

/// Every test here loads the library first, which chooses the folder.  On Linux
/// a test runtime would choose one too, and take it away again at its end.
#[test]
fn the_logs_of_these_tests_stay_out_of_the_users_folder() {
    let library = Library::load();
    let _test = TestRuntime::start();
    let _program = library.start(BACKGROUND).unwrap();
    let mut log = openvrx_core::logging::app_log_dir().join(std::env::current_exe().unwrap().file_stem().unwrap());
    log.as_mut_os_string().push(".log");
    assert!(log.is_file(), "{log:?}");
    let users = if cfg!(windows) {
        std::env::var_os("LOCALAPPDATA").map(|folder| std::path::PathBuf::from(folder).join("OpenVRX"))
    } else {
        std::env::var_os("HOME").map(std::path::PathBuf::from)
    };
    assert!(users.is_some_and(|users| !log.starts_with(users)), "{log:?}");
}
