//! The light of the hands: when it comes and goes, where it ends, and what the
//! ray and the cursor look like in a headset with 20 pixels for each degree.
//! That is drawn by the compositor that draws for real headsets, into nothing
//! but memory.
//!
//! With `OPENVRX_TEST_PICTURES` set to a folder, the pictures are kept there.
#![cfg(windows)]

mod bench;

use std::ffi::c_void;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use bench::{wait_until, Bench, Program, TestOptions, TestRuntime, HEADSET, LEFT, RIGHT};
use glam::{Quat, Vec2, Vec3};
use openvrx_client::graphics::d3d11::Direct3D11;
use openvrx_client::graphics::{GraphicsDevice, OpenSwapchain};
use openvrx_client::Overlay;
use openvrx_compositor::api::CompositorApi;
use openvrx_compositor::gpu::AdapterChoice;
use openvrx_compositor::renderer::{Renderer, RendererOptions};
use openvrx_config::{HexColor, OutputChoice, Steadiness};
use openvrx_core::pose::{Pose, TrackingResult};
use openvrx_core::time::shared_now_ns;
use openvrx_dashboard::gpu::{Adapter, Canvas, Gpu, Target};
use openvrx_dashboard::pointer::Part;
use openvrx_dashboard::stage::laser::RAYS_SIZE;
use openvrx_ipc::formats::RGBA8_SRGB;
use openvrx_ipc::session::{AppKind, OverlayAnchor, OverlayInput, OverlayPurpose, OverlayState, SwapchainRequest};
use openvrx_ipc::shared::{mirror_block_name, MirrorBlock, MirrorRequest, Placement, SharedBlock, MIRROR_LEFT};
use windows::core::Interface;
use windows::Win32::Graphics::Direct3D11::ID3D11Texture2D;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_R8G8B8A8_UNORM_SRGB;

/// Pixels of an eye, and of one unit across at the distance of one: 20 for
/// each degree.
const SIZE: [u32; 2] = [1200, 1600];
const FOCAL: f32 = 1146.0;
/// Where the user's head is, and how far it looks down.
const HEAD: Vec3 = Vec3::new(0.0, 1.65, 0.0);
const DOWN: f32 = -0.36;
/// Where the right hand is; the left one is on the other side.
const HAND: Vec3 = Vec3::new(0.2, 1.3, -0.42);

/// One headset at a time: the picture's shared memory has one name per
/// process.
static TURN: Mutex<()> = Mutex::new(());

struct Eye {
    bench: Option<Bench>,
    renderer: Arc<Renderer>,
    view: SharedBlock<MirrorBlock>,
    /// Let go last.
    _turn: MutexGuard<'static, ()>,
}

impl Eye {
    fn open() -> Self {
        let turn = TURN.lock().unwrap_or_else(PoisonError::into_inner);
        let mut options = TestOptions { panel: SIZE, ..TestOptions::default() };
        options.config.output = OutputChoice::Nothing;
        // A dark evening.
        options.config.environment.background = String::new();
        options.config.environment.horizon = HexColor([0x14, 0x18, 0x1F]);
        options.config.environment.ground = HexColor([0x0C, 0x0E, 0x12]);
        options.config.environment.floor_grid = false;
        let test = TestRuntime::with(options);
        test.compositor.shutdown();
        test.display().change(|display| {
            for eye in &mut display.eyes {
                let [x, y] = SIZE.map(|pixels| pixels as f32 / 2.0 / FOCAL);
                (eye.fov.left, eye.fov.right, eye.fov.up, eye.fov.down) = (-x, x, y, -y);
            }
        });
        let name = mirror_block_name();
        let mirror = SharedBlock::<MirrorBlock>::create(&name).expect("shared memory for the picture");
        mirror.publish();
        let view = SharedBlock::open(&name, true).expect("the same memory");
        let services = test.manager.compositor_services(Some(Arc::new(mirror)));
        let options = RendererOptions { adapter: AdapterChoice::First, assets: None, debug: false };
        let renderer = Renderer::start(services, options).expect("the compositor starts");
        test.manager.set_compositor(Some(Arc::clone(&renderer) as _));
        wait_until("the compositor knows the headset", || renderer.status().refresh_hz > 0.0);
        test.set_pose(HEADSET, Pose { position: HEAD, orientation: Quat::from_rotation_x(DOWN), ..Pose::identity_valid() });
        Self { bench: Some(Bench::on(test)), renderer, view, _turn: turn }
    }

    fn bench(&self) -> &Bench {
        self.bench.as_ref().expect("it runs")
    }

