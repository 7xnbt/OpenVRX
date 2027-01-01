//! The icons in the status window over some seconds of made-up time, in an app
//! whose runtime is played by the test.

use std::cell::RefCell;
use std::collections::{BTreeSet, HashMap};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::mpsc::Sender;
use std::time::Instant;

use eframe::App as _;
use egui::{Context, FullOutput, RawInput, Shape, TextureId, TexturesDelta, ViewportId, ViewportInfo};
use openvrx_assets::tint::{DeviceIcon, Ground, IconColors};
use openvrx_assets::SteamVrInstall;
use openvrx_core::device::{DeviceAppearance, DeviceClass};
use openvrx_core::pose::TrackingResult;
use openvrx_core::runtime::RuntimeState;
use openvrx_core::DeviceSnapshot;
use openvrx_ipc::session::{AppApi, AppKind};
use openvrx_ipc::shared::SessionState;
use openvrx_ipc::status::SessionSummary;

use super::*;
use crate::backend::Conn;
use crate::devicon::DevicePicture;
use crate::live::LiveUpdate;
use crate::model::test_device;
use crate::skin::{IconAnimation, IconTint, Rgba8};

/// What paints the windows: one painter for all, as eframe has.
#[derive(Default)]
struct Painted {
    textures: HashMap<TextureId, u64>,
    /// Those that were painted and aren't there.
    missing: Vec<TextureId>,
    uploads: u32,
}

impl Painted {
    /// What egui_glow does: new textures, then the shapes, then those that go.
    fn paint(&mut self, shapes: &[egui::epaint::ClippedShape], delta: &TexturesDelta) {
        use std::hash::{DefaultHasher, Hash, Hasher};
        for (id, image) in &delta.set {
            let mut hasher = DefaultHasher::new();
            if let egui::ImageData::Color(image) = &image.image {
                image.pixels.hash(&mut hasher);
                self.uploads += 1;
            }
            self.textures.insert(*id, hasher.finish());
        }
        for id in shapes.iter().map(|shape| shape.shape.texture_id()) {
            if !self.textures.contains_key(&id) {
                self.missing.push(id);
            }
        }
        for id in &delta.free {
            self.textures.remove(id);
        }
    }
}

/// Of the monitor.
const SCALE: f32 = 1.5;

/// How an icon looks: its texture's picture, its place and its opacity.
type Look = (u64, [i32; 4], u8);

struct Bench {
    app: App,
    ctx: Context,
    runtime: Sender<Update>,
    painted: Rc<RefCell<Painted>>,
    folder: PathBuf,
    now: f64,
    minimized: bool,
}

/// What was seen for a while.
#[derive(Debug, Default)]
struct Seen {
    frames: u32,
    uploads: u32,
    /// How many ways each icon looked, from left to right.
    looks: Vec<usize>,
}

/// A device in each state, as the status window orders them.
fn devices() -> Vec<DeviceSnapshot> {
    let device = |id, class, change: fn(&mut DeviceSnapshot)| {
        let mut device = test_device(id, class);
        device.descriptor.appearance = DeviceAppearance { icon_driver: Some("none".into()), ..DeviceAppearance::default() };
        change(&mut device);
        device
    };
    vec![
        device(0, DeviceClass::HeadMountedDisplay, |_| {}),
        device(1, DeviceClass::Controller, |_| {}),
        device(2, DeviceClass::GenericTracker, |d| d.pose.result = TrackingResult::Uninitialized),
        device(3, DeviceClass::GenericTracker, |d| d.activated = false),
        device(4, DeviceClass::GenericTracker, |d| d.connected = false),
    ]
}

fn game(kind: AppKind, state: SessionState) -> LiveUpdate {
    let game = SessionSummary {
        session: 2,
        api: AppApi::OpenVr,
        kind,
        name: "A game".into(),
        app_key: "test.game".into(),
        pid: 4000,
        state,
        fps: 90.0,
        render_size: [0, 0],
    };
    LiveUpdate::Sessions(vec![game], None)
}

