//! A driver that a C++ compiler made.
//!
//! The test driver in `examples` is written in Rust, like the host: where both
//! are wrong about how C++ passes an object or a structure, nobody notices.
//! `tests/cpp/driver.cpp` is made with `g++` when the test runs.  Windows is
//! left out: the drivers there have shown for a long time that it's right.
#![cfg(target_os = "linux")]

mod common;

use std::ffi::c_void;
use std::mem::offset_of;
use std::path::Path;
use std::process::Command;
use std::sync::mpsc;

use common::{assert_near, library, wait_until, Place, Started};
use openvrx_core::components::HapticEvent;
use openvrx_core::display::PixelRect;
use openvrx_core::TrackingResult;
use openvrx_drivers::openvr::{returned, types::*, Pointer};
use openvrx_drivers::{DriverPlaces, DriverState, HostEvent, HostOptions};

/// Make a library out of a file in `tests/cpp`.  `false` without a compiler.
fn compile(source: &str, to: &Path, more: &[&str]) -> bool {
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/cpp").join(source);
    std::fs::create_dir_all(to.parent().unwrap()).unwrap();
    let mut command = Command::new("g++");
    command.args(["-std=c++17", "-O2", "-Wall", "-Wextra", "-fPIC", "-shared", "-pthread", "-fvisibility=hidden"]);
    match command.arg("-o").arg(to).arg(source).args(more).output() {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            eprintln!("skipped: there is no g++ here to make the driver with");
            false
        }
        Err(error) => panic!("g++ can't be started: {error}"),
        Ok(output) => {
            assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
            true
        }
    }
}

/// A size or place in the driver's words, and what it is here.
macro_rules! layouts {
    ($($theirs:literal is $ours:ty { $($field:literal is $own:ident),* $(,)? })*) => {
        vec![$(
            (format!("size {}", $theirs), size_of::<$ours>()),
            $((format!("place {} {}", $theirs, $field), offset_of!($ours, $own)),)*
        )*]
    };
}