    /// The same, and keep it.
    fn look(&self, name: &str) -> Picture {
        let picture = self.see();
        if let Some(folder) = std::env::var_os("OPENVRX_TEST_PICTURES").map(PathBuf::from) {
            let rgba = image::RgbaImage::from_raw(SIZE[0], SIZE[1], picture.0.clone()).expect("a picture");
            image::DynamicImage::ImageRgba8(rgba).to_rgb8().save(folder.join(format!("laser-{name}.png"))).expect("it is written");
        }
        picture
    }

    /// What the left eye sees from now on.
    fn see(&self) -> Picture {
        let asked_ns = shared_now_ns();
        let request = MirrorRequest { view: MIRROR_LEFT, width: SIZE[0], height: SIZE[1], fps: 120, ..MirrorRequest::default() };
        let (mut rgba, mut seen) = (Vec::new(), 0);
        let start = Instant::now();
        loop {
            assert!(start.elapsed() < Duration::from_secs(8), "the headset shows nothing");
            let now_ns = shared_now_ns();
            let block: &MirrorBlock = &self.view;
            block.watch(request, now_ns);
            if let Some(info) = block.read(seen, now_ns, &mut rgba) {
                seen = info.number;
                if [info.width, info.height] == SIZE && info.at_ns > asked_ns + 50_000_000 {
                    break;
                }
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        Picture(rgba)
    }

    /// Have a hand point at something, and wait until it does.
    fn point(&self, hand: u32, target: Vec3) {
        let position = hand_at(hand);
        let orientation = Quat::from_rotation_arc(Vec3::NEG_Z, (target - position).normalize());
        self.bench().test().set_pose(hand, Pose { position, orientation, ..Pose::identity_valid() });
        self.bench().frames(40);
    }
}

impl Drop for Eye {
    fn drop(&mut self) {
        if let Some(test) = self.bench.as_ref().and_then(|b| b.test.as_ref()) {
            test.manager.set_compositor(None);
        }
        self.renderer.shutdown();
        self.bench = None;
    }
}

fn hand_at(hand: u32) -> Vec3 {
    HAND * Vec3::new(if hand == LEFT { -1.0 } else { 1.0 }, 1.0, 1.0)
}

struct Picture(Vec<u8>);

impl Picture {
    /// How much it differs from another one within some pixels of where the
    /// left eye sees this place, 0 to 255.
    fn differs(&self, other: &Picture, place: Vec3, within: i32) -> u8 {
        let [x, y] = pixel_of(place).map(|v| v as i32);
        let around = (-within..=within).flat_map(|dy| (-within..=within).map(move |dx| [x + dx, y + dy]));
        let inside = around.filter(|[x, y]| (0..SIZE[0] as i32).contains(x) && (0..SIZE[1] as i32).contains(y));
        let at = |[x, y]: [i32; 2]| (y as usize * SIZE[0] as usize + x as usize) * 4;
        inside.flat_map(|pixel| (at(pixel)..at(pixel) + 3).map(|i| self.0[i].abs_diff(other.0[i]))).max().unwrap_or(0)
    }
}

/// Where the left eye sees a place, in pixels.
fn pixel_of(place: Vec3) -> [f32; 2] {
    let turn = Quat::from_rotation_x(DOWN);
    let eye = HEAD + turn * Vec3::new(-0.0315, 0.0, 0.0);
    let seen = turn.inverse() * (place - eye);
    [SIZE[0] as f32 / 2.0 + seen.x / -seen.z * FOCAL, SIZE[1] as f32 / 2.0 - seen.y / -seen.z * FOCAL]
}

/// An overlay of a made-up program in the room, with a picture on it.
struct Window {
    overlay: Overlay,
    _program: Program,
    _chain: OpenSwapchain,
    _device: Direct3D11,
}

impl Window {
    const PIXELS: [u32; 2] = [640, 400];

    fn new(name: &str, size: [u32; 2], paint: impl Fn(f32, f32) -> [u8; 4]) -> Self {
        let program = Program::start(name, AppKind::Overlay);
        let session = &program.session;
        let gpu = Gpu::new(Adapter::Luid(session.link().display().and_then(|d| d.adapter_luid).expect("the compositor's adapter"))).unwrap();
        let device = Direct3D11::new(&gpu.device).unwrap();
        device.import_fence(session.take_fence().unwrap()).unwrap();
        let [width, height] = size;
        let request = SwapchainRequest { mip_count: 5, images: 1, ..SwapchainRequest::new(width, height, 1, RGBA8_SRGB) };
        let chain = session.open_swapchain(&device, request).unwrap();
        let pointer = chain.images.native()[0] as *mut c_void;
        // SAFETY: the number is a pointer to the texture, which lives as long
        // as `chain`.
        let texture = unsafe { ID3D11Texture2D::from_raw_borrowed(&pointer) }.expect("a texture");
        let target = Target::new(&gpu, texture, DXGI_FORMAT_R8G8B8A8_UNORM_SRGB).unwrap();
        let places = (0..height).flat_map(|y| (0..width).map(move |x| ((x as f32 + 0.5) / width as f32, (y as f32 + 0.5) / height as f32)));
        let pixels: Vec<u8> = places.flat_map(|(u, v)| paint(u, v)).collect();
        gpu.publish(&Canvas::with_pixels(&gpu, width, height, &pixels).unwrap(), &target);
        let image = chain.swapchain.next_image(Duration::from_secs(1)).unwrap();
        let drawn = session.signal(&device).unwrap();
        let overlay = session.create_overlay(&format!("{name}.main"), name, OverlayPurpose::World).unwrap();
        overlay.set_image(&chain.swapchain, image, 0, drawn).unwrap();
        Self { overlay, _program: program, _chain: chain, _device: device }
    }

    /// Put it straight ahead of the user, this far away.
    fn put(&self, distance: f32) {
        let transform = Placement::new(Vec3::new(0.0, HEAD.y - 0.14 * distance, -distance), Quat::IDENTITY).rows();
        let anchor = OverlayAnchor::Room { transform, seated: false };
        self.overlay.set_state(&OverlayState { visible: true, anchor, width_m: distance.max(0.8), ..OverlayState::default() }).unwrap();
    }

    /// Let hands point at it, or go through it.
    fn listen(&self, listens: bool) {
        self.overlay.set_input(OverlayInput { mouse: listens, always: listens, ..OverlayInput::default() }).unwrap();
    }

    fn hide(&self) {
        self.overlay.set_state(&OverlayState::default()).unwrap();
    }
}

/// A dark stick in place of a controller, which ends where the ray starts.
fn stick(hand: u32) -> Window {
    let window = Window::new(&format!("stick{hand}"), [32, 128], |u, v| {
        let off = ((u - 0.5) * 0.25).hypot((v - v.clamp(0.13, 0.87)).abs());
        if off < 0.12 { [52, 56, 64, 255] } else { [0; 4] }
    });
    let flat = Placement::new(Vec3::new(0.0, 0.0, 0.07), Quat::from_rotation_x(-std::f32::consts::FRAC_PI_2));
    let anchor = OverlayAnchor::Device { index: hand, transform: flat.rows() };
    window.overlay.set_state(&OverlayState { visible: true, anchor, width_m: 0.035, premultiplied: true, ..OverlayState::default() }).unwrap();
    window
}

fn srgb(color: [f32; 3]) -> [u8; 4] {
    let [r, g, b] = color.map(|c| (c.clamp(0.0, 1.0) * 255.0) as u8);
    [r, g, b, 255]
}

fn mix(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    std::array::from_fn(|i| a[i] + (b[i] - a[i]) * t.clamp(0.0, 1.0))
}

/// A page with some lines of text.
fn white(u: f32, v: f32) -> [u8; 4] {
    let row = (v - 0.16) / 0.075;
    let long = 0.55 + 0.3 * (row.floor() * 2.1).sin();
    let text = row > 0.0 && row < 10.0 && row.fract() < 0.2 && (0.08..long).contains(&u);
    srgb(if v < 0.07 { [0.9, 0.91, 0.93] } else if text { [0.72, 0.74, 0.78] } else { [0.98; 3] })
}

/// An evening by a lake.
fn photo(u: f32, v: f32) -> [u8; 4] {
    let (top, middle, low) = ([0.18, 0.28, 0.5], [0.9, 0.55, 0.36], [0.98, 0.83, 0.58]);
    let sky = if v < 0.33 { mix(top, middle, v / 0.33) } else { mix(middle, low, (v - 0.33) / 0.22) };
    let hills = 0.5 + 0.05 * (u * 9.0 + 1.0).sin() + 0.025 * (u * 23.0).sin();
    let forest = 0.6 + 0.04 * (u * 7.0 + 4.0).sin() + 0.02 * (u * 31.0 + 1.0).sin();
    let ripples = 0.9 + 0.12 * (v * 230.0 + 3.0 * (u * 14.0).sin()).sin();
    srgb(match () {
        () if v > 0.74 => mix([0.68, 0.56, 0.58], [0.2, 0.36, 0.5], (v - 0.74) / 0.26).map(|c| c * ripples),
        () if v > forest => [0.2, 0.32, 0.29],
        () if v > hills => [0.42, 0.36, 0.52],
        () => sky,
    })
}

fn dark(_: f32, v: f32) -> [u8; 4] {
    srgb(if v < 0.07 { [0.13, 0.14, 0.16] } else { [0.085, 0.09, 0.105] })
}

/// How strong a part of the pointer is at this moment, 0 while it is hidden.
fn strength(bench: &Bench, name: &str) -> f32 {
    let state = bench.overlay(name).state;
    if state.visible { state.color[3] } else { 0.0 }
}

/// The beam of the hand that is the mouse, which is the brighter one.
fn bright(bench: &Bench) -> &'static str {
    if strength(bench, "beam.1") > strength(bench, "beam.2") { "beam.1" } else { "beam.2" }
}

/// Where a beam begins and ends.
fn ends(bench: &Bench, beam: &OverlayState) -> [Vec3; 2] {
    let (base, transform) = match &beam.anchor {
        OverlayAnchor::Room { transform, .. } => (bench.test().room().standing_origin(), transform),
        OverlayAnchor::Device { index, transform } => {
            let pose = bench.test().device(*index).pose();
            ((pose.position, pose.orientation), transform)
        }
    };
    let place = Placement::new(base.0, base.1).then(&Placement::from_rows(transform));
    let half = place.rotation() * Vec3::Y * beam.width_m * beam.aspect(RAYS_SIZE).expect("it has a size") / 2.0;
    [place.translation() - half, place.translation() + half]
}

const LIGHTS: [&str; 3] = ["beam.1", "beam.2", "cursor"];

#[test]
fn the_light_of_the_hands_goes_out_softly_after_the_dashboard_and_nothing_is_left() {
    for still in [false, true] {
        let bench = Bench::start();
        std::fs::write(bench.folder.join("ui.toml"), format!("reduce_motion = {still}\n")).unwrap();
        bench.open();
        bench.point_at(RIGHT, "settings");
        let before = LIGHTS.map(|name| strength(&bench, name));
        assert!(before.iter().all(|strength| *strength > 0.2), "{before:?}");
        // Close it, and watch.
        let mut seen = Vec::new();
        bench.test().set_input(RIGHT, "/input/system/click", 1.0);
        let start = Instant::now();
        while !bench.visible().is_empty() || bench.seen().open {
            assert!(start.elapsed() < Duration::from_secs(5), "{:?} is still there", bench.visible());
            seen.push((bench.visible().iter().any(|name| name == "main"), LIGHTS.map(|name| strength(&bench, name))));
            if start.elapsed() > Duration::from_millis(30) {
                bench.test().set_input(RIGHT, "/input/system/click", 0.0);
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        for (light, name) in LIGHTS.iter().enumerate() {
            let strengths: Vec<f32> = seen.iter().map(|(_, lights)| lights[light]).collect();
            assert!(strengths.windows(2).all(|pair| pair[1] <= pair[0] + 1e-6), "{name} only gets weaker: {strengths:?}");
            let between = seen.iter().any(|(panel, lights)| !panel && lights[light] > 0.0 && lights[light] < before[light] - 1e-3);
            assert_eq!(between, !still, "{name} with reduce_motion = {still}: {strengths:?}");
        }
        // The frame that hid the last of it comes to its end, and then it
        // costs nothing any more.
        std::thread::sleep(Duration::from_millis(300));
        let frames = bench.seen().frames;
        std::thread::sleep(Duration::from_millis(300));
        assert_eq!(bench.seen().frames, frames, "nothing is drawn any more");
    }
}

#[test]
fn a_ray_ends_exactly_where_the_cursor_is() {
    for steadiness in [Steadiness::Normal, Steadiness::Off] {
        let mut options = TestOptions::default();
        options.config.dashboard.desktop.steadiness = steadiness;
        let bench = Bench::with(options);
        bench.open();
        for name in ["settings", "library", "quick", "menu"] {
            bench.point_at(RIGHT, name);
            let ray = bench.overlay(bright(&bench)).state;
            assert_eq!(matches!(ray.anchor, OverlayAnchor::Room { .. }), steadiness == Steadiness::Normal);
            let end = ends(&bench, &ray)[1];
            let OverlayAnchor::Room { transform, .. } = bench.overlay("cursor").state.anchor else { panic!("it is in the room") };
            let (origin, turn) = bench.test().room().standing_origin();
            // The cursor lies a bit before the panel.
            let place = Placement::new(origin, turn).then(&Placement::from_rows(&transform).then(&Placement::new(Vec3::Z * -0.003, Quat::IDENTITY)));
            assert!(end.distance(place.translation()) < 2e-3, "{name}, {steadiness:?}: {end} {}", place.translation());
        }
    }
}

#[test]
fn a_hand_that_loses_tracking_leaves_its_light_where_it_was_until_that_is_out() {
    let mut options = TestOptions::default();
    // Then a beam hangs on the controller, which is nowhere all of a sudden.
    options.config.dashboard.desktop.steadiness = Steadiness::Off;
    let bench = Bench::with(options);
    bench.open();
    bench.point_at(RIGHT, "settings");
    let name = bright(&bench);
    let (before, there) = (strength(&bench, name), ends(&bench, &bench.overlay(name).state));
    bench.test().set_pose(RIGHT, Pose { result: TrackingResult::Lost, ..Pose::identity_valid() });
    let (start, mut seen) = (Instant::now(), Vec::new());
    while bench.overlay(name).state.visible {
        assert!(start.elapsed() < Duration::from_secs(5), "it is still there: {seen:?}");
        let state = bench.overlay(name).state;
        if state.visible && state.color[3] < before - 1e-3 {
            assert!(matches!(state.anchor, OverlayAnchor::Room { .. }), "{:?}", state.anchor);
            let now = ends(&bench, &state);
            assert!(now[0].distance(there[0]) < 5e-3 && now[1].distance(there[1]) < 5e-3, "{now:?} {there:?}");
            seen.push(state.color[3]);
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    assert!(!seen.is_empty() && seen.windows(2).all(|pair| pair[1] <= pair[0]), "it only gets weaker: {seen:?}");
}

#[test]
fn a_ray_and_its_cursor_can_be_seen_on_anything_at_any_distance() {
    let eye = Eye::open();
    let _sticks = [stick(LEFT), stick(RIGHT)];
    // The left hand hangs down.
    eye.point(LEFT, Vec3::new(-0.3, 0.0, -0.4));
    for (name, paint) in [("dark", dark as fn(f32, f32) -> [u8; 4]), ("white", white), ("photo", photo)] {
        let window = Window::new(name, Window::PIXELS, paint);
        for distance in [0.5, 1.5, 4.0] {
            window.put(distance);
            let target = Vec3::new(0.05 * distance, HEAD.y - 0.1 * distance, -distance);
            eye.point(RIGHT, target);
            let without = eye.look(&format!("{name}-{distance}-without"));
            window.listen(true);
            wait_until("the hand has its light", || eye.see().differs(&without, target, 6) > 60);
            eye.bench().frames(30);
            let with = eye.look(&format!("{name}-{distance}"));
            let hand = hand_at(RIGHT);
            let long = target.distance(hand);
            let at = |along: f32| hand + (target - hand) * (along / long);
            for along in [0.1, 0.2, long * 0.7, long * 0.9] {
                let differs = with.differs(&without, at(along), 3);
                assert!(differs > 25, "the ray on {name} at {distance} m, {along} m from the hand: {differs}");
            }
            assert!(with.differs(&without, at(0.012), 2) < 4, "nothing right in front of the hand");
            eye.bench().trigger(RIGHT, 1.0);
            eye.look(&format!("{name}-{distance}-pressed"));
            eye.bench().trigger(RIGHT, 0.0);
            window.listen(false);
            wait_until("nothing is left of it", || eye.see().differs(&without, target, 10) == 0);
        }
        window.hide();
    }
}

#[test]
fn both_hands_point_at_the_dashboard_and_at_nothing() {
    let eye = Eye::open();
    let _sticks = [stick(LEFT), stick(RIGHT)];
    eye.bench().open();
    let surfaces = eye.bench().seen().surfaces;
    let (_, panel) = surfaces.iter().find(|(part, _)| *part == Part::Panel).expect("the panel is shown");
    eye.point(RIGHT, panel.point(Vec2::new(0.52, 0.6)));
    eye.point(LEFT, panel.point(Vec2::new(0.35, 0.75)));
    eye.look("dashboard-both");
    eye.point(LEFT, Vec3::new(-1.0, 1.9, -1.6));
    eye.point(RIGHT, Vec3::new(1.05, 2.0, -1.7));
    eye.look("dashboard-nothing");
    // Beside the dashboard the whole ray can be seen, and how it goes out.
    let head = Quat::from_rotation_y(-0.7) * Quat::from_rotation_x(DOWN);
    eye.bench().test().set_pose(HEADSET, Pose { position: HEAD, orientation: head, ..Pose::identity_valid() });
    eye.point(RIGHT, Vec3::new(1.6, 1.25, -1.9));
    eye.look("nothing");
}