impl Bench {
    fn new(name: &str, mut prefs: Prefs) -> Bench {
        let folder = std::env::temp_dir().join(format!("openvrx-ui-moving-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        let runtime = folder.join("SteamVR");
        let icons = runtime.join("resources").join("icons");
        std::fs::create_dir_all(&icons).unwrap();
        for (kind, width) in [("headset", 100), ("controller", 64), ("tracker", 64)] {
            let pixel = |i: usize| {
                let (x, y) = ((i % width) as i32 - width as i32 / 2, (i / width) as i32 - 32);
                let level = 120 + (i % 61) as u8;
                [level, level + 40, 20, if x * x + y * y < 900 { 255 } else { 0 }]
            };
            let pixels = (0..width * 64).flat_map(pixel).collect();
            let png = openvrx_assets::Rgba { width: width as u32, height: 64, pixels }.to_png().unwrap();
            for state in ["ready", "off", "standby", "searching"] {
                std::fs::write(icons.join(format!("{kind}_status_{state}.png")), &png).unwrap();
            }
        }
        prefs.notices.level = crate::prefs::NoticeLevel::Errors;
        prefs.show_splash = false;
        prefs.guide_seen = true;
        let painted = Rc::new(RefCell::new(Painted::default()));
        let nobody = Endpoint::Unix(folder.join("nobody"));
        let args = Args { background: true, no_runtime: true, ..Args::default() };
        let ctx = Context::default();
        let loaded = Loaded { prefs, notice: None, save: false };
        let mut app = App::talking_to(nobody, ctx.clone(), args, Programs::default(), loaded, None, false);
        app.library = Arc::new(AssetLibrary::new(SteamVrInstall::from_locations(Some(runtime), &[])));
        app.icons = DeviceIcons::new(app.library.clone());
        app.first_room = first_room::FirstRoom::new(true);
        let (backend, runtime) = Backend::scripted();
        app.backend = backend;
        ctx.set_embed_viewports(false);
        let other = Rc::clone(&painted);
        Context::set_immediate_viewport_renderer(move |ctx, mut viewport| {
            let info = ViewportInfo { native_pixels_per_point: Some(SCALE), ..ViewportInfo::default() };
            let viewports = [(viewport.ids.this, info)].into_iter().collect();
            let input = RawInput { viewport_id: viewport.ids.this, viewports, ..RawInput::default() };
            let output = ctx.run(input, |ctx| (viewport.viewport_ui_cb)(ctx));
            other.borrow_mut().paint(&output.shapes, &output.textures_delta);
        });
        Bench { app, ctx, runtime, painted, folder, now: 1000.0, minimized: false }
    }

    fn say(&self, update: Update) {
        self.runtime.send(update).unwrap();
    }

    fn live(&self, update: LiveUpdate) {
        self.say(Update::Live(update));
    }

    /// The runtime is there with these devices, and the pictures of their
    /// icons are read.
    fn connect(&mut self, devices: Vec<DeviceSnapshot>) {
        self.say(Update::Conn(Conn::Connected));
        self.say(Update::Status { state: RuntimeState::Running, uptime_secs: 1.0, build_id: String::new() });
        self.say(Update::Devices(devices, Instant::now()));
        self.settle();
    }

    fn settle(&mut self) {
        let wanted = self.app.model.devices.len().max(5);
        let begun = Instant::now();
        while self.frame().1.len() < wanted {
            assert!(begun.elapsed().as_secs() < 20, "the icons are there");
            std::thread::sleep(Duration::from_millis(5));
            self.now += 0.01;
        }
        // The first frames ask for others by themselves.
        for _ in 0..20 {
            self.now += 0.5;
            self.frame();
        }
    }

    /// Draw a frame.  Returns when the next one is to come, and how each icon
    /// looks.
    fn frame(&mut self) -> (Duration, Vec<Look>) {
        let mut input = RawInput { time: Some(self.now), ..RawInput::default() };
        let info = ViewportInfo { minimized: Some(self.minimized), native_pixels_per_point: Some(SCALE), ..ViewportInfo::default() };
        input.viewports.insert(ViewportId::ROOT, info);
        let mut frame = eframe::Frame::_new_kittest();
        let output: FullOutput = self.ctx.run(input, |ctx| self.app.update(ctx, &mut frame));
        let mut painted = self.painted.borrow_mut();
        painted.paint(&output.shapes, &output.textures_delta);
        let mut looks = Vec::new();
        for clipped in &output.shapes {
            if let Shape::Mesh(mesh) = &clipped.shape {
                let textures = self.ctx.tex_manager();
                if textures.read().meta(mesh.texture_id).is_some_and(|texture| texture.name == "device-icon") {
                    let at = mesh.calc_bounds();
                    let place = [at.min.x, at.min.y, at.max.x, at.max.y].map(|side| (side * 100.0).round() as i32);
                    looks.push((painted.textures[&mesh.texture_id], place, mesh.vertices[0].color.a()));
                }
            }
        }
        (output.viewport_output[&ViewportId::ROOT].repaint_delay, looks)
    }

    /// Draw the frames that are asked for in the next seconds, as eframe
    /// does, and none besides.
    fn watch(&mut self, seconds: f64) -> Seen {
        self.watch_with(seconds, f64::INFINITY)
    }

    /// The same where something else has it drawn `every` so many seconds.
    fn watch_with(&mut self, seconds: f64, every: f64) -> Seen {
        let end = self.now + seconds;
        let mut seen = Seen::default();
        let mut looks: Vec<BTreeSet<Look>> = Vec::new();
        let uploads = self.painted.borrow().uploads;
        let mut other = self.now + every;
        while self.now < end {
            let (wait, icons) = self.frame();
            seen.frames += 1;
            looks.resize(looks.len().max(icons.len()), BTreeSet::new());
            for (known, look) in looks.iter_mut().zip(icons) {
                known.insert(look);
            }
            self.now = (self.now + wait.as_secs_f64().clamp(0.0005, seconds + 1.0)).min(other);
            if self.now == other {
                other += every;
            }
        }
        seen.uploads = self.painted.borrow().uploads - uploads;
        seen.looks = looks.into_iter().map(|looks| looks.len()).collect();
        seen
    }
}

impl Drop for Bench {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.folder);
    }
}