#[test]
fn a_driver_in_cpp_and_the_host_understand_each_other() {
    let place = Place::new("a_driver_in_cpp_and_the_host_understand_each_other");
    let file = place.install_without_library("cpp", "").join(library("cpp"));
    if !compile("driver.cpp", &file, &[]) {
        return;
    }
    let started = place.start();
    started.run("cpp");
    let (headset, controller) = (started.device("cpp-headset"), started.device("cpp-controller"));

    let log = started.log("cpp");
    let expected = layouts! {
        "Pose" is DriverPose {
            "worldFromDriver" is world_from_driver_rotation, "driverFromHead" is driver_from_head_rotation, "position" is position,
            "rotation" is rotation, "angularAcceleration" is angular_acceleration, "result" is result, "valid" is pose_is_valid,
            "connected" is device_is_connected,
        }
        "TrackedPose" is TrackedDevicePose { "velocity" is velocity, "result" is result, "connected" is device_is_connected }
        "EventData" is EventData {}
        "Event" is Event { "device" is device, "age" is age_seconds, "data" is data }
        "Distortion" is DistortionCoordinates { "blue" is blue }
        "Rectangle" is Rect2 { "bottomRight" is bottom_right }
        "Bone" is BoneTransform { "orientation" is orientation }
        "EyeGaze" is EyeGaze { "origin" is origin, "target" is target }
        "PropertyRead" is PropertyRead { "buffer" is buffer, "error" is error }
        "PropertyWrite" is PropertyWrite { "buffer" is buffer, "error" is error }
        "PathRead" is PathRead { "name" is name }
        "PathWrite" is PathWrite { "buffer" is buffer, "name" is name, "changed" is value_changed }
        "TextureSetDescription" is SwapTextureSetDesc {}
        "TextureSet" is SwapTextureSet { "flags" is flags }
        "Layer" is LayerEye007 { "headPose" is head_pose }
        "Layer9" is LayerEye009 { "prediction" is prediction_seconds }
        "Throttling" is Throttling {}
        "FrameTiming" is DirectModeFrameTiming {}
        "Picture" is PresentInfo { "frame" is frame_id, "when" is vsync_time_seconds }
    };
    let expected: Vec<String> = expected.into_iter().map(|(what, bytes)| format!("{what} {bytes}")).collect();
    let theirs: Vec<&String> = log.iter().filter(|line| line.starts_with("size ") || line.starts_with("place ")).collect();
    assert_eq!(theirs, expected.iter().collect::<Vec<_>>());

    // The display, whose functions belong to the middle of an object.
    wait_until("the headset has a display", || headset.display().is_some());
    let geometry = headset.display().unwrap().geometry();
    assert_eq!(geometry.window, PixelRect { x: -7, y: 8, width: 2000, height: 1000 });
    assert_eq!((geometry.on_desktop, geometry.real, geometry.refresh_hz), (false, true, 72.0));
    assert_eq!(geometry.recommended_size, [1234, 1357]);
    let [left, right] = &geometry.eyes;
    assert_eq!(right.viewport, PixelRect { x: 1000, y: 0, width: 1000, height: 1000 });
    assert_near(left.fov.to_openvr_raw(), [-1.2, 0.9, -1.1, 1.0]);
    // Matrices as arguments.
    assert_near(left.eye_to_head.map(|row| row[3]), [-0.031, 0.002, 0.003]);
    assert_near(right.eye_to_head.map(|row| row[3]), [0.034, 0.005, 0.006]);
    assert_eq!(left.hidden_area, [[0.0, 1.0], [0.25, 1.0], [0.0, 0.75]]);
    assert_eq!(right.hidden_area, [[0.0, 1.0], [0.5, 1.0], [0.0, 0.5]]);
    // A structure that is returned.
    let point = right.distortion.at([0.5, 0.25]);
    assert_near(point.red, [0.625, 0.25]);
    assert_near(point.green, [0.6, 0.2375]);
    assert_near(point.blue, [0.575, 0.225]);

    // Poses, and the other structure that is returned.
    wait_until("there are poses", || [&headset, &controller].iter().all(|device| device.pose().result == TrackingResult::Valid));
    assert_near(headset.pose().position.to_array(), [0.25, 1.75, -0.5]);
    let pose = controller.pose();
    assert_near(pose.position.to_array(), [1.0, 2.0, 3.0]);
    assert_near(pose.linear_velocity.to_array(), [0.0, 0.5, 0.0]);
    // SAFETY: the library is loaded already and stays; the function has no
    // arguments, and its object lives as long as the library.
    let pose = unsafe {
        let library = libloading::Library::new(&file).unwrap();
        let object = library.get::<unsafe extern "C" fn() -> *mut c_void>(b"ovx_controller\0").unwrap()();
        returned::pose(Pointer::new(object).unwrap())
    };
    assert_eq!((pose.position, pose.velocity, pose.angular_velocity), ([1.0, 2.0, 3.0], [0.0, 0.5, 0.0], [0.0, 0.0, 1.5]));
    assert_eq!((pose.result, pose.pose_is_valid, pose.will_drift_in_yaw, pose.device_is_connected), (200, 1, 0, 1));
    assert!((pose.rotation.y - std::f64::consts::FRAC_1_SQRT_2).abs() < 1e-12);

    // Inputs, and an event in each direction.
    let components = controller.components();
    assert_eq!(components.find("/input/a/click").unwrap().value(), 1.0);
    assert_eq!(components.find("/input/trigger/value").unwrap().value(), 0.75);
    assert_near(components.find("/pose/tip").unwrap().offset().unwrap().position, [0.01, 0.02, 0.03]);
    let data = started.events().into_iter().find_map(|event| match event {
        HostEvent::DeviceEvent { event: 10042, data, .. } => Some(data),
        _ => None,
    });
    let sent: Vec<u8> = (1..=6u8).flat_map(|n| [n * 0x11; 8]).collect();
    assert_eq!(data.unwrap().to_vec(), sent);
    let pulse = HapticEvent { duration_secs: 0.25, frequency_hz: 150.0, amplitude: 0.5 };
    assert!(started.host.provider("cpp").unwrap().trigger_haptic(controller.id(), None, pulse));
    let has = |line: &str| started.log("cpp").iter().any(|other| other == line);
    wait_until("the vibration arrives", || has("vibrate controller motor 0.25 150 0.5"));
    wait_until("the driver sees where its controller is", || has("seen at 1.0 2.0 3.0 result 200 valid 1 connected 1"));
    wait_until("VR is ready", || has("state 3"));

    assert_eq!(started.ask(&headset, "hello"), "hello, you say");
    started.host.shutdown();
    assert!(has("EnterStandby") && has("Cleanup"));
    started.assert_checked("cpp", 27);
}

