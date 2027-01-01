//! `IVRCompositor`, used as games use it: with pictures from a device of their
//! own, which the runtime's compositor gets to see.  That is one of Direct3D 11,
//! and on Linux one of Vulkan.
//!
//! The other graphics interfaces are tested where they live, in
//! `openvrx-client`.

#[macro_use]
mod common;
#[cfg_attr(windows, path = "compositor/windows.rs")]
#[cfg_attr(target_os = "linux", path = "compositor/linux.rs")]
mod painter;

use std::ffi::{c_char, c_void};
use std::io::{BufRead, BufReader, Write};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use common::{written, Form, Interface, Library, BACKGROUND, OVERLAY, SCENE, UTILITY};
#[cfg(windows)]
use openvrx_compositor::api::CompositorApi;
#[cfg(windows)]
use openvrx_compositor::gpu::{AdapterChoice, Gpu};
use openvrx_compositor::headless::Tickets;
use openvrx_core::display::HeadsetDisplay;
use openvrx_ipc::room::SkyLayout;
use openvrx_ipc::shared::{FrameSubmission, LayerView, SessionState, LAYER_GAMMA, LAYER_PROJECTION};
use openvrx_openvr::abi::slots;
use openvrx_openvr::interfaces::compositor::timing::{CumulativeStats, FrameTiming};
use openvrx_openvr::textures::flags;
use openvrx_openvr::types::{Color, Event, Matrix34, Texture, TextureBounds, TrackedPose};
use openvrx_sessions::testing::{wait_until, TestOptions, TestRuntime, HEADSET};
use painter::{given, Painter, Picture};
#[cfg(windows)]
use windows::core::Interface as _;
#[cfg(windows)]
use windows::Win32::Graphics::Direct3D11::{ID3D11Resource, ID3D11ShaderResourceView, ID3D11Texture2D, D3D11_TEXTURE2D_DESC};

const CURRENT: &str = "IVRCompositor_029";

const RGBA8: i32 = 28;
const RGB10A2: i32 = 24;
const R32G32B32A32_FLOAT: i32 = 2;
const D32: i32 = 40;

type Pixel = [u8; 4];
const RED: Pixel = [200, 10, 20, 255];
const GREEN: Pixel = [10, 200, 20, 255];
const BLUE: Pixel = [10, 20, 200, 255];
const GREY: Pixel = [90, 90, 90, 255];

const WHOLE: TextureBounds = TextureBounds { u_min: 0.0, v_min: 0.0, u_max: 1.0, v_max: 1.0 };
const LEFT_HALF: TextureBounds = TextureBounds { u_max: 0.5, ..WHOLE };
const RIGHT_HALF: TextureBounds = TextureBounds { u_min: 0.5, ..WHOLE };

/// `WaitGetPoses`, only for the headset.
fn wait(compositor: &Interface) -> i32 {
    let (mut render, mut game) = ([TrackedPose::NONE; 1], [TrackedPose::NONE; 1]);
    call!(compositor, WaitGetPoses(render.as_mut_ptr(), 1u32, game.as_mut_ptr(), 1u32) -> i32)
}

fn submit(compositor: &Interface, eye: i32, texture: &Picture, bounds: TextureBounds) -> i32 {
    call!(compositor, Submit(eye, &given(texture), &bounds, 0i32) -> i32)
}

/// A game that runs in the test's runtime.
struct Scene<'a> {
    test: &'a TestRuntime,
    compositor: &'a Interface,
}

impl Scene<'_> {
    fn session(&self) -> u32 {
        self.test.manager.sessions()[0].session
    }

    /// Run the game's main loop until the compositor has one of the pictures
    /// `draw` hands over.
    #[track_caller]
    fn show(&self, mut draw: impl FnMut()) -> FrameSubmission {
        let session = self.session();
        let newest = || self.test.compositor.last_frame(session);
        // One with the last pictures may still be on its way.
        let before = newest().map_or(0, |frame| frame.number + 1);
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            assert_eq!(wait(self.compositor), 0);
            draw();
            if let Some(frame) = newest().filter(|frame| frame.number > before) {
                return frame;
            }
            assert!(Instant::now() < deadline, "no picture arrived");
        }
    }

    /// The same for a texture for each eye.
    #[track_caller]
    fn show_both(&self, eyes: [(&Picture, TextureBounds); 2]) -> FrameSubmission {
        self.show(|| {
            for (eye, (texture, bounds)) in eyes.into_iter().enumerate() {
                assert_eq!(submit(self.compositor, eye as i32, texture, bounds), 0);
            }
        })
    }

    /// A pixel of a picture, by its place in the part that is shown.
    #[track_caller]
    fn pixel(&self, view: &LayerView, at: [f32; 2]) -> Vec<u8> {
        let [left, top, right, bottom] = view.bounds;
        let place = [left + (right - left) * at[0], top + (bottom - top) * at[1]];
        let size = self.size(view);
        let last = [left.max(right), top.max(bottom)];
        let [x, y] = [0, 1].map(|side| {
            let pixels = size[side] as f32;
            (place[side] * pixels).min((last[side] * pixels).ceil() - 1.0) as u32
        });
        self.test.compositor.read_pixel(self.session(), view.image, x, y).expect("the compositor has the image")
    }

    /// Size of the image a picture is in.
    fn size(&self, view: &LayerView) -> [u32; 2] {
        let has = |x, y| self.test.compositor.read_pixel(self.session(), view.image, x, y).is_some();
        // Good enough for the sizes used here.
        let side = |inside: &dyn Fn(u32) -> bool| (0..=4096).take_while(|place| inside(*place)).count() as u32;
        [side(&|x| has(x, 0)), side(&|y| has(0, y))]
    }
}

