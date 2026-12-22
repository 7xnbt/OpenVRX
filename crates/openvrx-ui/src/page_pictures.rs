//! Saves pictures of Settings pages without opening a window, to look at them
//! after a change of the looks:
//!
//! ```text
//! OVX_PAGE_PICTURES=<folder> cargo test -p openvrx-ui --lib page_pictures -- --ignored
//! ```
//!
//! `OVX_STEAM_ART` may name a folder of Steam's library cache, whose pictures
//! the sample application gets then.  With `OVX_STEAMVR_ART` set, devices show
//! the icons of the SteamVR on this PC; such pictures are only for looking.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use egui::{RawInput, Rect, Vec2, ViewportInfo};
use openvrx_assets::{AssetLibrary, SteamVrInstall};
use openvrx_brand::theme;
use openvrx_dashboard::gpu::{Adapter, Canvas, Gpu, Painter};
use openvrx_ipc::session::AppApi;
use openvrx_ipc::status::{ApplicationEntry, ApplicationSource};
use openvrx_ipc::tools::{BaseStationRow, BaseStationsStatus, Dongle, FirmwareDevice, FirmwareStatus, FirmwareStep, PairingStatus};

use crate::app::RuntimeView;
use crate::backend::{Backend, Conn};
use crate::model::Model;
use crate::page::Page;
use crate::pages::{PageCtx, PageState};
use crate::prefs::Prefs;
use crate::render::Renderer;
use crate::skin::Skin;
use crate::themes::built_in;
use crate::windows::base_stations::Stations;
use crate::windows::device_tools::DeviceTools;
use crate::windows::firmware::Firmware;
use crate::windows::pairing::Pairing;
use crate::windows::settings::SettingsWindow;

/// The Settings window's size when it is opened for the first time, and more
/// below it.
const SIZE: Vec2 = Vec2::new(800.0, 760.0);
const SCALE: f32 = 1.5;

fn entry(number: u32, name: &str, art: Option<&Path>) -> ApplicationEntry {
    let file = |name: &str| art.map(|folder| folder.join(name)).filter(|path| path.is_file()).map(|path| path.to_string_lossy().into_owned());
    ApplicationEntry {
        key: format!("steam.app.{number}"),
        name: name.into(),
        source: ApplicationSource::Steam,
        executable: Some(r"C:\Games\Sample\Sample.exe".into()),
        image: file("library_hero.jpg"),
        hero: file("library_hero.jpg"),
        poster: None,
        logo: file("logo.png"),
        apis: vec![AppApi::OpenVr],
        running: false,
        problem: None,
        auto_launch: false,
        notes: Vec::new(),
    }
}