/// Icons as the user has them who missed their movement.
fn moving() -> Prefs {
    let mut prefs = Prefs::default();
    let icons = &mut prefs.skin.icons;
    (icons.size, icons.tint, icons.animation) = (41.0, IconTint::Gradient, IconAnimation::Breathe);
    (icons.animation_speed, icons.animation_strength, icons.gradient.animate) = (0.59, 0.38, true);
    icons.gradient.stops = vec![Rgba8([247, 247, 247, 255]), Rgba8([169, 199, 222, 255])];
    prefs
}

/// The app with the devices, and a game that is running.
fn beside_a_game(name: &str, prefs: Prefs) -> Bench {
    let mut bench = Bench::new(name, prefs);
    bench.connect(devices());
    bench.live(game(AppKind::Scene, SessionState::Focused));
    bench.watch(1.0);
    bench
}

#[test]
fn icons_go_on_moving_beside_a_game_with_few_frames() {
    let mut bench = Bench::new("game", moving());
    bench.connect(devices());
    let before = bench.watch(4.0);
    bench.live(game(AppKind::Scene, SessionState::Focused));
    bench.watch(1.0);
    // Nothing else asks for a frame.
    let beside = bench.watch(4.0);
    assert!((76..=84).contains(&beside.frames), "20 a second: {beside:?}");
    let [headset, controller, searching, standby, off] = beside.looks[..] else { panic!("{beside:?}") };
    assert!(headset > 60 && controller > 60 && standby > 60, "they move with every frame: {beside:?}");
    assert!(searching > 10, "it blinks: {beside:?}");
    assert_eq!(off, 1, "a device that is off stands still");
    assert!((64..=96).contains(&beside.uploads), "the colors of four icons, five times a second: {beside:?}");
    bench.live(LiveUpdate::Sessions(Vec::new(), None));
    bench.watch(1.0);
    let after = bench.watch(4.0);
    assert!(before.frames > 2 * beside.frames && after.frames > 2 * beside.frames, "{before:?}, {after:?}");
}

#[test]
fn a_window_that_is_drawn_for_something_else_has_its_icons_painted_no_more_often() {
    let mut bench = beside_a_game("drawn", moving());
    let (uploads, mut looks) = (bench.painted.borrow().uploads, BTreeSet::new());
    // A new picture in the VR View has it drawn.
    for _ in 0..400 {
        looks.insert(bench.frame().1[0]);
        bench.now += 0.01;
    }
    assert!((70..=81).contains(&looks.len()), "{}", looks.len());
    assert!(bench.painted.borrow().uploads - uploads <= 4 * 4 * 6);
}

/// A frame of the status window draws the VR View as well, which the card's
/// time is too good for.
#[test]
fn icons_move_with_the_frames_of_other_windows_and_ask_for_none_then() {
    let mut bench = beside_a_game("often", moving());
    for a_second in [60.0, 90.0, 144.0] {
        bench.watch_with(1.0, 1.0 / a_second);
        let seen = bench.watch_with(4.0, 1.0 / a_second);
        assert!(f64::from(seen.frames) <= 4.0 * a_second + 4.0, "{a_second}: {seen:?}");
        assert!(seen.looks[0] > 60, "{a_second}: {seen:?}");
    }
    // The pictures end, and nothing else has it drawn.
    let ended = bench.watch(1.0);
    assert!(ended.looks[0] > 10, "{ended:?}");
    let alone = bench.watch(4.0);
    assert!((76..=84).contains(&alone.frames), "{alone:?}");
    // What the runtime tells doesn't count.
    let told = bench.watch_with(4.0, 1.0 / 6.0);
    assert!((96..=112).contains(&told.frames) && told.looks[0] > 60, "{told:?}");
}

