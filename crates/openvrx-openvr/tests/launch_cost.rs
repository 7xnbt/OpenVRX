//! What OpenVRX costs a game while it starts: `VR_Init` and its steps, coming
//! back after leaving, and the calls that games make while they load.
//!
//! A measurement and no check, on this PC's graphics card:
//!
//! ```text
//! cargo test --release -p openvrx-openvr --test launch_cost -- --ignored --nocapture
//! ```

#![cfg(windows)] // It draws with Direct3D and asks Windows for its times.

#[macro_use]
mod common;

use std::ffi::{c_char, CString};
use std::time::{Duration, Instant};

use common::{Interface, Library, SCENE};
use openvrx_client::{AppIdentity, ConnectOptions, RuntimeLink};
use openvrx_compositor::gpu::{AdapterChoice, Gpu};
use openvrx_compositor::headless::Tickets;
use openvrx_core::display::{DistortionGrid, DistortionPoint};
use openvrx_core::properties::{id as prop, PropertyValue};
use openvrx_ipc::session::{AppApi, AppKind};
use openvrx_openvr::types::input::ActiveActionSet;
use openvrx_openvr::types::{Event, Texture, TextureBounds, TrackedPose};
use openvrx_sessions::testing::{wait_until, TestOptions, TestRuntime, HEADSET};
use windows::core::Interface as _;
use windows::Win32::Graphics::Direct3D11::{ID3D11Texture2D, D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE, D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_R8G8B8A8_UNORM_SRGB, DXGI_SAMPLE_DESC};

/// Cells of a lens correction as headsets have it.
const LENS_CELLS: u32 = 43;

fn ms(time: Duration) -> f64 {
    time.as_secs_f64() * 1e3
}

fn timed<T>(what: &str, work: impl FnOnce() -> T) -> T {
    let began = Instant::now();
    let result = work();
    println!("{what:<46} {:9.3} ms", ms(began.elapsed()));
    result
}

/// The median and the longest of many calls.
fn many(what: &str, mut call: impl FnMut()) {
    let mut times: Vec<Duration> = (0..200)
        .map(|_| {
            let began = Instant::now();
            call();
            began.elapsed()
        })
        .collect();
    times.sort();
    println!("{what:<46} {:9.4} ms, at most {:.4}", ms(times[100]), ms(times[199]));
}

fn runtime() -> TestRuntime {
    let test = TestRuntime::with(TestOptions { adapter: AdapterChoice::First, ..Default::default() });
    // The made-up headset has no lenses.  Real ones send thousands of points.
    test.display().change(|geometry| {
        for (side, eye) in geometry.eyes.iter_mut().enumerate() {
            eye.distortion = DistortionGrid::sample(LENS_CELLS, LENS_CELLS, |[u, v]| {
                let (x, y) = (u - 0.5, v - 0.5 + side as f32 * 0.01);
                let bent = |by: f32| [0.5 + x * (1.0 + by * (x * x + y * y)), 0.5 + y * (1.0 + by * (x * x + y * y))];
                DistortionPoint { red: bent(0.21), green: bent(0.23), blue: bent(0.26) }
            });
        }
    });
    wait_until("the display is noticed", || test.manager.sessions().is_empty());
    std::thread::sleep(Duration::from_millis(50));
    test
}

/// A list of actions with a binding for each, and its path.  The files stay
/// among the temporary ones.
fn many_actions() -> (std::path::PathBuf, CString) {
    let folder = std::env::temp_dir().join("openvrx-launch-cost");
    std::fs::create_dir_all(&folder).expect("a folder");
    let name = |number: u32| format!("/actions/main/in/action{number}");
    let actions: Vec<_> = (0..150).map(|n| serde_json::json!({"name": name(n), "type": "boolean"})).collect();
    let source = |n: u32| {
        let (hand, part) = (["left", "right"][n as usize % 2], ["trigger", "a", "b", "thumbstick"][n as usize / 2 % 4]);
        serde_json::json!({"path": format!("/user/hand/{hand}/input/{part}"), "mode": "button", "inputs": {"click": {"output": name(n)}}})
    };
    let binding = serde_json::json!({"controller_type": "knuckles", "bindings": {"/actions/main": {"sources": (0..150).map(source).collect::<Vec<_>>()}}});
    let manifest = serde_json::json!({"actions": actions, "default_bindings": [{"controller_type": "knuckles", "binding_url": "binding.json"}]});
    std::fs::write(folder.join("binding.json"), binding.to_string()).expect("a file");
    let path = folder.join("actions.json");
    std::fs::write(&path, manifest.to_string()).expect("a file");
    let text = CString::new(path.to_string_lossy().into_owned()).expect("no zero in it");
    (path, text)
}