/// What a picture is of.
#[derive(Clone, Copy)]
enum Of<'a> {
    /// A page of the Settings window, scrolled down this far.
    Page(Page, f32),
    /// The page of an application.
    App(&'a str),
    /// A window of its own.
    Window(fn(&mut egui::Ui, &mut PageCtx<'_>)),
}

/// Made-up devices for the tool windows.
fn tools() -> DeviceTools {
    let step = FirmwareStep { part: "Main firmware".into(), existing: 1_592_875_850, required: 1_632_944_442, ..Default::default() };
    let device = |name: &str, serial: &str| FirmwareDevice { name: name.into(), serial: serial.into(), ..Default::default() };
    let firmware = FirmwareStatus {
        steamvr: Some(r"C:\Steam\steamapps\common\SteamVR".into()),
        problem: None,
        devices: vec![
            FirmwareDevice { steps: vec![step], ..device("VIVE Tracker 3.0", "LHR-SAMPLE1") },
            device("Index Controller (left)", "LHR-SAMPLE2"),
            FirmwareDevice { problem: Some("main firmware needs an update that OpenVRX can't run".into()), ..device("Vive Controller", "LHR-SAMPLE3") },
        ],
    };
    let dongle = |serial: &str, connected: &str| Dongle { serial: serial.into(), connected_serial: connected.into(), ..Default::default() };
    let pairing = PairingStatus { available: true, dongles: vec![dongle("SAMPLE-A", "LHR-SAMPLE1"), dongle("SAMPLE-B", "")], ..Default::default() };
    let station = |name: &str, model: &str, address| BaseStationRow {
        name: name.into(),
        model: Some(model.into()),
        address: Some(address),
        can_power: true,
        is_v2: model == "2.0",
        tracked: true,
        heard_now: true,
        ..Default::default()
    };
    let stations = BaseStationsStatus { bluetooth_problem: None, stations: vec![station("LHB-SAMPLE1", "2.0", 1), station("HTC BS SAMPLE2", "1.0", 2)] };
    DeviceTools { pairing: Pairing::showing(pairing), firmware: Firmware::showing(firmware), stations: Stations::showing(stations) }
}

/// Draw something until its pictures are there and nothing moves any more.
fn picture(gpu: &Gpu, prefs: &mut Prefs, model: &Model, of: Of<'_>, file: &Path) {
    let ctx = egui::Context::default();
    theme::install_look(&ctx, &prefs.appearance());
    let backend = Backend::start(ctx.clone(), nowhere());
    let art = if std::env::var_os("OVX_STEAMVR_ART").is_some() { SteamVrInstall::discover(None) } else { SteamVrInstall::default() };
    let library = Arc::new(AssetLibrary::new(art));
    let renderer = Arc::new(Mutex::new(Renderer::new(Arc::clone(&library))));
    let mut state = PageState::default();
    state.tools = tools();
    let mut settings = SettingsWindow::default();
    let mut scroll = 0.0;
    match of {
        Of::Page(page, down) => (settings.page, scroll) = (page, down),
        Of::App(key) => (settings.page, state.apps.open) = (Page::Apps, Some(key.to_owned())),
        Of::Window(_) => {}
    }
    let mut painter = Painter::new(gpu).unwrap();
    let pixels = (SIZE * SCALE).round();
    let canvas = Canvas::new(gpu, pixels.x as u32, pixels.y as u32).unwrap();
    for pass in 0..60 {
        let now = 1.0 + f64::from(pass) * 0.1;
        let info = ViewportInfo { native_pixels_per_point: Some(SCALE), focused: Some(true), ..Default::default() };
        let input = RawInput {
            viewports: std::iter::once((egui::ViewportId::ROOT, info)).collect(),
            screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, SIZE)),
            max_texture_side: Some(8192),
            time: Some(now),
            focused: true,
            // The mouse is over the page, and its wheel turns once.
            events: if scroll > 0.0 && pass == 5 {
                let wheel = egui::Event::MouseWheel { unit: egui::MouseWheelUnit::Point, delta: egui::vec2(0.0, -scroll), modifiers: Default::default() };
                vec![egui::Event::PointerMoved((SIZE * 0.6).to_pos2()), wheel]
            } else {
                Vec::new()
            },
            ..Default::default()
        };
        let output = ctx.run(input, |ctx| {
            egui::CentralPanel::default().frame(egui::Frame::new().fill(theme::palette().bg0)).show(ctx, |ui| {
                let mut page = PageCtx {
                    model,
                    backend: &backend,
                    prefs: &mut *prefs,
                    state: &mut state,
                    now,
                    view: RuntimeView::Running,
                    actions: &mut Vec::new(),
                    daemon_exe: None,
                    library: &library,
                    renderer: &renderer,
                    skin_error: None,
                    font_problem: None,
                };
                match of {
                    Of::Window(show) => show(ui, &mut page),
                    Of::Page(..) | Of::App(_) => settings.show(ui, &mut page),
                }
            });
        });
        painter.update(gpu, &output.textures_delta).unwrap();
        let shapes = ctx.tessellate(output.shapes, output.pixels_per_point);
        painter.paint(gpu, &canvas, &shapes, output.pixels_per_point).unwrap();
        painter.forget(&output.textures_delta.free);
        std::thread::sleep(Duration::from_millis(80));
    }
    let bytes: Vec<u8> = canvas.read(gpu).unwrap().chunks_exact(4).flat_map(|p| [p[0], p[1], p[2]]).collect();
    image::save_buffer(file, &bytes, pixels.x as u32, pixels.y as u32, image::ExtendedColorType::Rgb8).unwrap();
}