#[test]
fn a_game_shows_its_pictures() {
    let library = Library::load();
    for form in Form::BOTH {
        let test = TestRuntime::start();
        let game = library.start(SCENE).expect("VR");
        let compositor = game.interface(CURRENT, form);
        let scene = Scene { test: &test, compositor: &compositor };
        let painter = Painter::new();

        // Both eyes next to each other in one texture.
        let picture = painter.paint([128, 64], RGBA8, &[&[RED, GREEN]]);
        let frame = scene.show_both([(&picture, LEFT_HALF), (&picture, RIGHT_HALF)]);
        assert_eq!(frame.layer_count, 1);
        let layer = frame.layers()[0];
        assert_eq!((layer.kind, layer.eye, layer.flags), (LAYER_PROJECTION, 0, 0));
        let geometry = test.display().geometry();
        for (eye, color, side) in [(0, RED, -1.0), (1, GREEN, 1.0)] {
            let view = &layer.views[eye];
            assert_eq!(scene.size(view), [64, 64], "only the half that counts is copied");
            for at in [[0.0, 0.0], [0.5, 0.3], [1.0, 1.0]] {
                assert_eq!(scene.pixel(view, at), color, "eye {eye} at {at:?}");
            }
            assert_eq!(view.fov, [geometry.eyes[eye].fov.left, geometry.eyes[eye].fov.right, geometry.eyes[eye].fov.up, geometry.eyes[eye].fov.down]);
            let position = view.pose.position;
            assert!((position[0] - side * 0.0315).abs() < 1e-4 && (position[1] - 1.7).abs() < 1e-4, "{position:?}");
        }
        assert!(test.compositor.stats(scene.session()).expect("it has a session").fresh > 0);
        assert_eq!(test.manager.sessions()[0].state, SessionState::Focused);
    }
}

/// Direct3D tells how many slices a texture has.
#[cfg(windows)]
#[test]
fn each_eye_has_its_slice() {
    let library = Library::load();
    let test = TestRuntime::start();
    let game = library.start(SCENE).expect("VR");
    let compositor = game.object(CURRENT);
    let scene = Scene { test: &test, compositor: &compositor };
    let painter = Painter::new();
    let picture = painter.paint([40, 30], RGBA8, &[&[RED], &[GREEN], &[BLUE]]);

    // The same texture for both eyes, without a word about slices.
    let frame = scene.show_both([(&picture, WHOLE), (&picture, WHOLE)]);
    let views = frame.layers()[0].views;
    assert_eq!([scene.pixel(&views[0], [0.5, 0.5]), scene.pixel(&views[1], [0.5, 0.5])], [RED, GREEN]);

    let frame = scene.show(|| {
        for (eye, slice) in [(0i32, 2u32), (1, 0)] {
            let code = call!(compositor, SubmitWithArrayIndex(eye, &given(&picture), slice, std::ptr::null::<TextureBounds>(), 0i32) -> i32);
            assert_eq!(code, 0);
        }
    });
    let views = frame.layers()[0].views;
    assert_eq!([scene.pixel(&views[0], [0.5, 0.5]), scene.pixel(&views[1], [0.5, 0.5])], [BLUE, RED]);

    assert_eq!(wait(&compositor), 0);
    let code = call!(compositor, SubmitWithArrayIndex(0i32, &given(&picture), 3u32, std::ptr::null::<TextureBounds>(), 0i32) -> i32);
    assert_eq!(code, 102, "there is no such slice");
}

/// With Vulkan the program has to say it.
#[cfg(target_os = "linux")]
#[test]
fn programs_name_the_slice() {
    let library = Library::load();
    let test = TestRuntime::start();
    let game = library.start(SCENE).expect("VR");
    let compositor = game.object(CURRENT);
    let scene = Scene { test: &test, compositor: &compositor };
    let picture = Painter::new().paint([40, 30], RGBA8, &[&[RED], &[GREEN], &[BLUE]]);
    let submit = |eye: usize, slice: u32| {
        let array = picture.array(slice);
        let texture = Texture { handle: (&raw const array).cast_mut().cast(), ..given(&picture) };
        call!(compositor, Submit(eye as i32, &texture, &WHOLE, flags::VULKAN_ARRAY) -> i32)
    };
    for (slices, colors) in [([2, 0], [BLUE, RED]), ([1, 1], [GREEN, GREEN])] {
        let frame = scene.show(|| {
            for eye in 0..2 {
                assert_eq!(submit(eye, slices[eye]), 0);
            }
        });
        let views = frame.layers()[0].views;
        assert_eq!([scene.pixel(&views[0], [0.5, 0.5]), scene.pixel(&views[1], [0.5, 0.5])], colors);
    }
    assert_eq!(wait(&compositor), 0);
    assert_eq!(submit(0, 3), 102, "there is no such slice");
}

#[test]
fn numbers_keep_their_meaning_and_pictures_their_place() {
    let library = Library::load();
    let test = TestRuntime::start();
    let game = library.start(SCENE).expect("VR");
    let compositor = game.object(CURRENT);
    let scene = Scene { test: &test, compositor: &compositor };
    let painter = Painter::new();

    // Ten bits are linear unless the program says something else.
    let ten_bits = painter.paint([16, 16], RGB10A2, &[&[GREY]]);
    for (color_space, gamma) in [(0, 0), (1, LAYER_GAMMA), (2, 0)] {
        let texture = Texture { color_space, ..given(&ten_bits) };
        let frame = scene.show(|| {
            for eye in 0..2i32 {
                assert_eq!(call!(compositor, Submit(eye, &texture, std::ptr::null::<TextureBounds>(), 0i32) -> i32), 0);
            }
        });
        assert_eq!(frame.layers()[0].flags, gamma, "colour space {color_space}");
        assert_eq!(scene.pixel(&frame.layers()[0].views[0], [0.5, 0.5]), GREY);
    }

    // Each eye its own.
    let eight_bits = painter.paint([16, 16], RGBA8, &[&[RED]]);
    let frame = scene.show(|| {
        assert_eq!(call!(compositor, Submit(0i32, &Texture { color_space: 1, ..given(&ten_bits) }, &WHOLE, 0i32) -> i32), 0);
        assert_eq!(submit(&compositor, 1, &eight_bits, WHOLE), 0);
    });
    let layers: Vec<_> = frame.layers().iter().map(|layer| (layer.eye, layer.flags)).collect();
    assert_eq!(layers, [(1, LAYER_GAMMA), (2, 0)]);
    assert_eq!(scene.pixel(&frame.layers()[1].views[1], [0.5, 0.5]), RED);

    // Mirrored, and between pixels.
    let wide = painter.paint([100, 20], RGBA8, &[&[RED, GREEN, BLUE, GREY]]);
    let mirrored = TextureBounds { u_min: 1.0, u_max: 0.0, ..WHOLE };
    let middle = TextureBounds { u_min: 0.255, u_max: 0.745, v_min: 0.1, v_max: 0.9 };
    let frame = scene.show_both([(&wide, mirrored), (&wide, middle)]);
    let [left, right] = &frame.layers()[0].views;
    assert_eq!([0.1, 0.9].map(|x| scene.pixel(left, [x, 0.5])), [GREY, RED]);
    assert_eq!([0.02, 0.48, 0.52, 0.98].map(|x| scene.pixel(right, [x, 0.5])), [GREEN, GREEN, BLUE, BLUE]);
}