/// A picture for one eye, as large as a first Vive asks for.
fn picture(gpu: &Gpu) -> ID3D11Texture2D {
    let description = D3D11_TEXTURE2D_DESC {
        Width: 1512,
        Height: 1680,
        MipLevels: 1,
        ArraySize: 1,
        Format: DXGI_FORMAT_R8G8B8A8_UNORM_SRGB,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Usage: D3D11_USAGE_DEFAULT,
        BindFlags: (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32,
        CPUAccessFlags: 0,
        MiscFlags: 0,
    };
    let mut texture = None;
    // SAFETY: plain COM call whose result is checked.
    unsafe { gpu.device.CreateTexture2D(&description, None, Some(&mut texture)) }.expect("a texture");
    texture.expect("a texture")
}

fn wait(compositor: &Interface) -> i32 {
    call!(compositor, WaitGetPoses(std::ptr::null_mut::<TrackedPose>(), 0u32, std::ptr::null_mut::<TrackedPose>(), 0u32) -> i32)
}

fn submit(compositor: &Interface, eye: i32, texture: &ID3D11Texture2D) -> i32 {
    let given = Texture { handle: texture.as_raw(), kind: 0, color_space: 0 };
    call!(compositor, Submit(eye, &given, &TextureBounds::default(), 0i32) -> i32)
}

/// The first pictures: textures are looked at, images are made and shared, and
/// with `foveated` Direct3D is prepared for coarser shading.
fn first_pictures(library: &Library, foveated: f32) {
    let mut options = TestOptions { adapter: AdapterChoice::First, ..Default::default() };
    options.config.compositor.fixed_foveated = foveated;
    let test = TestRuntime::with(options);
    let gpu = Gpu::new(AdapterChoice::First, true).expect("a graphics card");
    let eyes = [picture(&gpu), picture(&gpu)];
    let game = library.start(SCENE).expect("VR");
    let compositor = game.object("IVRCompositor_029");
    for round in ["first", "second", "third"] {
        assert_eq!(wait(&compositor), 0);
        for (eye, name) in ["left", "right"].into_iter().enumerate() {
            timed(&format!("{round} Submit, {name}"), || assert_eq!(submit(&compositor, eye as i32, &eyes[eye]), 0));
        }
    }
    // The compositor is stuck, while the game loads and after that.
    for (what, before) in [("a game that loads", Tickets::Hurried), ("a game that has started", Tickets::Steady)] {
        test.compositor.set_tickets(before);
        for _ in 0..10 {
            wait(&compositor);
        }
        test.compositor.set_tickets(Tickets::Missing);
        std::thread::sleep(Duration::from_millis(30));
        wait(&compositor);
        timed(&format!("no ticket, {what}"), || wait(&compositor));
    }
}

#[test]
#[ignore = "a measurement; run it with --release"]
fn what_starting_costs() {
    let library = Library::load();
    for foveated in [0.0, 1.0] {
        println!("-- the first pictures, fixed foveated rendering {foveated}");
        first_pictures(&library, foveated);
    }
    let test = runtime();

    println!("-- the steps of VR_Init, one by one");
    for round in 1..=2 {
        println!("round {round}");
        let options = ConnectOptions::application(AppIdentity::current(), false);
        let link = timed("connect", || RuntimeLink::connect(&options)).expect("the runtime");
        timed("the display", || link.wait_for_display(Duration::from_secs(1))).expect("a display");
        let session = timed("the session", || link.open_session(AppApi::OpenVr, AppKind::Scene, None)).expect("a session");
        timed("closing the session", || drop(session));
        drop(link);
        wait_until("it is gone", || test.manager.sessions().is_empty());
    }

    println!("-- VR_Init, leaving and coming back");
    for _ in 0..3 {
        let game = timed("VR_Init", || library.start(SCENE)).expect("VR");
        let compositor = timed("the interfaces", || {
            game.object("IVRSystem_026");
            game.object("IVRCompositor_029")
        });
        let mut poses = [TrackedPose::NONE; 64];
        timed("first WaitGetPoses", || {
            call!(compositor, WaitGetPoses(poses.as_mut_ptr(), 64u32, std::ptr::null_mut::<TrackedPose>(), 0u32) -> i32)
        });
        timed("VR_Shutdown", || drop(game));
    }

    println!("-- calls of a game that loads");
    let game = library.start(SCENE).expect("VR");
    let files = many_actions();
    let input = game.object("IVRInput_010");
    timed("SetActionManifestPath, 150 actions", || call!(input, SetActionManifestPath(files.1.as_ptr()) -> i32));
    let mut set = ActiveActionSet::default();
    call!(input, GetActionSetHandle(c"/actions/main".as_ptr(), &mut set.set) -> i32);
    timed("UpdateActionState, the first time", || {
        call!(input, UpdateActionState(&mut set, size_of::<ActiveActionSet>() as u32, 1u32) -> i32)
    });
    many("UpdateActionState", || {
        call!(input, UpdateActionState(&mut set, size_of::<ActiveActionSet>() as u32, 1u32) -> i32);
    });
    let system = game.object("IVRSystem_026");
    let settings = game.object("IVRSettings_003");
    let overlay = game.object("IVROverlay_028");
    let mut error = 0i32;
    let none = std::ptr::null_mut::<i32>();
    many("a setting", || {
        call!(settings, GetFloat(c"steamvr".as_ptr(), c"supersampleScale".as_ptr(), &mut error) -> f32);
    });
    let mut text = [0u8; 256];
    timed("a property, the first time", || {
        call!(system, GetStringTrackedDeviceProperty(0u32, 1000i32, text.as_mut_ptr().cast::<c_char>(), 256u32, none) -> u32)
    });
    many("a property", || {
        call!(system, GetStringTrackedDeviceProperty(0u32, 1000i32, text.as_mut_ptr().cast::<c_char>(), 256u32, none) -> u32);
    });
    let mut event = Event::default();
    many("PollNextEvent", || {
        call!(system, PollNextEvent(&mut event, size_of::<Event>() as u32) -> bool);
    });
    let mut size = [0u32; 2];
    let [width, height] = &mut size;
    many("the size to draw", || {
        call!(system, GetRecommendedRenderTargetSize(&mut *width, &mut *height));
    });
    // A driver writes a property of the headset now and then; the next call
    // that needs the display is the one that pays.
    let mut round = 0;
    let mut times: Vec<Duration> = (0..15)
        .map(|_| {
            round += 1;
            test.set_property(HEADSET, prop::DISPLAY_FREQUENCY, PropertyValue::float(80.0 + round as f32));
            std::thread::sleep(Duration::from_millis(130));
            let began = Instant::now();
            call!(system, GetRecommendedRenderTargetSize(&mut *width, &mut *height));
            began.elapsed()
        })
        .collect();
    times.sort();
    println!("{:<46} {:9.4} ms, at most {:.4}", "the size, after a property has changed", ms(times[7]), ms(times[14]));
    let mut handle = 0u64;
    many("FindOverlay", || {
        call!(overlay, FindOverlay(c"nobody.has.this".as_ptr(), &mut handle) -> i32);
    });
    timed("CreateOverlay", || call!(overlay, CreateOverlay(c"test.cost".as_ptr(), c"Cost".as_ptr(), &mut handle) -> i32));
    many("SetOverlayWidthInMeters, always another", || {
        round += 1;
        call!(overlay, SetOverlayWidthInMeters(handle, round as f32 / 100.0) -> i32);
    });
    many("SetOverlayWidthInMeters, always the same", || {
        call!(overlay, SetOverlayWidthInMeters(handle, 1.5f32) -> i32);
    });
    many("IsOverlayVisible", || {
        call!(overlay, IsOverlayVisible(handle) -> bool);
    });
}
