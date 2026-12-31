//! What the user sees: the dashboard, drawn by the compositor that draws for
//! real headsets, into nothing but memory.
//!
//! With `OPENVRX_TEST_PICTURES` set to a folder, the pictures are kept there.
#![cfg(windows)]

mod bench;

use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use bench::{wait_until, Bench, TestOptions, TestRuntime, HEADSET, LEFT, RIGHT};
use glam::{Quat, Vec2, Vec3};
use openvrx_compositor::api::CompositorApi;
use openvrx_compositor::gpu::AdapterChoice;
use openvrx_compositor::renderer::{Renderer, RendererOptions};
use openvrx_config::OutputChoice;
use openvrx_core::pose::Pose;
use openvrx_core::time::shared_now_ns;
use openvrx_dashboard::pointer::Part;
use openvrx_dashboard::state::Page;
use openvrx_ipc::shared::{mirror_block_name, MirrorBlock, MirrorRequest, SharedBlock, MIRROR_LEFT};
use openvrx_ipc::status::{ApplicationEntry, ApplicationSource};

const SIZE: [u32; 2] = [1200, 1200];

struct Headset {
    bench: Option<Bench>,
    renderer: Arc<Renderer>,
    view: SharedBlock<MirrorBlock>,
    /// One headset at a time: the picture's shared memory has one name per
    /// process.  Let go last.
    _turn: MutexGuard<'static, ()>,
}

static TURN: Mutex<()> = Mutex::new(());

impl Headset {
    fn start() -> Self {
        // A test that failed while it held the turn leaves nothing behind.
        let turn = TURN.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        let mut options = TestOptions { panel: [1440, 1600], ..TestOptions::default() };
        options.config.output = OutputChoice::Nothing;
        // Plain colors, no background, and those of a day: the stock ones are
        // all black, like the dashboard.
        options.config.environment.background = String::new();
        options.config.environment.horizon = openvrx_config::HexColor([0xAC, 0xD1, 0xE9]);
        options.config.environment.ground = openvrx_config::HexColor([0xE8, 0xD0, 0xA9]);
        let test = TestRuntime::with(options);
        test.compositor.shutdown();
        let name = mirror_block_name();
        let mirror = SharedBlock::<MirrorBlock>::create(&name).expect("shared memory for the picture");
        mirror.publish();
        let view = SharedBlock::open(&name, true).expect("the same memory");
        let services = test.manager.compositor_services(Some(Arc::new(mirror)));
        let options = RendererOptions { adapter: AdapterChoice::First, assets: None, debug: false };
        let renderer = Renderer::start(services, options).expect("the compositor starts");
        test.manager.set_compositor(Some(Arc::clone(&renderer) as _));
        wait_until("the compositor knows the headset", || renderer.status().refresh_hz > 0.0);
        test.set_library(Ok(["Harbor", "Night Train", "Paper Planes", "Reef", "Workshop"].into_iter().map(application).collect()));
        Self { bench: Some(Bench::on(test)), renderer, view, _turn: turn }
    }

    fn bench(&self) -> &Bench {
        self.bench.as_ref().expect("it runs")
    }