/// Some games draw as much as the graphics card is able to at the moment.
#[test]
fn pictures_may_change_their_size() {
    let library = Library::load();
    let test = TestRuntime::start();
    let game = library.start(SCENE).expect("VR");
    let compositor = game.object(CURRENT);
    let scene = Scene { test: &test, compositor: &compositor };
    let painter = Painter::new();
    let target = painter.paint([200, 200], RGBA8, &[&[RED, GREEN]]);
    let mut images = std::collections::HashSet::new();
    for step in 0..40u32 {
        let part = 0.5 + 0.0125 * (step * 7 % 40) as f32;
        let bounds = TextureBounds { u_max: part, v_max: part, ..WHOLE };
        let frame = scene.show_both([(&target, bounds), (&target, bounds)]);
        let view = frame.layers()[0].views[0];
        images.insert(view.image.swapchain);
        let edge = 0.5 / part;
        assert_eq!(scene.pixel(&view, [edge - 0.03, 0.5]), RED, "{part}");
        if edge < 0.95 {
            assert_eq!(scene.pixel(&view, [edge + 0.03, 1.0]), GREEN, "{part}");
        }
    }
    assert!(images.len() <= 5, "{} times new images", images.len());
}

#[test]
fn errors_come_in_the_order_programs_know() {
    let library = Library::load();
    let test = TestRuntime::start();
    let painter = Painter::new();
    let picture = painter.paint([16, 16], RGBA8, &[&[RED]]);
    let nothing = TextureBounds { u_min: 0.5, v_min: 0.5, u_max: 0.5, v_max: 1.0 };

    for kind in [OVERLAY, BACKGROUND, UTILITY] {
        let program = library.start(kind).expect("VR");
        let compositor = program.object(CURRENT);
        assert_eq!(wait(&compositor), 103);
        assert_eq!(submit(&compositor, 0, &picture, nothing), 103);
        assert_eq!(call!(compositor, SetSkyboxOverride(&given(&picture), 1u32) -> i32), 103);
        let mut pose = TrackedPose::NONE;
        assert_eq!(call!(compositor, GetLastPoses(&mut pose, 1u32, std::ptr::null_mut::<TrackedPose>(), 0u32) -> i32), 0);
        assert!(pose.valid && pose.connected, "everybody may know where the headset is");
        assert!(call!(compositor, CanRenderScene() -> bool), "nobody draws the world");
    }
    wait_until("they are gone", || test.manager.sessions().is_empty());

    let game = library.start(SCENE).expect("VR");
    let compositor = game.object(CURRENT);
    assert_eq!(submit(&compositor, 0, &picture, nothing), 109);
    assert_eq!(submit(&compositor, 0, &picture, WHOLE), 101, "it has never asked for poses");
    assert_eq!(wait(&compositor), 0);
    assert_eq!(submit(&compositor, 0, &picture, nothing), 109, "which doesn't count as an attempt");
    let null = Texture { handle: std::ptr::null_mut(), ..given(&picture) };
    assert_eq!(call!(compositor, Submit(0i32, &null, &WHOLE, 0i32) -> i32), 102);
    assert_eq!(submit(&compositor, 0, &picture, WHOLE), 108, "this does");
    assert_eq!(call!(compositor, Submit(1i32, std::ptr::null::<Texture>(), &WHOLE, 0i32) -> i32), 102);

    let depth = painter.paint([16, 16], D32, &[&[[0, 0, 0, 63]]]);
    let floats = painter.paint([16, 16], R32G32B32A32_FLOAT, &[&[[0, 0, 0, 63]]]);
    let unknown = Texture { kind: 77, ..given(&picture) };
    #[cfg(windows)]
    let wrong = [(Texture { handle: painter.0.device.as_raw(), ..given(&picture) }, 0, 102)];
    // OpenGL, DMA-BUFs and what only Windows has: known, but not done.
    #[cfg(not(windows))]
    let wrong = [
        openvrx_openvr::types::texture_kind::DIRECT3D,
        openvrx_openvr::types::texture_kind::OPENGL,
        openvrx_openvr::types::texture_kind::DIRECT3D12,
        openvrx_openvr::types::texture_kind::DXGI_SHARED_HANDLE,
        openvrx_openvr::types::texture_kind::SHARED_HANDLE,
    ]
    .map(|kind| (Texture { kind, ..given(&picture) }, 0, 1));
    let others = [
        (given(&depth), 0, 105),
        (given(&floats), 0, 105),
        (unknown, 0, 102),
        (given(&picture), flags::DISTORTED, 1),
        (given(&picture), 0, 0),
    ];
    for (texture, flags, code) in wrong.into_iter().chain(others) {
        assert_eq!(wait(&compositor), 0);
        assert_eq!(call!(compositor, Submit(0i32, &texture, &WHOLE, flags) -> i32), code, "{texture:?}");
    }
    assert_eq!(call!(compositor, GetLastPoseForTrackedDeviceIndex(64u32, std::ptr::null_mut::<TrackedPose>(), std::ptr::null_mut::<TrackedPose>()) -> i32), 107);
    assert_eq!(call!(compositor, GetLastPoseForTrackedDeviceIndex(63u32, std::ptr::null_mut::<TrackedPose>(), std::ptr::null_mut::<TrackedPose>()) -> i32), 0);
    assert!(test.compositor.last_frame(test.manager.sessions()[0].session).is_none(), "one eye alone is never shown");
}