/// The pictures would have to go to the driver, which isn't possible yet.
/// Everything else about the headset works.
#[test]
fn a_driver_that_shows_the_pictures_itself_is_told_apart() {
    for (name, component) in [("direct", "IVRDriverDirectModeComponent_009"), ("virtual", "IVRVirtualDisplay_002")] {
        let place = Place::new(&format!("a_driver_that_shows_the_pictures_itself_is_told_apart_{name}"));
        // The driver knows itself by the name "cpp".
        let file = place.install_without_library("cpp", "").join(library("cpp"));
        if !compile("driver.cpp", &file, &[&format!("-DSHOWS_ITSELF=\"{component}\"")]) {
            return;
        }
        let started = place.start();
        started.run("cpp");
        let headset = started.device("cpp-headset");
        wait_until("the driver's problem is told", || started.status("cpp").message.contains("isn't available on Linux yet"));
        assert_eq!(started.status("cpp").state, DriverState::Running);
        assert!(headset.display().is_some(), "programs run with it all the same");
        wait_until("it is tracked all the same", || headset.pose().result == TrackingResult::Valid);
        started.host.shutdown();
        started.assert_checked("cpp", 27);
    }
}

/// SteamVR's drivers need libraries from its `bin/linux64`, and Linux only
/// looks there when it was told so before the program started.
#[test]
fn what_a_driver_needs_is_found_in_steamvrs_folder() {
    let place = Place::new("what_a_driver_needs_is_found_in_steamvrs_folder");
    let steamvr = place.path().join("SteamVR");
    let programs = steamvr.join("bin/linux64");
    let file = place.install_without_library("cpp", "").join(library("cpp"));
    let helper = programs.join("libovx_helper.so");
    if !compile("helper.cpp", &helper, &["-Wl,-soname,libovx_helper.so"]) {
        return;
    }
    let folder = format!("-L{}", programs.display());
    assert!(compile("driver.cpp", &file, &["-DNEEDS_HELPER", &folder, "-lovx_helper"]));

    let aside = helper.with_extension("aside");
    std::fs::rename(&helper, &aside).unwrap();
    let (sender, events) = mpsc::channel();
    let options = HostOptions {
        places: DriverPlaces { steamvr: Some(steamvr), own: vec![place.path().join("drivers")], ..DriverPlaces::default() },
        data_dir: place.path().join("data"),
        events: Some(sender),
        crashes: Vec::new(),
    };
    let started = Started::new(options, events);
    started.add("cpp");
    started.wait_for("cpp", DriverState::Failed);
    assert_eq!(started.status("cpp").message, "its library needs another one that isn't installed (libovx_helper.so)");

    std::fs::rename(&aside, &helper).unwrap();
    assert!(started.runtime.rescan().is_empty());
    started.wait_for("cpp", DriverState::Running);
    assert!(started.log("cpp").iter().any(|line| line == "the helper says 4711"));
}

/// One that doesn't say its own name isn't recognized by Linux after it has
/// been loaded.  That isn't the same as one that is missing.
#[test]
fn a_needed_library_without_a_name_is_told_from_a_missing_one() {
    let place = Place::new("a_needed_library_without_a_name_is_told_from_a_missing_one");
    let file = place.install_without_library("cpp", "").join(library("cpp"));
    let beside = file.parent().unwrap().to_owned();
    // Another test in this process loads the other helper, name and all.
    if !compile("helper.cpp", &beside.join("libovx_nameless.so"), &[]) {
        return;
    }
    assert!(compile("driver.cpp", &file, &["-DNEEDS_HELPER", &format!("-L{}", beside.display()), "-lovx_nameless"]));
    let started = place.start();
    started.add("cpp");
    started.wait_for("cpp", DriverState::Failed);
    let message = started.status("cpp").message;
    let words = ["libovx_nameless.so", "LD_LIBRARY_PATH", beside.to_str().unwrap()];
    assert!(words.iter().all(|word| message.contains(word)), "{message}");
}