    /// What the left eye sees from now on, four bytes for each pixel.
    fn look(&self) -> Vec<u8> {
        let asked_ns = shared_now_ns();
        let request = MirrorRequest { view: MIRROR_LEFT, width: SIZE[0], height: SIZE[1], fps: 120, ..MirrorRequest::default() };
        let (mut rgba, mut seen) = (Vec::new(), 0);
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(8) {
            let now_ns = shared_now_ns();
            let block: &MirrorBlock = &self.view;
            block.watch(request, now_ns);
            if let Some(info) = block.read(seen, now_ns, &mut rgba) {
                seen = info.number;
                if [info.width, info.height] == SIZE && info.at_ns > asked_ns + 50_000_000 {
                    return rgba;
                }
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        panic!("the headset shows nothing");
    }

    fn save(&self, name: &str) -> Vec<u8> {
        let rgba = self.look();
        if let Some(folder) = std::env::var_os("OPENVRX_TEST_PICTURES").map(PathBuf::from) {
            let picture = image::RgbaImage::from_raw(SIZE[0], SIZE[1], rgba.clone()).expect("a picture");
            let picture = image::DynamicImage::ImageRgba8(picture).to_rgb8();
            picture.save(folder.join(format!("{name}.png"))).expect("it is written");
        }
        rgba
    }

    /// Point at a button, knowing only what the dashboard says about itself.
    fn point_at(&self, hand: u32, name: &str) {
        let (panel, at) = self.bench().find(name);
        let part = match panel {
            openvrx_dashboard::easel::Panel::Main => Part::Panel,
            openvrx_dashboard::easel::Panel::Bar => Part::Bar,
            openvrx_dashboard::easel::Panel::Popover => Part::Popover,
            openvrx_dashboard::easel::Panel::Keyboard => Part::Keyboard,
            openvrx_dashboard::easel::Panel::Notice => Part::Notice,
            openvrx_dashboard::easel::Panel::Rail => Part::Rail,
            openvrx_dashboard::easel::Panel::Controls => Part::Controls,
            openvrx_dashboard::easel::Panel::Strip => Part::Strip,
        };
        let surfaces = self.bench().seen().surfaces;
        let (_, surface) = surfaces.iter().find(|(p, _)| *p == part).expect("it is shown");
        let size = panel.size();
        self.bench().point(hand, surface.point(Vec2::new(at.x / size.x, at.y / size.y)));
    }

    fn click(&self, name: &str) {
        self.point_at(RIGHT, name);
        self.bench().pull(RIGHT);
    }

    fn open(&self) {
        let bench = self.bench();
        bench.system_button();
        wait_until("the dashboard is open", || bench.seen().open && !bench.seen().surfaces.is_empty());
        bench.frames(30);
    }
}

impl Drop for Headset {
    fn drop(&mut self) {
        if let Some(test) = self.bench.as_ref().and_then(|b| b.test.as_ref()) {
            test.manager.set_compositor(None);
        }
        self.renderer.shutdown();
        self.bench = None;
    }
}

fn application(name: &str) -> ApplicationEntry {
    ApplicationEntry {
        key: name.to_lowercase(),
        name: name.into(),
        source: ApplicationSource::Steam,
        executable: None,
        image: None,
        hero: None,
        poster: None,
        logo: None,
        apis: Vec::new(),
        auto_launch: false,
        notes: Vec::new(),
        running: false,
        problem: None,
    }
}

/// Part of the pixels that are as dark as the panels and the tiles without a
/// picture on them.
fn dark(picture: &[u8]) -> f32 {
    let count = picture.chunks_exact(4).filter(|p| p.iter().take(3).all(|v| *v < 100)).count();
    count as f32 / (picture.len() / 4) as f32
}

/// Part of the pixels that differ clearly.
fn differs(a: &[u8], b: &[u8]) -> f32 {
    let pixels = a.chunks_exact(4).zip(b.chunks_exact(4));
    let other = pixels.filter(|(a, b)| a.iter().zip(*b).take(3).any(|(a, b)| a.abs_diff(*b) > 16)).count();
    other as f32 / (a.len() / 4) as f32
}

#[test]
fn the_headset_shows_the_dashboard_and_a_beam_on_a_button() {
    let headset = Headset::start();
    let test = headset.bench().test();
    test.set_pose(HEADSET, Pose { position: Vec3::new(0.0, 1.7, 0.0), orientation: Quat::from_rotation_x(-0.2), ..Pose::identity_valid() });
    headset.bench().point(LEFT, Vec3::new(-0.35, 0.2, -0.8));
    let before = headset.save("headset-closed");
    headset.open();
    headset.point_at(RIGHT, "settings");
    let open = headset.save("headset-beam-on-settings");
    // It is day around it, so whatever is dark is the dashboard.
    assert_eq!(dark(&before), 0.0);
    let covered = dark(&open);
    assert!((0.1..0.4).contains(&covered), "it covers {covered} of the picture");
    headset.bench().pull(RIGHT);
    assert_eq!(headset.bench().seen().page, Page::Settings(openvrx_dashboard::state::Section::Video));
    let settings = headset.save("headset-settings");
    assert!(differs(&open, &settings) > 0.02);
    headset.click("desktop");
    let bench = headset.bench();
    wait_until("the desktop is in the picture", || {
        // The made-up desktop is all blue.
        let picture = headset.look();
        picture.chunks_exact(4).filter(|p| p[2] > 120 && p[0] < 60 && p[1] < 80).count() > 100_000
    });
    headset.click("keyboard");
    headset.point_at(RIGHT, "key:Space");
    headset.save("headset-desktop-and-keyboard");
    headset.click("key:Hide");
    headset.click("library");
    headset.point_at(RIGHT, "app:reef");
    headset.save("headset-library");
    bench.system_button();
    wait_until("the dashboard is closed", || !bench.seen().open);
    let after = headset.save("headset-closed-again");
    let changed = differs(&before, &after);
    assert!(changed < 0.02, "{changed} of the picture is still another one");
}

/// A look in which the panel, the bar and the beam have styles of their own.
const STYLED: &str = "[elements.dash_panel]\nfill = \"#3A1F5C\"\ncorner = 0.0\nborder = \"#FFB000\"\nborder_width = 6.0\n\
                      [elements.dash_bar]\nfill = \"#203040\"\n\
                      [elements.dash_beam]\naccent = \"#FF3030\"\nsize = 3.0\n";

#[test]
fn styles_of_single_elements_reach_the_headset() {
    let headset = Headset::start();
    let test = headset.bench().test();
    test.set_pose(HEADSET, Pose { position: Vec3::new(0.0, 1.7, 0.0), orientation: Quat::from_rotation_x(-0.2), ..Pose::identity_valid() });
    headset.open();
    headset.point_at(RIGHT, "settings");
    let stock = headset.save("headset-look-stock");
    std::fs::write(headset.bench().folder.join("ui.toml"), STYLED).expect("the look is written");
    // The dashboard looks at the file every two seconds.
    wait_until("the new look is in the picture", || differs(&stock, &headset.look()) > 0.05);
    let styled = headset.save("headset-look-styled");
    // Purple where the panel was dark grey.
    let purple = styled.chunks_exact(4).map(|p| [p[0], p[1], p[2]].map(u16::from)).filter(|p| p[2] > p[1] + 25 && p[0] > p[1] + 10).count();
    assert!(purple > 50_000, "{purple} purple pixels");
}