#[cfg(windows)]
#[test]
fn another_graphics_card_is_the_wrong_one() {
    let Ok(card) = Gpu::new(AdapterChoice::First, false) else { return };
    let library = Library::load();
    let test = TestRuntime::start();
    if Some(card.luid) == test.compositor.adapter_luid() {
        eprintln!("SKIPPED: this PC has no graphics card");
        return;
    }
    let game = library.start(SCENE).expect("VR");
    let (compositor, system) = (game.object(CURRENT), game.object("IVRSystem_026"));
    let picture = Painter(card).paint([16, 16], RGBA8, &[&[RED]]);
    for _ in 0..2 {
        assert_eq!(wait(&compositor), 0);
        assert_eq!(submit(&compositor, 0, &picture, WHOLE), 104);
    }
    let mut kinds = Vec::new();
    let mut event = Event::default();
    while call!(system, PollNextEvent(&mut event, size_of::<Event>() as u32) -> bool) {
        kinds.push(event.kind);
    }
    assert_eq!(kinds.iter().filter(|kind| **kind == 408).count(), 1, "{kinds:?}");
}

#[test]
fn poses_are_for_the_moment_the_picture_is_seen() {
    let library = Library::load();
    let test = TestRuntime::start();
    let game = library.start(SCENE).expect("VR");
    let compositor = game.object(CURRENT);
    assert_eq!(call!(compositor, GetTrackingSpace() -> i32), 1, "standing");
    let mut render = [TrackedPose::NONE; 4];
    let mut later = [TrackedPose::NONE; 2];
    assert_eq!(call!(compositor, WaitGetPoses(render.as_mut_ptr(), 4u32, later.as_mut_ptr(), 2u32) -> i32), 0);
    assert_eq!(render.map(|pose| pose.connected), [true, true, true, false]);
    assert!((render[0].matrix.0[1][3] - 1.7).abs() < 1e-4, "{:?}", render[0]);

    // Everything that asks between two frames gets the same.
    let mut again = [TrackedPose::NONE; 4];
    test.set_pose(HEADSET, openvrx_core::pose::Pose { position: glam::Vec3::new(0.0, 1.2, 0.0), ..openvrx_core::pose::Pose::identity_valid() });
    assert_eq!(call!(compositor, GetLastPoses(again.as_mut_ptr(), 4u32, std::ptr::null_mut::<TrackedPose>(), 0u32) -> i32), 0);
    assert_eq!(again, render);
    assert_eq!(call!(compositor, GetLastPoseForTrackedDeviceIndex(1u32, &mut again[0], std::ptr::null_mut::<TrackedPose>()) -> i32), 0);
    assert_eq!(again[0], render[1]);

    // But from the origin the program wants now.
    test.manager.reset_seated_origin().unwrap();
    wait_until("the headset has moved", || {
        assert_eq!(call!(compositor, WaitGetPoses(render.as_mut_ptr(), 4u32, later.as_mut_ptr(), 2u32) -> i32), 0);
        (render[0].matrix.0[1][3] - 1.2).abs() < 1e-4
    });
    call!(compositor, SetTrackingSpace(0i32));
    assert_eq!(call!(compositor, GetTrackingSpace() -> i32), 0);
    assert_eq!(call!(compositor, GetLastPoses(again.as_mut_ptr(), 1u32, std::ptr::null_mut::<TrackedPose>(), 0u32) -> i32), 0);
    assert!(again[0].matrix.0[1][3].abs() < 0.75, "sitting, the head is near the origin: {:?}", again[0]);
    call!(compositor, SetTrackingSpace(9i32));
    assert_eq!(call!(compositor, GetTrackingSpace() -> i32), 0, "there is no such origin");

    // The frames have numbers.
    let ids = || {
        let (mut render, mut later) = (0u32, 0u32);
        assert_eq!(call!(compositor, GetLastPosePredictionIDs(&mut render, &mut later) -> i32), 0);
        (render, later)
    };
    let before = ids();
    assert_eq!(before.1, before.0 + 1);
    assert_eq!(wait(&compositor), 0);
    let after = ids();
    assert!(after.0 > before.0, "{before:?} {after:?}");
    assert_eq!(call!(compositor, GetPosesForFrame(after.1, again.as_mut_ptr(), 4u32) -> i32), 0);
    assert!(again[0].valid && again[2].valid && !again[3].valid);
}

#[test]
fn a_picture_may_bring_its_pose() {
    #[repr(C)]
    struct WithPose(Texture, Matrix34);
    let library = Library::load();
    let test = TestRuntime::start();
    let game = library.start(SCENE).expect("VR");
    let compositor = game.object(CURRENT);
    let scene = Scene { test: &test, compositor: &compositor };
    let picture = Painter::new().paint([16, 16], RGBA8, &[&[RED]]);
    let pose = Matrix34([[1.0, 0.0, 0.0, 3.0], [0.0, 1.0, 0.0, 1.5], [0.0, 0.0, 1.0, -2.0]]);
    let frame = scene.show(|| {
        for eye in 0..2i32 {
            let texture = WithPose(given(&picture), pose);
            assert_eq!(call!(compositor, Submit(eye, &texture, &WHOLE, flags::WITH_POSE) -> i32), 0);
        }
    });
    let place = frame.layers()[0].views[1].pose.position;
    for (is, should) in place.iter().zip([3.0315, 1.5, -2.0]) {
        assert!((is - should).abs() < 1e-4, "{place:?}");
    }
}