/// A runtime that isn't there.
fn nowhere() -> openvrx_ipc::Endpoint {
    let name = format!("openvrx-page-pictures-{}", std::process::id());
    #[cfg(windows)]
    return openvrx_ipc::Endpoint::NamedPipe(format!(r"\\.\pipe\{name}"));
    #[cfg(not(windows))]
    return openvrx_ipc::Endpoint::Unix(std::env::temp_dir().join(name));
}

#[test]
#[ignore = "only makes pictures"]
fn page_pictures() {
    let folder = PathBuf::from(std::env::var_os("OVX_PAGE_PICTURES").expect("OVX_PAGE_PICTURES names a folder"));
    let art = std::env::var_os("OVX_STEAM_ART").map(PathBuf::from);
    let gpu = Gpu::new(Adapter::Software).unwrap();
    let mut model = Model::default();
    (model.conn, model.config) = (Conn::Connected, Some(Default::default()));
    let applications = vec![entry(1, "Sample game", art.as_deref()), entry(2, "Clay", None), entry(3, "Workshop 7", None)];
    model.live.applications = Some(Ok(applications));
    for theme in built_in(&Skin::default()) {
        let mut prefs = Prefs::default();
        theme.apply(&mut prefs);
        let name = theme.name.to_lowercase().replace(' ', "-");
        picture(&gpu, &mut prefs, &model, Of::App("steam.app.1"), &folder.join(format!("pc-{name}-app.png")));
    }
    let mut prefs = Prefs::default();
    let save = |prefs: &mut Prefs, of, name: &str| picture(&gpu, prefs, &model, of, &folder.join(format!("pc-{name}.png")));
    save(&mut prefs, Of::Page(Page::Apps, 0.0), "library");
    save(&mut prefs, Of::Page(Page::Personalize, 0.0), "themes");
    save(&mut prefs, Of::Page(Page::Personalize, 1200.0), "personalize-lower");
    save(&mut prefs, Of::Page(Page::Video, 0.0), "video");
    save(&mut prefs, Of::Page(Page::Video, 700.0), "video-lower");
    save(&mut prefs, Of::Page(Page::Bluetooth, 0.0), "bluetooth");
    save(&mut prefs, Of::Window(crate::windows::pairing::show), "window-pairing");
    save(&mut prefs, Of::Window(crate::windows::firmware::show), "window-firmware");
    save(&mut prefs, Of::Window(crate::windows::base_stations::show), "window-base-stations");
    prefs.advanced = true;
    save(&mut prefs, Of::Page(Page::Tracking, 0.0), "tracking-off");
    let mut filtered = Model::default();
    (filtered.conn, filtered.config) = (Conn::Connected, Some(Default::default()));
    if let Some(config) = &mut filtered.config {
        config.tracking.driver_devices = true;
    }
    picture(&gpu, &mut prefs, &filtered, Of::Page(Page::Tracking, 0.0), &folder.join("pc-tracking.png"));
    save(&mut prefs, Of::App("steam.app.2"), "app-advanced-no-art");
}