#[test]
fn colors_that_move_alone_are_drawn_no_more_often_than_they_change() {
    let mut prefs = moving();
    (prefs.skin.icons.animation, prefs.skin.icons.blink) = (IconAnimation::Still, false);
    let mut bench = beside_a_game("colors", prefs);
    let seen = bench.watch(4.0);
    assert!((18..=24).contains(&seen.frames) && seen.looks[0] > 15, "{seen:?}");
    // Those that are further apart change faster.
    bench.app.prefs.skin.icons.gradient.stops = vec![Rgba8([0, 0, 0, 255]), Rgba8([255, 255, 255, 255])];
    bench.watch(1.0);
    let seen = bench.watch(4.0);
    assert!((38..=44).contains(&seen.frames) && seen.looks[0] > 30, "{seen:?}");
}

#[test]
fn nothing_is_drawn_for_icons_that_nobody_can_see() {
    let mut bench = beside_a_game("minimized", moving());
    bench.minimized = true;
    bench.watch(1.0);
    let seen = bench.watch(4.0);
    assert!(seen.frames <= 5 && seen.uploads == 0, "only what is drawn once a second anyway: {seen:?}");
}

/// In a process of its own, because the switch is one for all.
#[test]
fn icons_stand_still_beside_a_game_with_less_motion() {
    let mut command = std::process::Command::new(std::env::current_exe().expect("this program"));
    command.args(["--exact", "app::moving::with_less_motion", "--ignored"]);
    let output = command.output().expect("it starts");
    let said = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success() && said.contains("1 passed"), "{said}");
}

#[test]
#[ignore = "started by another test"]
fn with_less_motion() {
    let mut bench = beside_a_game("still", Prefs { reduce_motion: true, ..moving() });
    let seen = bench.watch(4.0);
    assert!(seen.frames <= 5 && seen.looks == [1; 5], "{seen:?}");
}

/// The windows beside the status window are painted first, and free what was
/// given up until then.
#[test]
fn a_texture_stays_while_the_frame_that_has_it_is_painted() {
    let mut bench = Bench::new("texture", moving());
    bench.connect(devices());
    let (ctx, icons, skin) = (bench.ctx.clone(), &mut bench.app.icons, moving().skin.icons);
    let palette = theme::palette();
    let colors = IconColors::new(&palette, &skin, Ground::of(egui::Color32::WHITE), None);
    let mut frame = |step: &mut dyn FnMut(&Context, &mut DeviceIcons)| {
        let output = ctx.run(RawInput { time: Some(5000.0), ..RawInput::default() }, |ctx| {
            step(ctx, icons);
            ctx.show_viewport_immediate(ViewportId::from_hash_of("another window"), ViewportBuilder::default(), |_, _| {});
        });
        bench.painted.borrow_mut().paint(&output.shapes, &output.textures_delta);
    };
    let paint = |ctx: &Context, icons: &mut DeviceIcons, device: &DeviceSnapshot, color: Option<Rgba8>| {
        let (own, begun) = (DeviceIcon { color, ..DeviceIcon::default() }, Instant::now());
        loop {
            if let DevicePicture::Icon(icon) = icons.get(ctx, device, 77.0, &colors, palette.hmd, &own) {
                let place = egui::Rect::from_min_size(egui::Pos2::ZERO, icon.size);
                ctx.debug_painter().image(icon.texture.id(), place, place, egui::Color32::WHITE);
                return;
            }
            assert!(begun.elapsed().as_secs() < 20, "it is read");
            std::thread::sleep(Duration::from_millis(1));
        }
    };
    let devices = devices();
    // The second one is read after the first was painted.
    frame(&mut |ctx, icons| devices[..2].iter().for_each(|device| paint(ctx, icons, device, None)));
    // More than are kept.
    frame(&mut |ctx, icons| (0..200).for_each(|red| paint(ctx, icons, &devices[0], Some(Rgba8([red, 0, 0, 255])))));
    assert_eq!(bench.painted.borrow().missing, []);
}