#[test]
fn limits_of_the_user_reach_the_pictures() {
    let library = Library::load();
    let mut options = TestOptions::default();
    // A world half as large, so the user has twice their size.
    options.config.compositor.world_scale = 0.5;
    options.config.compositor.field_of_view = 0.5;
    options.config.compositor.frame_rate_cap = 30.0;
    let mut config = options.config.clone();
    let test = TestRuntime::with(options);
    let game = library.start(SCENE).expect("VR");
    let (compositor, system) = (game.object(CURRENT), game.object("IVRSystem_026"));
    let scene = Scene { test: &test, compositor: &compositor };
    let picture = Painter::new().paint([16, 16], RGBA8, &[&[RED]]);
    let ask = || {
        let mut edges = [0f32; 4];
        for eye in 0..2i32 {
            let [left, right, top, bottom] = &mut edges;
            call!(system, GetProjectionRaw(eye, left, right, top, bottom));
        }
        edges
    };
    let told = ask();
    let shown = || scene.show_both([(&picture, WHOLE), (&picture, WHOLE)]).layers()[0].views[1];
    let close = |a: &[f32], b: &[f32]| a.iter().zip(b).all(|(a, b)| (a - b).abs() < 1e-4);

    // The user has twice the size for the program, and their own for the
    // compositor.
    let mut render = TrackedPose::NONE;
    wait_until("the headset is there", || {
        assert_eq!(call!(compositor, WaitGetPoses(&mut render, 1u32, std::ptr::null_mut::<TrackedPose>(), 0u32) -> i32), 0);
        (render.matrix.0[1][3] - 3.4).abs() < 1e-4
    });
    let view = shown();
    assert!(close(&view.pose.position, &[0.0315, 1.7, 0.0]), "{:?}", view.pose);
    // (Down is up for `GetProjectionRaw`.)
    assert!(close(&view.fov, &[told[0], told[1], -told[2], -told[3]]), "{:?} {told:?}", view.fov);

    let began = Instant::now();
    for _ in 0..10 {
        assert_eq!(wait(&compositor), 0);
    }
    assert!(began.elapsed() > Duration::from_millis(250), "{:?} for ten pictures", began.elapsed());

    // A program that doesn't ask again still draws what it was told first.
    let size = || {
        let (mut width, mut height) = (0u32, 0u32);
        call!(system, GetRecommendedRenderTargetSize(&mut width, &mut height));
        width
    };
    let before = size();
    config.compositor.field_of_view = 1.0;
    config.compositor.frame_rate_cap = 0.0;
    test.manager.set_config(&config);
    wait_until("the limits are known", || size() > before);
    assert!(close(&shown().fov, &[told[0], told[1], -told[2], -told[3]]));
    let told = ask();
    let fov = shown().fov;
    let whole = test.display().geometry().eyes[1].fov;
    assert!(close(&fov, &[told[0], told[1], -told[2], -told[3]]) && close(&fov[..2], &[whole.left, whole.right]), "{fov:?}");
}

#[test]
fn a_game_can_leave_while_it_waits() {
    struct Shared(Interface);
    // SAFETY: programs call from every thread.
    unsafe impl Sync for Shared {}
    impl Shared {
        fn wait(&self) -> i32 {
            wait(&self.0)
        }
    }
    let library = Library::load();
    let mut options = TestOptions::default();
    options.config.compositor.frame_rate_cap = 20.0;
    let _test = TestRuntime::with(options);
    for _ in 0..5 {
        let game = library.start(SCENE).expect("VR");
        let compositor = Shared(game.object(CURRENT));
        assert_eq!(compositor.wait(), 0);
        std::thread::scope(|threads| {
            let waiting = threads.spawn(|| while compositor.wait() == 0 {});
            std::thread::sleep(Duration::from_millis(60));
            let began = Instant::now();
            drop(game);
            assert!(began.elapsed() < Duration::from_secs(2), "{:?}", began.elapsed());
            waiting.join().expect("it returns");
        });
    }
}

/// It loads a little with every picture, so a compositor that is late or stuck
/// must not hold it up.  One that has started waits longer.
#[test]
fn a_game_that_loads_never_waits_longer_than_a_refresh() {
    let library = Library::load();
    let test = TestRuntime::start();
    let game = library.start(SCENE).expect("VR");
    let compositor = game.object(CURRENT);
    let picture = Painter::new().paint([16, 16], RGBA8, &[&[RED]]);
    let shown = || {
        let (mut render, mut later) = (0u32, 0u32);
        call!(compositor, GetLastPosePredictionIDs(&mut render, &mut later) -> i32);
        render
    };
    let draw = |pictures: usize| -> Vec<Duration> {
        let turn = |_| {
            let began = Instant::now();
            assert_eq!(wait(&compositor), 0);
            for eye in 0..2 {
                assert_eq!(submit(&compositor, eye, &picture, WHOLE), 0);
            }
            began.elapsed()
        };
        let mut times: Vec<Duration> = (0..pictures).map(turn).collect();
        times.sort();
        times
    };
    test.compositor.set_tickets(Tickets::Hurried);
    draw(10);
    test.compositor.set_tickets(Tickets::Missing);
    let first = shown();
    let times = draw(40);
    // Not at once either: the game would only spin.
    assert!((Duration::from_millis(8)..Duration::from_millis(14)).contains(&times[20]), "{times:?}");
    let passed = shown().wrapping_sub(first);
    assert!((30..=120).contains(&passed), "time goes on: {passed} refreshes");

    test.compositor.set_tickets(Tickets::Steady);
    draw(10);
    test.compositor.set_tickets(Tickets::Missing);
    // The last ticket may still be there.
    std::thread::sleep(Duration::from_millis(30));
    let began = Instant::now();
    while wait(&compositor) == 0 {}
    assert!(began.elapsed() > Duration::from_millis(900), "{:?}", began.elapsed());
    test.compositor.set_tickets(Tickets::Steady);
    draw(10);
}

/// The other game of the next test, in a process of its own.
#[test]
#[ignore = "another test starts it"]
fn the_other_game() {
    let library = Library::load();
    let game = library.start(SCENE).expect("VR");
    let compositor = game.object(CURRENT);
    assert_eq!(wait(&compositor), 0);
    println!("\nit runs");
    std::io::stdin().read_line(&mut String::new()).expect("a line or the end");
}