/// The Dashboard page with its preview, for a few themes and layouts.
#[test]
#[ignore = "only makes pictures"]
fn dashboard_pictures() {
    use openvrx_config::{Covers, DashboardColors, RailButton, RailSide, TileSize};

    let folder = PathBuf::from(std::env::var_os("OVX_PAGE_PICTURES").expect("OVX_PAGE_PICTURES names a folder"));
    let gpu = Gpu::new(Adapter::Software).unwrap();
    let mut model = Model::default();
    (model.conn, model.config) = (Conn::Connected, Some(Default::default()));
    for theme in built_in(&Skin::default()).into_iter().filter(|theme| ["Coastal", "Lagoon", "Ember"].contains(&theme.name.as_str())) {
        let mut prefs = Prefs::default();
        theme.apply(&mut prefs);
        picture(&gpu, &mut prefs, &model, Of::Page(Page::Dashboard, 0.0), &folder.join(format!("pc-dashboard-{}.png", theme.name.to_lowercase())));
    }
    let mut prefs = Prefs::default();
    picture(&gpu, &mut prefs, &model, Of::Page(Page::Dashboard, 420.0), &folder.join("pc-dashboard-lower.png"));
    picture(&gpu, &mut prefs, &model, Of::Page(Page::Dashboard, 1300.0), &folder.join("pc-dashboard-lowest.png"));
    if let Some(config) = &mut model.config {
        let layout = &mut config.dashboard.layout;
        (layout.rail_side, layout.tiles, layout.covers, layout.shelf) = (RailSide::Right, TileSize::Large, Covers::Upright, false);
        (layout.programs, layout.recenter, config.dashboard.clock) = (false, false, false);
        layout.show(RailButton::Surroundings, false);
    }
    picture(&gpu, &mut prefs, &model, Of::Page(Page::Dashboard, 0.0), &folder.join("pc-dashboard-own-layout.png"));

    // The sketch of an element in Personalize, in the dashboard's colors.
    let element = |ui: &mut egui::Ui, ctx: &mut PageCtx<'_>| {
        ctx.state.personalize.search("dash_panel");
        crate::pages::personalize::show(ui, ctx);
    };
    for (colors, name) in [(DashboardColors::Theme, "theme"), (DashboardColors::Light, "light")] {
        if let Some(config) = &mut model.config {
            config.dashboard.colors = colors;
        }
        let mut prefs = Prefs::default();
        let white = openvrx_brand::elements::Paint::fixed(openvrx_brand::color::Rgb(255, 255, 255));
        prefs.look.elements.edit(openvrx_brand::elements::Element::DashPanel, |s| s.fill = Some(white));
        picture(&gpu, &mut prefs, &model, Of::Window(element), &folder.join(format!("pc-personalize-dashboard-{name}.png")));
    }
}

/// The devices page with its icons in the colors of Personalize.  Run it with
/// `OVX_STEAMVR_ART=1`, or only glyphs are there.
#[test]
#[ignore = "only makes pictures"]
fn device_pictures() {
    use openvrx_core::device::{BatteryStatus, DeviceAppearance, DeviceClass, Handedness};

    use crate::skin::{Gradient, IconTint, Rgba8};

    let folder = PathBuf::from(std::env::var_os("OVX_PAGE_PICTURES").expect("OVX_PAGE_PICTURES names a folder"));
    let gpu = Gpu::new(Adapter::Software).unwrap();
    let device = |id, class, hand: Option<Handedness>, driver: &str, battery: Option<f32>| {
        let mut device = crate::model::test_device(id, class);
        device.descriptor.handedness = hand;
        device.descriptor.appearance = DeviceAppearance { icon_driver: Some(driver.into()), ..DeviceAppearance::default() };
        device.battery = battery.map(|level| BatteryStatus { level: Some(level), charging: false });
        device
    };
    let mut model = Model::default();
    (model.conn, model.config) = (Conn::Connected, Some(Default::default()));
    model.devices = vec![
        device(0, DeviceClass::HeadMountedDisplay, None, "indexhmd", None),
        device(1, DeviceClass::Controller, Some(Handedness::Left), "indexcontroller", Some(0.8)),
        device(2, DeviceClass::Controller, Some(Handedness::Right), "indexcontroller", Some(0.09)),
        device(3, DeviceClass::GenericTracker, None, "htc", Some(0.6)),
        device(4, DeviceClass::GenericTracker, None, "tundra_labs", None),
        device(5, DeviceClass::TrackingReference, None, "lighthouse", None),
        device(6, DeviceClass::Controller, None, "nobody", None),
    ];
    model.devices[4].connected = false;
    let sunset = Gradient { stops: vec![Rgba8([255, 94, 98, 255]), Rgba8([255, 200, 90, 255]), Rgba8([140, 90, 255, 255])], angle: 35.0, animate: true, speed: 1.0 };
    let tints = [(IconTint::Original, "original"), (IconTint::Theme, "theme"), (IconTint::Role, "role"), (IconTint::Custom, "custom"), (IconTint::Gradient, "gradient")];
    for theme in built_in(&Skin::default()).into_iter().filter(|theme| ["Coastal", "Night tide", "High contrast"].contains(&theme.name.as_str())) {
        for (tint, name) in tints {
            let mut prefs = Prefs::default();
            theme.apply(&mut prefs);
            let icons = &mut prefs.skin.icons;
            (icons.tint, icons.color, icons.gradient) = (tint, Rgba8([255, 60, 150, 255]), sunset.clone());
            let file = format!("pc-devices-{}-{name}.png", theme.name.to_lowercase().replace(' ', "-"));
            picture(&gpu, &mut prefs, &model, Of::Page(Page::Devices, 0.0), &folder.join(file));
        }
    }
}