#[test]
fn only_one_game_draws_the_world() {
    let library = Library::load();
    let test = TestRuntime::start();
    let game = library.start(SCENE).expect("VR");
    let (compositor, system) = (game.object(CURRENT), game.object("IVRSystem_026"));
    let scene = Scene { test: &test, compositor: &compositor };
    let picture = Painter::new().paint([16, 16], RGBA8, &[&[RED]]);
    scene.show_both([(&picture, WHOLE), (&picture, WHOLE)]);
    assert!(call!(compositor, CanRenderScene() -> bool));
    assert_eq!(call!(compositor, GetCurrentSceneFocusProcess() -> u32), std::process::id());
    wait_until("it is the one", || call!(compositor, GetLastFrameRenderer() -> u32) == std::process::id());
    assert!(!call!(compositor, ShouldAppRenderWithLowResources() -> bool));

    let mut other = Command::new(std::env::current_exe().expect("the test is a file"))
        .args(["--exact", "--ignored", "--nocapture", "the_other_game"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("a second process");
    let mut lines = BufReader::new(other.stdout.take().expect("piped")).lines();
    assert!(lines.any(|line| line.is_ok_and(|line| line == "it runs")), "the other game doesn't run");
    wait_until("the focus is gone", || call!(compositor, GetCurrentSceneFocusProcess() -> u32) == other.id());
    wait_until("it must not draw any more", || !call!(compositor, CanRenderScene() -> bool));
    assert!(call!(compositor, ShouldAppRenderWithLowResources() -> bool));
    let began = Instant::now();
    let mut pose = TrackedPose::NONE;
    assert_eq!(call!(compositor, WaitGetPoses(&mut pose, 1u32, std::ptr::null_mut::<TrackedPose>(), 0u32) -> i32), 101);
    assert!(began.elapsed() >= Duration::from_millis(95), "{:?}", began.elapsed());
    assert!(pose.valid, "it gets poses all the same");
    assert_eq!(submit(&compositor, 0, &picture, WHOLE), 101);
    assert!(call!(system, ShouldApplicationPause() -> bool));

    other.stdin.take().expect("piped").write_all(b"\n").expect("it listens");
    let end = other.wait().expect("it ends");
    let rest: Vec<_> = lines.map_while(Result::ok).collect();
    assert!(end.success(), "the other game ended with {end}: {rest:#?}");

    // Whoever is replaced is asked to quit.  Until it does, its main loop
    // goes on.
    wait_until("nobody else is there", || wait(&compositor) == 0);
    assert_eq!(submit(&compositor, 0, &picture, WHOLE), 0);
    let mut event = Event::default();
    let mut events = std::iter::from_fn(|| call!(system, PollNextEvent(&mut event, size_of::<Event>() as u32) -> bool).then_some(event.kind));
    assert!(events.any(|kind| kind == 700), "it wasn't asked to quit");
}

/// The game of the next test: it draws until it is killed.
#[cfg(target_os = "linux")]
#[test]
#[ignore = "another test starts it"]
fn the_game_that_is_killed() {
    let library = Library::load();
    let game = library.start(SCENE).expect("VR");
    let compositor = game.object(CURRENT);
    // So large that the card is always at work.
    let picture = Painter::new().paint([2048, 2048], RGBA8, &[&[RED, GREEN]]);
    println!("\nit runs");
    loop {
        wait(&compositor);
        for eye in 0..2 {
            submit(&compositor, eye, &picture, WHOLE);
        }
    }
}

/// A program can end at any moment, also while its card draws.  Nobody else
/// notices much of that.
#[cfg(target_os = "linux")]
#[test]
fn a_game_may_be_killed_in_the_middle_of_a_picture() {
    let library = Library::load();
    let test = TestRuntime::start();
    for round in 0..6u64 {
        let mut other = Command::new(std::env::current_exe().expect("the test is a file"))
            .args(["--exact", "--ignored", "--nocapture", "the_game_that_is_killed"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .spawn()
            .expect("a second process");
        let mut lines = BufReader::new(other.stdout.take().expect("piped")).lines();
        assert!(lines.any(|line| line.is_ok_and(|line| line == "it runs")), "the other game doesn't run");
        let session = test.manager.sessions()[0].session;
        wait_until("it draws", || test.compositor.last_frame(session).is_some_and(|frame| frame.number > round));
        // At another moment of its picture every time.
        std::thread::sleep(Duration::from_micros(1700 * round));
        other.kill().expect("it still runs");
        other.wait().expect("it ends");
        wait_until("its session is gone", || test.manager.sessions().is_empty());
        assert!(test.compositor.last_frame(session).is_none(), "and so are its pictures");
    }
    let game = library.start(SCENE).expect("VR");
    let compositor = game.object(CURRENT);
    let scene = Scene { test: &test, compositor: &compositor };
    let picture = Painter::new().paint([16, 16], RGBA8, &[&[BLUE]]);
    let frame = scene.show_both([(&picture, WHOLE), (&picture, WHOLE)]);
    assert_eq!(scene.pixel(&frame.layers()[0].views[1], [0.5, 0.5]), BLUE);
}

#[test]
fn a_game_may_stop_drawing_for_a_while() {
    let library = Library::load();
    let test = TestRuntime::start();
    let game = library.start(SCENE).expect("VR");
    let compositor = game.object(CURRENT);
    let scene = Scene { test: &test, compositor: &compositor };
    let picture = Painter::new().paint([16, 16], RGBA8, &[&[RED]]);
    scene.show_both([(&picture, WHOLE), (&picture, WHOLE)]);
    call!(compositor, SuspendRendering(true));
    assert_eq!(wait(&compositor), 101);
    assert_eq!(submit(&compositor, 0, &picture, WHOLE), 0, "and nothing happens");
    call!(compositor, SuspendRendering(false));
    scene.show_both([(&picture, WHOLE), (&picture, WHOLE)]);

    // Half as many pictures.
    call!(compositor, ForceInterleavedReprojectionOn(true));
    let began = Instant::now();
    for _ in 0..20 {
        assert_eq!(wait(&compositor), 0);
    }
    assert!(began.elapsed() > Duration::from_millis(350), "{:?} for 20 pictures", began.elapsed());
    call!(compositor, ForceInterleavedReprojectionOn(false));

    // While nobody wears the headset it goes on as always.
    test.set_connected(HEADSET, false);
    for _ in 0..10 {
        assert_eq!(wait(&compositor), 0);
        assert_eq!(submit(&compositor, 0, &picture, WHOLE), 0);
    }
}

#[test]
fn programs_change_what_else_is_shown() {
    let library = Library::load();
    let test = TestRuntime::start();
    let game = library.start(SCENE).expect("VR");
    let compositor = game.object(CURRENT);
    let scene = Scene { test: &test, compositor: &compositor };
    let painter = Painter::new();
    let picture = painter.paint([16, 16], RGBA8, &[&[RED]]);
    let alpha = || call!(compositor, GetCurrentGridAlpha() -> f32);
    let fade = |background: bool| call!(compositor, GetCurrentFadeColor(background) -> struct Color).0;
    let effects = || test.compositor.effects(scene.session()).expect("it has a session");

    assert_eq!(alpha(), 1.0, "the place is there until the game shows something");
    assert!(call!(compositor, IsCurrentSceneFocusAppLoading() -> bool));
    assert_eq!(fade(false), [0.0; 4]);
    scene.show_both([(&picture, WHOLE), (&picture, WHOLE)]);
    assert_eq!(alpha(), 0.0);
    assert!(!call!(compositor, IsCurrentSceneFocusAppLoading() -> bool));

    call!(compositor, FadeToColor(0.0f32, 0.1f32, 0.2f32, 0.3f32, 1.0f32, false));
    assert_eq!(fade(false), [0.1, 0.2, 0.3, 1.0]);
    wait_until("the colour arrives", || effects().fade == ([0.1, 0.2, 0.3, 1.0], 0.0));
    call!(compositor, FadeToColor(1000.0f32, 0.1f32, 0.2f32, 0.3f32, 0.0f32, false));
    let begun = fade(false)[3];
    assert!(begun > 0.9 && begun < 1.0, "{begun}");
    wait_until("the change is known, but not for that long", || effects().fade.1 == 600.0);
    call!(compositor, FadeToColor(0.0f32, 1.0f32, 1.0f32, 1.0f32, 1.0f32, true));
    assert_eq!((fade(true), effects().fade.1), ([1.0; 4], 600.0), "the background is something else");
    call!(compositor, FadeToColor(f32::NAN, f32::NAN, 0.0f32, 0.0f32, 0.0f32, false));
    assert_eq!(fade(false), [0.0; 4]);
    wait_until("nonsense does no harm", || effects().fade == ([0.0; 4], 0.0));

    // Some games cover themselves while they load.
    call!(compositor, FadeGrid(0.25f32, true));
    wait_until("the place comes back", || effects().surroundings == (true, 0.25));
    assert!(call!(compositor, IsCurrentSceneFocusAppLoading() -> bool));
    wait_until("it is there", || alpha() == 1.0);
    call!(compositor, FadeGrid(0.0f32, false));
    wait_until("it goes", || effects().surroundings == (false, 0.0) && alpha() == 0.0);
    call!(compositor, ClearLastSubmittedFrame());
    wait_until("the last picture goes", || effects().surroundings == (true, 0.0));
    assert_eq!(alpha(), 1.0);
    scene.show_both([(&picture, WHOLE), (&picture, WHOLE)]);
    wait_until("the next one is shown", || effects().surroundings == (false, 0.0));
    assert_eq!(alpha(), 0.0);

    // And some bring a place along.
    let colors = [RED, GREEN, BLUE, GREY, [1, 2, 3, 4], [5, 6, 7, 8]];
    let sides = colors.map(|color| painter.paint([8, 8], RGBA8, &[&[color]]));
    let textures = sides.each_ref().map(given);
    for (count, layout) in [(6u32, SkyLayout::Cube), (1, SkyLayout::Panorama), (2, SkyLayout::StereoPanorama)] {
        assert_eq!(call!(compositor, SetSkyboxOverride(textures.as_ptr(), count) -> i32), 0);
        let sky = effects().sky.expect("surroundings");
        assert_eq!((sky.layout, sky.images.len() as u32), (layout, count));
        assert!(sky.fence_value > 0);
        std::thread::sleep(Duration::from_millis(50));
        for (image, color) in sky.images.iter().zip(colors) {
            let image = openvrx_ipc::shared::ImageRef { swapchain: image.swapchain, image: image.image, slice: image.slice, ..Default::default() };
            assert_eq!(test.compositor.read_pixel(scene.session(), image, 4, 4).expect("the image is there"), color);
        }
    }
    for count in [0u32, 3, 7] {
        assert_eq!(call!(compositor, SetSkyboxOverride(textures.as_ptr(), count) -> i32), 1);
    }
    assert!(effects().sky.is_some(), "mistakes change nothing");
    call!(compositor, ClearSkyboxOverride());
    assert_eq!(effects().sky, None);

    let path = c"C:\\somewhere.obj";
    let code = call!(compositor, SetStageOverride_Async(path.as_ptr(), std::ptr::null::<Matrix34>(), std::ptr::null::<c_void>(), 0u32) -> i32);
    assert_eq!(code, 1, "models aren't supported");
    call!(compositor, ClearStageOverride());
}

#[cfg(windows)]
#[test]
fn what_the_eyes_see_can_be_seen() {
    let library = Library::load();
    let test = TestRuntime::start();
    let game = library.start(BACKGROUND).expect("VR");
    let compositor = game.object(CURRENT);
    let painter = Painter::new();
    let child = painter.paint([8, 8], RGBA8, &[&[RED]]);
    for object in [painter.0.device.as_raw(), child.as_raw()] {
        let mut view: *mut c_void = std::ptr::null_mut();
        assert_eq!(call!(compositor, GetMirrorTextureD3D11(1i32, object, &mut view) -> i32), 0);
        // SAFETY: it is a view, and stays until it is released.
        let size = unsafe {
            let texture: ID3D11Resource = ID3D11ShaderResourceView::from_raw_borrowed(&view).expect("a view").GetResource().expect("it has one");
            let mut description = D3D11_TEXTURE2D_DESC::default();
            texture.cast::<ID3D11Texture2D>().expect("a texture").GetDesc(&mut description);
            [description.Width, description.Height]
        };
        assert_eq!(size, test.display().geometry().recommended_size);
        call!(compositor, ReleaseMirrorTextureD3D11(view));
    }
    assert_eq!(test.compositor.has_mirrors(), [false, true]);
    let mut view: *mut c_void = std::ptr::null_mut();
    assert_eq!(call!(compositor, GetMirrorTextureD3D11(0i32, std::ptr::null_mut::<c_void>(), &mut view) -> i32), 1);
    assert!(view.is_null());
}

#[test]
fn programs_learn_what_became_of_their_pictures() {
    let library = Library::load();
    let test = TestRuntime::start();
    let game = library.start(SCENE).expect("VR");
    let compositor = game.object(CURRENT);
    let scene = Scene { test: &test, compositor: &compositor };
    let timing = |size: u32, ago: u32| {
        // SAFETY: numbers only.
        let mut timing: FrameTiming = unsafe { std::mem::zeroed() };
        timing.size = size;
        timing.transfer_ms = -1.0;
        assert!(call!(compositor, GetFrameTiming(&mut timing, ago) -> bool));
        timing
    };
    let stats = |size: u32| {
        let mut stats = CumulativeStats { with_depth: 77, ..Default::default() };
        call!(compositor, GetCumulativeStats(&mut stats, size));
        stats
    };
    assert_eq!((timing(192, 0).frame, stats(112).pid), (0, 0), "there are none");

    let picture = Painter::new().paint([16, 16], RGBA8, &[&[RED]]);
    for _ in 0..12 {
        scene.show_both([(&picture, WHOLE), (&picture, WHOLE)]);
    }
    let (newest, older) = (timing(192, 0), timing(192, 5));
    assert!(newest.frame > older.frame && newest.vsync_s > older.vsync_s);
    assert!(newest.presents >= 1 && newest.head.valid && newest.interval_ms > 0.0);
    assert!(newest.submitted_ms >= newest.ready_ms && newest.ready_ms >= newest.called_ms, "{newest:?}");
    assert_eq!((timing(184, 0).size, timing(184, 0).transfer_ms), (184, -1.0), "nothing is written beyond the size");

    // Several at once: the oldest comes first.
    // SAFETY: numbers only.
    let mut several: [FrameTiming; 4] = unsafe { std::mem::zeroed() };
    several[0].size = size_of::<FrameTiming>() as u32;
    assert_eq!(call!(compositor, GetFrameTimings(several.as_mut_ptr(), 4u32) -> u32), 4);
    assert!(several.windows(2).all(|two| two[0].frame < two[1].frame), "{several:?}");
    assert_eq!(several[3].frame, timing(192, 0).frame);

    let all = stats(112);
    assert_eq!(all.pid, std::process::id());
    assert!(all.submits >= 12 && all.presents >= 12 && all.target_ms > 100.0, "{all:?}");
    assert_eq!((stats(60).pid, stats(60).with_depth), (all.pid, 77), "older programs have a smaller structure");
    let remaining = call!(compositor, GetFrameTimeRemaining() -> f32);
    assert!(remaining <= 1.0 / 90.0 + 1e-4 && remaining > -1.0, "{remaining}");
    assert!(!call!(compositor, GetCompositorBenchmarkResults(std::ptr::null_mut::<c_void>(), 8u32) -> bool));
}

#[test]
fn programs_ask_a_lot_before_they_draw() {
    let library = Library::load();
    let _test = TestRuntime::start();
    let game = library.start(SCENE).expect("VR");
    let compositor = game.object(CURRENT);
    assert!(call!(compositor, IsFullscreen() -> bool));
    assert!(!call!(compositor, IsMotionSmoothingEnabled() -> bool) && call!(compositor, IsMotionSmoothingSupported() -> bool));
    let mut needs_flush = true;
    let none = std::ptr::null::<c_void>();
    let no_texture = std::ptr::null_mut::<Texture>();
    assert_eq!(call!(compositor, GetSubmitTexture(no_texture, &mut needs_flush, 0i32, none, none, 0i32) -> i32), 1);
    assert!(!needs_flush);

    // Vulkan's names, asked for twice as everybody does.
    let mut buffer = [0u8; 512];
    let room = call!(compositor, GetVulkanInstanceExtensionsRequired(std::ptr::null_mut::<c_char>(), 0u32) -> u32);
    assert_eq!(call!(compositor, GetVulkanInstanceExtensionsRequired(buffer.as_mut_ptr().cast::<c_char>(), room) -> u32), room);
    let names = written(&buffer);
    assert!(names.contains("VK_KHR_external_memory_capabilities") && names.len() + 1 == room as usize, "{names:?}");
    let room = call!(compositor, GetVulkanDeviceExtensionsRequired(std::ptr::null_mut::<c_void>(), std::ptr::null_mut::<c_char>(), 0u32) -> u32);
    let card = std::ptr::null_mut::<c_void>();
    let sharing = if cfg!(windows) { "VK_KHR_external_memory_win32" } else { "VK_KHR_external_memory_fd" };
    assert_eq!(call!(compositor, GetVulkanDeviceExtensionsRequired(card, buffer.as_mut_ptr().cast::<c_char>(), room) -> u32), room);
    assert!(written(&buffer).split(' ').any(|name| name == sharing), "{:?}", written(&buffer));

    assert_eq!(call!(compositor, SubmitExplicitTimingData() -> i32), 1, "it hasn't said that it would");
    call!(compositor, SetExplicitTimingMode(1i32));
    assert_eq!(call!(compositor, SubmitExplicitTimingData() -> i32), 0);

    // What is left over from old times.
    call!(compositor, CompositorBringToFront());
    call!(compositor, CompositorGoToBack());
    call!(compositor, ShowMirrorWindow());
    assert!(!call!(compositor, IsMirrorWindowVisible() -> bool));
    call!(compositor, HideMirrorWindow());
    call!(compositor, CompositorDumpImages());
    call!(compositor, ForceReconnectProcess());
    call!(compositor, PostPresentHandoff());
    call!(compositor, CompositorQuit());
}

/// Every version a program may have been built with.
#[test]
fn old_games_show_their_pictures_too() {
    let library = Library::load();
    let test = TestRuntime::start();
    let game = library.start(SCENE).expect("VR");
    let picture = Painter::new().paint([16, 16], RGBA8, &[&[RED, GREEN]]);
    let versions = slots::of("IVRCompositor").expect("it is in interfaces.txt").versions;
    let versions: Vec<_> = versions.iter().map(|(number, _)| format!("IVRCompositor_{number:03}")).collect();
    assert!(versions.len() > 15, "{versions:?}");
    for (version, form) in versions.iter().flat_map(|version| Form::BOTH.map(|form| (version, form))) {
        let compositor = game.interface(version, form);
        let scene = Scene { test: &test, compositor: &compositor };
        let frame = scene.show_both([(&picture, LEFT_HALF), (&picture, RIGHT_HALF)]);
        let views = frame.layers()[0].views;
        assert_eq!([0, 1].map(|eye: usize| scene.pixel(&views[eye], [0.5, 0.5])), [RED, GREEN], "{version}");
    }
}