/// What Personalize says about the device icons: the end of its section about
/// the status window.
#[test]
#[ignore = "only makes pictures"]
fn device_icon_settings_picture() {
    let folder = PathBuf::from(std::env::var_os("OVX_PAGE_PICTURES").expect("OVX_PAGE_PICTURES names a folder"));
    let gpu = Gpu::new(Adapter::Software).unwrap();
    let show = |ui: &mut egui::Ui, ctx: &mut PageCtx<'_>| {
        ctx.state.personalize.go(crate::pages::personalize::Section::StatusWindow);
        egui::ScrollArea::vertical().show(ui, |ui| {
            crate::pages::personalize::show(ui, ctx);
            ui.scroll_to_cursor(Some(egui::Align::BOTTOM));
        });
    };
    let mut prefs = Prefs::default();
    prefs.skin.icons.animation = crate::skin::IconAnimation::Bob;
    picture(&gpu, &mut prefs, &Model::default(), Of::Window(show), &folder.join("pc-personalize-device-icons.png"));
    let mut prefs = Prefs::default();
    prefs.skin.icons.tint = crate::skin::IconTint::Gradient;
    picture(&gpu, &mut prefs, &Model::default(), Of::Window(show), &folder.join("pc-personalize-device-icons-gradient.png"));
}

/// The room page: before anything is set up, with a play area, and while the
/// boundary is being drawn.
#[test]
#[ignore = "only makes pictures"]
fn room_pictures() {
    use openvrx_core::device::{DeviceClass, Handedness};
    use openvrx_core::pose::Pose;
    use openvrx_room_setup::{largest_rectangle, RoomSetup, Walls};

    let folder = PathBuf::from(std::env::var_os("OVX_PAGE_PICTURES").expect("OVX_PAGE_PICTURES names a folder"));
    let gpu = Gpu::new(Adapter::Software).unwrap();
    let device = |id, class, hand: Option<Handedness>, at: [f32; 3]| {
        let mut device = crate::model::test_device(id, class);
        device.descriptor.handedness = hand;
        device.pose = Pose { position: at.into(), ..Pose::identity_valid() };
        device
    };
    let mut model = Model::default();
    (model.conn, model.config) = (Conn::Connected, Some(Default::default()));
    model.devices = vec![
        device(0, DeviceClass::HeadMountedDisplay, None, [-0.3, 1.65, 0.2]),
        device(1, DeviceClass::Controller, Some(Handedness::Left), [-0.6, 1.0, 0.0]),
        device(2, DeviceClass::Controller, Some(Handedness::Right), [0.1, 1.0, -0.1]),
    ];
    model.room = Some(RoomSetup::default());
    let mut prefs = Prefs::default();
    let mut save = |model: &Model, down: f32, name: &str| picture(&gpu, &mut prefs, model, Of::Page(Page::Room, down), &folder.join(format!("pc-room-{name}.png")));
    save(&model, 0.0, "first");
    save(&model, 600.0, "first-lower");
    let corners: Vec<glam::Vec2> = [(-1.8, -1.4), (1.6, -1.4), (1.6, 0.8), (0.4, 0.8), (0.4, 1.5), (-1.8, 1.5)].map(glam::Vec2::from).to_vec();
    let mut room = RoomSetup { floor_height: Some(0.02), ..RoomSetup::default() };
    room.set_walls(Walls { play_area: largest_rectangle(&corners).unwrap(), corners: corners.clone() }, 0.0);
    model.room = Some(room.clone());
    save(&model, 0.0, "set-up");
    save(&model, 500.0, "set-up-lower");
    save(&model, 1000.0, "boundary");
    save(&model, 1800.0, "boundary-lower");
    room.play_area_size.x += 0.8;
    model.room = Some(room);
    save(&model, 0.0, "too-wide");
    model.room_line = Some((corners[..5].to_vec(), false, std::time::Instant::now()));
    save(&model, 0.0, "drawn-in-headset");
}
