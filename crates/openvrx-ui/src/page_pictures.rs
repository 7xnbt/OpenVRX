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

mod camera;
mod dome;
mod every;
mod filters;
mod general;
mod menus;
mod readme;
mod steamvr;
mod updates;

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use egui::{RawInput, Rect, Vec2, ViewportInfo};
use openvrx_assets::{AssetLibrary, SteamVrInstall};
use openvrx_brand::theme;
use openvrx_dashboard::gpu::{Adapter, Canvas, Gpu, Painter};
use openvrx_ipc::headset_tracker::sample::{headset_tracker, headset_trackers};
use openvrx_ipc::session::AppApi;
use openvrx_ipc::status::{ApplicationEntry, ApplicationSource};
use openvrx_ipc::tools::{BaseStationRow, BaseStationsStatus, Dongle, FirmwareDevice, FirmwareStatus, FirmwareStep, PairingStatus};

use crate::app::RuntimeView;
use crate::backend::{Backend, Conn};
use crate::model::Model;
use crate::page::Page;
use crate::pages::tracking::headset::HeadsetTracker;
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
    /// A page, or a section of Personalize, in a window of this size, with
    /// everything unfolded or not.
    Whole(Page, Option<crate::pages::personalize::Section>, Vec2, bool),
    /// The top of a page in a window that is wide enough for two columns.
    Wide(Page),
    /// The Tracking page with a headset tracker in this state.
    Tracker(&'a str),
    /// The page of an application.
    App(&'a str),
    /// The About or the General page while this is known about updates.
    Updates(Page, &'a openvrx_update::View),
    /// A search in the sidebar, with the first hit just opened or not.
    Search(&'a str, bool),
    /// A window of its own.
    Window(fn(&mut egui::Ui, &mut PageCtx<'_>)),
    /// The same with the mouse at rest there.
    Pointed(egui::Pos2, fn(&mut egui::Ui, &mut PageCtx<'_>)),
    /// The same, three times as high, for what is long.
    Tall(fn(&mut egui::Ui, &mut PageCtx<'_>)),
    /// As high, the Tracking page with this one's filter chosen.
    Filter(&'a openvrx_tracking::filters::FilterTarget, fn(&mut egui::Ui, &mut PageCtx<'_>)),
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

/// Without the icons of devices, unless it is asked for them.
fn library() -> Arc<AssetLibrary> {
    let art = if std::env::var_os("OVX_STEAMVR_ART").is_some() { SteamVrInstall::discover(None) } else { SteamVrInstall::default() };
    Arc::new(AssetLibrary::new(art))
}

/// Draw something until its pictures are there and nothing moves any more.
fn picture(gpu: &Gpu, prefs: &mut Prefs, model: &Model, of: Of<'_>, file: &Path) {
    let ctx = egui::Context::default();
    theme::install_look(&ctx, &prefs.appearance());
    let backend = Backend::start(ctx.clone(), nowhere());
    let library = library();
    let renderer = Arc::new(Mutex::new(Renderer::new(Arc::clone(&library))));
    let mut state = PageState::default();
    state.tools = tools();
    let mut settings = SettingsWindow::default();
    let mut scroll = 0.0;
    match of {
        Of::Page(page, down) => (settings.page, scroll) = (page, down),
        Of::Wide(page) => settings.page = page,
        Of::Whole(page, section, _, open) => {
            if open {
                openvrx_brand::widgets::open_folds(&ctx);
            }
            settings.page = page;
            if let Some(section) = section {
                state.personalize.go(section);
            }
        }
        Of::Tracker(name) => {
            settings.page = Page::Tracking;
            state.tracking.headset = HeadsetTracker::showing(headset_tracker(name));
        }
        Of::App(key) => (settings.page, state.apps.open) = (Page::Apps, Some(key.to_owned())),
        Of::Updates(page, view) => {
            (settings.page, state.updates.view) = (page, view.clone());
            // They are the last card on General.
            scroll = if page == Page::General { 5000.0 } else { 0.0 };
        }
        Of::Search(query, _) => settings.search = query.to_owned(),
        Of::Filter(target, _) => state.tracking.target = target.clone(),
        Of::Window(_) | Of::Pointed(..) | Of::Tall(_) => {}
    }
    let mut painter = Painter::new(gpu).unwrap();
    let size = match of {
        Of::Tall(_) | Of::Filter(..) => Vec2::new(600.0, SIZE.y * 3.0),
        Of::Wide(_) => Vec2::new(1300.0, SIZE.y),
        Of::Whole(_, _, size, _) => size,
        _ => SIZE,
    };
    let pixels = (size * SCALE).round();
    let canvas = Canvas::new(gpu, pixels.x as u32, pixels.y as u32).unwrap();
    let passes = if matches!(of, Of::Whole(..)) { 20 } else { 60 };
    for pass in 0..passes {
        let now = 1.0 + f64::from(pass) * 0.1;
        let info = ViewportInfo { native_pixels_per_point: Some(SCALE), focused: Some(true), ..Default::default() };
        let input = RawInput {
            viewports: std::iter::once((egui::ViewportId::ROOT, info)).collect(),
            screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, size)),
            max_texture_side: Some(8192),
            time: Some(now),
            focused: true,
            // The mouse is over the page, and its wheel turns once.
            events: if scroll > 0.0 && pass == 5 {
                let wheel = egui::Event::MouseWheel { unit: egui::MouseWheelUnit::Point, delta: egui::vec2(0.0, -scroll), modifiers: Default::default() };
                vec![egui::Event::PointerMoved((SIZE * 0.6).to_pos2()), wheel]
            } else if let (Of::Pointed(at, _), 5) = (&of, pass) {
                vec![egui::Event::PointerMoved(*at)]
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
                    view: if model.connected() { RuntimeView::Running } else { RuntimeView::Stopped },
                    actions: &mut Vec::new(),
                    daemon_exe: None,
                    library: &library,
                    renderer: &renderer,
                    skin_error: None,
                    font_problem: None,
                };
                match of {
                    Of::Window(show) | Of::Pointed(_, show) | Of::Tall(show) | Of::Filter(_, show) => show(ui, &mut page),
                    Of::Page(..) | Of::Wide(_) | Of::Whole(..) | Of::Tracker(_) | Of::App(_) | Of::Updates(..) => settings.show(ui, &mut page),
                    Of::Search(query, open) => {
                        // Its mark is still there at the end.
                        if open && pass == 50 {
                            settings.open(crate::pages::find::found(query)[0], &mut page);
                        }
                        settings.show(ui, &mut page);
                    }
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
    // From a settings file: a frame-rate cap between two steps, and one app
    // with its own.
    let mut config = openvrx_config::RuntimeConfig::default();
    config.compositor.frame_rate_cap = 53.0;
    config.applications.entry("steam.app.1".into()).or_default().frame_rate_cap = Some(30.0);
    let mut limited = Model::default();
    (limited.conn, limited.config) = (Conn::Connected, Some(config));
    picture(&gpu, &mut prefs, &limited, Of::Page(Page::Video, 1300.0), &folder.join("pc-video-limited.png"));
    save(&mut prefs, Of::Page(Page::Bluetooth, 0.0), "bluetooth");
    save(&mut prefs, Of::Page(Page::Startup, 0.0), "startup");
    save(&mut prefs, Of::Window(crate::windows::pairing::show), "window-pairing");
    save(&mut prefs, Of::Window(crate::windows::firmware::show), "window-firmware");
    save(&mut prefs, Of::Window(crate::windows::base_stations::show), "window-base-stations");
    prefs.advanced = true;
    save(&mut prefs, Of::Page(Page::Tracking, 0.0), "tracking-off");
    let mut filtered = Model::default();
    (filtered.conn, filtered.config) = (Conn::Connected, Some(Default::default()));
    if let Some(config) = &mut filtered.config {
        use openvrx_tracking::filters::{FilterPreset, FilterSettings};
        config.tracking.filters.all = FilterSettings::of(FilterPreset::Balanced);
    }
    picture(&gpu, &mut prefs, &filtered, Of::Page(Page::Tracking, 0.0), &folder.join("pc-tracking.png"));
    save(&mut prefs, Of::App("steam.app.2"), "app-advanced-no-art");
}

/// The tracker on the headset in every state.
#[test]
#[ignore = "only makes pictures"]
fn headset_tracker_pictures() {
    let folder = PathBuf::from(std::env::var_os("OVX_PAGE_PICTURES").expect("OVX_PAGE_PICTURES names a folder"));
    let gpu = Gpu::new(Adapter::Software).unwrap();
    let mut model = Model::default();
    (model.conn, model.config) = (Conn::Connected, Some(Default::default()));
    let mut prefs = Prefs { advanced: true, ..Prefs::default() };
    for (name, _) in headset_trackers() {
        picture(&gpu, &mut prefs, &model, Of::Tracker(name), &folder.join(format!("pc-headset-tracker-{name}.png")));
    }
}

/// The refresh rates of a headset with several, of one with a single one, and
/// of one that doesn't run at the chosen one.
#[test]
#[ignore = "only makes pictures"]
fn refresh_rate_pictures() {
    use openvrx_core::device::{DeviceClass, DisplayMode};
    let folder = PathBuf::from(std::env::var_os("OVX_PAGE_PICTURES").expect("OVX_PAGE_PICTURES names a folder"));
    let gpu = Gpu::new(Adapter::Software).unwrap();
    for (name, page, rates, chosen, running) in [
        ("several", Page::Video, vec![80, 90, 120, 144], 0, 120.0),
        ("one", Page::Video, vec![90], 0, 89.527),
        ("other", Page::Video, vec![80, 90, 120, 144], 120, 90.0),
        ("other-general", Page::General, vec![80, 90, 120, 144], 120, 90.0),
    ] {
        let mut config = openvrx_config::RuntimeConfig::default();
        config.compositor.forced_refresh_hz = chosen;
        let mut model = Model::default();
        (model.conn, model.config) = (Conn::Connected, Some(config));
        let mut headset = crate::model::test_device(0, DeviceClass::HeadMountedDisplay);
        headset.display_modes = rates.into_iter().map(|hz| DisplayMode::new(1440, 1600, hz)).collect();
        model.devices = vec![headset];
        model.live.compositor = Some(openvrx_ipc::status::CompositorStatus { presenting: true, refresh_hz: running, ..Default::default() });
        picture(&gpu, &mut Prefs::default(), &model, Of::Page(page, 0.0), &folder.join(format!("pc-video-rates-{name}.png")));
    }
}

/// Motion smoothing, for all applications and for one, and the light on device
/// models.
#[test]
#[ignore = "only makes pictures"]
fn smoothing_pictures() {
    use openvrx_config::MotionSmoothing;
    let folder = PathBuf::from(std::env::var_os("OVX_PAGE_PICTURES").expect("OVX_PAGE_PICTURES names a folder"));
    let gpu = Gpu::new(Adapter::Software).unwrap();
    let mut model = Model::default();
    let mut config = openvrx_config::RuntimeConfig::default();
    config.compositor.set_smoothing(MotionSmoothing::WhenLate);
    config.applications.entry("steam.app.1".into()).or_default().set_smoothing(Some(MotionSmoothing::HalfRate));
    (model.conn, model.config) = (Conn::Connected, Some(config));
    model.live.applications = Some(Ok(vec![entry(1, "Sample game", None)]));
    let mut prefs = Prefs::default();
    prefs.advanced = true;
    for (n, down) in [0.0, 450.0, 900.0].into_iter().enumerate() {
        picture(&gpu, &mut prefs, &model, Of::Page(Page::Video, down), &folder.join(format!("pc-smoothing-{n}.png")));
    }
    picture(&gpu, &mut prefs, &model, Of::App("steam.app.1"), &folder.join("pc-smoothing-app.png"));
    picture(&gpu, &mut prefs, &model, Of::Tall(crate::pages::personalize::device_models::show), &folder.join("pc-reflections.png"));
}

/// The Games page while one game waits for the one before it.
#[test]
#[ignore = "only makes pictures"]
fn waiting_game_picture() {
    use openvrx_ipc::switching::{ClosingStep, WaitingStart};

    let folder = PathBuf::from(std::env::var_os("OVX_PAGE_PICTURES").expect("OVX_PAGE_PICTURES names a folder"));
    let gpu = Gpu::new(Adapter::Software).unwrap();
    let mut model = Model::default();
    (model.conn, model.config) = (Conn::Connected, Some(Default::default()));
    model.live.applications = Some(Ok(vec![entry(1, "Sample game", None), entry(2, "Clay", None)]));
    model.live.waiting = Some(WaitingStart { key: "steam.app.2".into(), name: "Clay".into(), closing: "Sample game".into(), step: ClosingStep::Asked });
    picture(&gpu, &mut Prefs::default(), &model, Of::Page(Page::Apps, 0.0), &folder.join("pc-waiting-game.png"));
}

/// The report window with a report made from the logs in `OPENVRX_HOME`, a
/// driver that needs a restart, and the Developer page.
#[test]
#[ignore = "only makes pictures"]
fn report_and_driver_pictures() {
    use openvrx_ipc::protocol::{LeftOutDriver, NativeDriverSummary, RuntimeInfo};

    let folder = PathBuf::from(std::env::var_os("OVX_PAGE_PICTURES").expect("OVX_PAGE_PICTURES names a folder"));
    let home = PathBuf::from(std::env::var_os("OPENVRX_HOME").expect("OPENVRX_HOME names a folder with copied logs"));
    let names = openvrx_diagnostics::clean::Names::of_this_pc();
    openvrx_diagnostics::bundle::write_bundle(&home, &names, "The app isn't connected to a runtime.").unwrap();
    let show = |ui: &mut egui::Ui, ctx: &mut PageCtx<'_>| {
        // Reading the file takes one frame, and this window lives as long.
        crate::windows::report::ReportWindow::default().show(ui, ctx.model, ctx.now, ctx.actions);
    };
    let driver = |name: &str, again: bool| NativeDriverSummary {
        name: name.into(),
        selected: true,
        loaded: !again,
        needs_restart: again,
        error: again.then(|| "Something still uses this driver's library, so it can't start again before OpenVRX does.".into()),
        ..Default::default()
    };
    let mut model = Model::default();
    (model.conn, model.config) = (Conn::Connected, Some(Default::default()));
    let left_out = LeftOutDriver { name: "gamepad".into(), text: "gamepad crashed twice while starting.".into() };
    model.info = Some(RuntimeInfo {
        native_drivers: vec![driver("lighthouse", true), driver("sample", false)],
        problems: vec![left_out.text.clone()],
        left_out: vec![left_out],
        ..Default::default()
    });
    let gpu = Gpu::new(Adapter::Software).unwrap();
    let mut prefs = Prefs { advanced: true, ..Default::default() };
    for (of, name) in [(Of::Window(show), "report"), (Of::Page(Page::Drivers, 0.0), "drivers"), (Of::Page(Page::Developer, 0.0), "developer")] {
        picture(&gpu, &mut prefs, &model, of, &folder.join(format!("pc-{name}.png")));
    }
}

/// Games with a picture of the user's: the page of one, and the library.
#[test]
#[ignore = "only makes pictures"]
fn own_game_pictures() {
    let folder = PathBuf::from(std::env::var_os("OVX_PAGE_PICTURES").expect("OVX_PAGE_PICTURES names a folder"));
    let gpu = Gpu::new(Adapter::Software).unwrap();
    let own = folder.join("own-cover.png");
    image::RgbaImage::from_fn(1280, 720, |x, y| image::Rgba([(x / 6) as u8, 120, (y / 3) as u8, 255])).save(&own).unwrap();
    let mut entry = entry(1, "Sample game", None);
    let shown = Some(own.to_string_lossy().into_owned());
    (entry.image, entry.hero, entry.poster) = (shown.clone(), shown.clone(), shown);
    let added = ApplicationEntry { key: "clay.exe".into(), name: "Clay".into(), source: ApplicationSource::User, ..entry.clone() };
    let mut config = openvrx_config::RuntimeConfig::default();
    config.set_picture_of("steam.app.1", Some(own.clone()));
    config.set_picture_of("clay.exe", Some(own));
    let mut model = Model::default();
    (model.conn, model.config) = (Conn::Connected, Some(config));
    model.live.applications = Some(Ok(vec![entry, added]));
    let mut prefs = Prefs::default();
    let pages = [(Of::App("steam.app.1"), "steam"), (Of::App("clay.exe"), "added"), (Of::Page(Page::Apps, 0.0), "library")];
    for (of, name) in pages {
        picture(&gpu, &mut prefs, &model, of, &folder.join(format!("pc-own-picture-{name}.png")));
    }
}

/// The lower part of the Startup page, with a runtime and without one.  Name
/// a folder in `OPENVRX_HOME`, or it shows the settings of this PC.
#[test]
#[ignore = "only makes pictures"]
fn startup_pictures() {
    let folder = PathBuf::from(std::env::var_os("OVX_PAGE_PICTURES").expect("OVX_PAGE_PICTURES names a folder"));
    let gpu = Gpu::new(Adapter::Software).unwrap();
    let mut model = Model::default();
    for (conn, config, name) in
        [(Conn::Connected, Some(Default::default()), "pc-startup-lower.png"), (Conn::Down("nobody is there".into()), None, "pc-startup-stopped.png")]
    {
        (model.conn, model.config) = (conn, config);
        picture(&gpu, &mut Prefs::default(), &model, Of::Page(Page::Startup, 900.0), &folder.join(name));
    }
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
    picture(&gpu, &mut prefs, &model, Of::Page(Page::Dashboard, 2700.0), &folder.join("pc-dashboard-pointer.png"));
    picture(&gpu, &mut prefs, &model, Of::Page(Page::Dashboard, 9000.0), &folder.join("pc-dashboard-desktop.png"));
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

/// The devices page with what ALVR's driver says about a Quest and a PICO,
/// whose icons its user chose.  Run it with `OVX_STEAMVR_ART=1`.
#[test]
#[ignore = "only makes pictures"]
fn alvr_device_pictures() {
    use openvrx_core::device::{BatteryStatus, DeviceAppearance, DeviceClass, Handedness};

    let folder = PathBuf::from(std::env::var_os("OVX_PAGE_PICTURES").expect("OVX_PAGE_PICTURES names a folder"));
    let gpu = Gpu::new(Adapter::Software).unwrap();
    let device = |id, class, hand: Option<Handedness>, driver: &str, base: &str, battery| {
        let mut device = crate::model::test_device(id, class);
        device.descriptor.handedness = hand;
        let icon = |(state, end)| (format!("Prop_NamedIconPathDevice{state}_String"), format!("{{{driver}}}/icons/{base}_{end}.png"));
        let status_icons = [("Off", "off"), ("Ready", "ready"), ("AlertLow", "ready_low")].map(icon).into();
        device.descriptor.appearance = DeviceAppearance { icon_driver: Some(driver.into()), status_icons, ..DeviceAppearance::default() };
        device.battery = Some(BatteryStatus { level: Some(battery), charging: false });
        device
    };
    let (headset, controller) = (DeviceClass::HeadMountedDisplay, DeviceClass::Controller);
    let (left, right) = (Some(Handedness::Left), Some(Handedness::Right));
    for (name, driver, icons) in [
        ("quest", "oculus", ["quest_headset", "rifts_left_controller", "rifts_right_controller"]),
        ("pico", "vrlink", ["headset_pico4", "left_pico4", "right_pico4"]),
    ] {
        let mut model = Model::default();
        (model.conn, model.config) = (Conn::Connected, Some(Default::default()));
        model.devices = vec![
            device(0, headset, None, driver, icons[0], 0.7),
            device(1, controller, left, driver, icons[1], 0.8),
            device(2, controller, right, driver, icons[2], 0.09),
        ];
        picture(&gpu, &mut Prefs::default(), &model, Of::Page(Page::Devices, 0.0), &folder.join(format!("pc-devices-alvr-{name}.png")));
    }
}

/// The icons section of Personalize, with a picture of the user's for one
/// kind of device, light and dark.
#[test]
#[ignore = "only makes pictures"]
fn device_icon_settings_picture() {
    use crate::pages::personalize::Section;
    use openvrx_assets::tint::DeviceIcon;
    use openvrx_assets::IconKind;

    let folder = PathBuf::from(std::env::var_os("OVX_PAGE_PICTURES").expect("OVX_PAGE_PICTURES names a folder"));
    let gpu = Gpu::new(Adapter::Software).unwrap();
    let show = |ui: &mut egui::Ui, ctx: &mut PageCtx<'_>| {
        ctx.state.personalize.go(Section::Icons);
        crate::pages::personalize::show(ui, ctx);
    };
    // A round face, as somebody might choose.
    let side = 256_u32;
    let pixel = |x: u32, y: u32| {
        let (dx, dy) = (x as f32 - 128.0, y as f32 - 128.0);
        let eye = (dx.abs() - 45.0).hypot(dy + 30.0) < 18.0;
        let mouth = (dx.hypot(dy) - 70.0).abs() < 8.0 && dy > 20.0;
        match dx.hypot(dy) {
            _ if eye || mouth => [40, 40, 60, 255],
            r if r < 120.0 => [250, 190, 60, 255],
            _ => [0; 4],
        }
    };
    let pixels = (0..side * side).flat_map(|i| pixel(i % side, i / side)).collect();
    let own = folder.join("own-icon.png");
    std::fs::write(&own, openvrx_assets::Rgba { width: side, height: side, pixels }.to_png().unwrap()).unwrap();
    for mode in [openvrx_brand::color::Mode::Light, openvrx_brand::color::Mode::Dark] {
        let mut prefs = Prefs::default();
        prefs.set_look(openvrx_brand::look::Look { mode, ..Default::default() });
        let icons = &mut prefs.skin.icons;
        icons.kinds.insert(IconKind::Headset, DeviceIcon { picture: Some(own.clone()), scale: Some(1.4), ..Default::default() });
        let red = openvrx_brand::gradient::Rgba8([200, 60, 90, 255]);
        icons.kinds.insert(IconKind::Tracker, DeviceIcon { color: Some(red), ..Default::default() });
        icons.kinds.insert(IconKind::BaseStation, DeviceIcon { scale: Some(0.6), ..Default::default() });
        picture(&gpu, &mut prefs, &Model::default(), Of::Window(show), &folder.join(format!("pc-personalize-icons-{mode:?}.png")));
    }
}

/// The surroundings in Personalize: a background, a picture that isn't there
/// and plain colors, light and dark.
#[test]
#[ignore = "only makes pictures"]
fn surroundings_pictures() {
    use crate::pages::personalize::Section;

    let folder = PathBuf::from(std::env::var_os("OVX_PAGE_PICTURES").expect("OVX_PAGE_PICTURES names a folder"));
    let gpu = Gpu::new(Adapter::Software).unwrap();
    let show = |ui: &mut egui::Ui, ctx: &mut PageCtx<'_>| {
        ctx.state.personalize.go(Section::Surroundings);
        crate::pages::personalize::show(ui, ctx);
    };
    for (name, mode, background) in [("light", openvrx_brand::color::Mode::Light, "blue_hour"), ("dark", openvrx_brand::color::Mode::Dark, "")] {
        let mut prefs = Prefs::default();
        prefs.set_look(openvrx_brand::look::Look { mode, ..Default::default() });
        prefs.environment.background = background.to_owned();
        picture(&gpu, &mut prefs, &Model::default(), Of::Tall(show), &folder.join(format!("pc-personalize-surroundings-{name}.png")));
    }
}

/// OpenVRX's own icons changed by the user: the group in Personalize, the
/// sidebar, and the drawing of the dashboard.
#[test]
#[ignore = "only makes pictures"]
fn own_icon_pictures() {
    use openvrx_brand::color::{Mode, Rgb};
    use openvrx_brand::own_icon::{IconPlace, OwnIcon, Shape};

    let folder = PathBuf::from(std::env::var_os("OVX_PAGE_PICTURES").expect("OVX_PAGE_PICTURES names a folder"));
    let gpu = Gpu::new(Adapter::Software).unwrap();
    let mut model = Model::default();
    (model.conn, model.config) = (Conn::Connected, Some(Default::default()));
    let show = |ui: &mut egui::Ui, ctx: &mut PageCtx<'_>| {
        ctx.state.personalize.search("buttons and pages");
        crate::pages::personalize::show(ui, ctx);
    };
    let sky = |x: u32, y: u32| image::Rgb(if y > 90 + x / 6 { [60, 140, 80] } else { [250, 120 + y as u8, 90 + y as u8] });
    let own = folder.join("own-photo.png");
    image::RgbImage::from_fn(240, 180, sky).save(&own).unwrap();
    let photo = |shape| OwnIcon { picture: Some(own.clone()), shape, ..OwnIcon::default() };
    for (mode, name) in [(Mode::Light, "light"), (Mode::Dark, "dark")] {
        let mut prefs = Prefs::default();
        prefs.set_look(openvrx_brand::look::Look { mode, ..Default::default() });
        let icons = &mut prefs.look.icons;
        icons.set(IconPlace::DashLibrary, photo(Shape::Circle));
        icons.set(IconPlace::DashRecenter, photo(Shape::Rounded));
        icons.set(IconPlace::DashSettings, OwnIcon { color: Some(Rgb::hex(0xFFB020)), scale: 1.5, ..OwnIcon::default() });
        icons.set(IconPlace::PageGeneral, OwnIcon { scale: 1.5, ..photo(Shape::Circle) });
        icons.set(IconPlace::PageDashboard, photo(Shape::Rounded));
        icons.set(IconPlace::PageRoom, OwnIcon { color: Some(Rgb::hex(0xE05080)), ..OwnIcon::default() });
        picture(&gpu, &mut prefs, &model, Of::Tall(show), &folder.join(format!("pc-personalize-buttons-{name}.png")));
        picture(&gpu, &mut prefs, &model, Of::Page(Page::Dashboard, 0.0), &folder.join(format!("pc-dashboard-own-icons-{name}.png")));
        // Nothing there: OpenVRX's icon stays, and the group says why.
        prefs.look.icons.set(IconPlace::DashLibrary, OwnIcon { picture: Some(folder.join("gone.png")), ..OwnIcon::default() });
        picture(&gpu, &mut prefs, &model, Of::Tall(show), &folder.join(format!("pc-personalize-buttons-gone-{name}.png")));
    }
}

/// About, what Personalize has about the surroundings, and the VR View
/// without a picture of the headset.
#[test]
#[ignore = "only makes pictures"]
fn window_pictures() {
    use openvrx_core::device::DeviceClass;
    use openvrx_ipc::status::CompositorStatus;

    use crate::pages::personalize::{self, Section};

    let folder = PathBuf::from(std::env::var_os("OVX_PAGE_PICTURES").expect("OVX_PAGE_PICTURES names a folder"));
    let gpu = Gpu::new(Adapter::Software).unwrap();
    let mut model = Model::default();
    (model.conn, model.config) = (Conn::Connected, Some(Default::default()));
    let save = |prefs: &mut Prefs, model: &Model, of, name: &str| picture(&gpu, prefs, model, of, &folder.join(format!("pc-{name}.png")));
    let mut prefs = Prefs::default();
    save(&mut prefs, &model, Of::Page(Page::About, 0.0), "about");
    let surroundings = |ui: &mut egui::Ui, ctx: &mut PageCtx<'_>| {
        ctx.state.personalize.go(Section::Surroundings);
        personalize::show(ui, ctx);
    };
    save(&mut prefs, &model, Of::Tall(surroundings), "surroundings");
    let vr_view = |ui: &mut egui::Ui, ctx: &mut PageCtx<'_>| {
        ui.spacing_mut().item_spacing.y = 0.0;
        crate::windows::vrview::VrView::default().show(ui, ctx.model, ctx.view, ctx.prefs, ctx.renderer, ctx.now, ctx.actions);
    };
    save(&mut prefs, &model, Of::Window(vr_view), "vr-view-no-headset");
    model.devices = vec![crate::model::test_device(0, DeviceClass::HeadMountedDisplay)];
    let problem = "The headset's display isn't connected to this PC. Check the cable to the graphics card.";
    model.live.compositor = Some(CompositorStatus { problem: Some(problem.into()), ..CompositorStatus::default() });
    save(&mut prefs, &model, Of::Window(vr_view), "vr-view-problem");
    // The mouse asks what the last of the views is.
    save(&mut prefs, &model, Of::Pointed(egui::pos2(300.0, 25.0), vr_view), "vr-view-spectator-help");
    prefs.vr_view.eyes = crate::prefs::EyeMode::Spectator;
    save(&mut prefs, &model, Of::Window(vr_view), "vr-view-spectator");
}

/// The VR View with a picture (`OVX_VIEW_PICTURE`), its options and its hidden
/// bar.  `OPENVRX_INSTANCE` must be set, so that no runtime of the user's is met.
#[test]
#[ignore = "only makes pictures"]
fn vr_view_pictures() {
    use openvrx_ipc::shared::{mirror_block_name, MirrorBlock, SharedBlock};
    use openvrx_ipc::status::CompositorStatus;

    use openvrx_brand::color::Mode;

    use crate::prefs::{EyeMode, SteadyProfile};
    use crate::windows::vrview::VrView;

    let folder = PathBuf::from(std::env::var_os("OVX_PAGE_PICTURES").expect("OVX_PAGE_PICTURES names a folder"));
    assert!(std::env::var_os("OPENVRX_INSTANCE").is_some(), "OPENVRX_INSTANCE names an instance of its own");
    let sample = image::open(std::env::var_os("OVX_VIEW_PICTURE").expect("OVX_VIEW_PICTURE names a picture")).unwrap();
    let gpu = Gpu::new(Adapter::Software).unwrap();
    let mut model = Model::default();
    (model.conn, model.config) = (Conn::Connected, Some(Default::default()));
    model.devices = vec![crate::model::test_device(0, openvrx_core::device::DeviceClass::HeadMountedDisplay)];
    model.live.compositor = Some(CompositorStatus { presenting: true, render_size: [2000, 2000], ..CompositorStatus::default() });
    let done = std::sync::atomic::AtomicBool::new(false);
    std::thread::scope(|scope| {
        // A compositor with one picture, in the size that is asked for.
        scope.spawn(|| {
            let block = SharedBlock::<MirrorBlock>::create(&mirror_block_name()).unwrap();
            block.publish();
            let mut fits = image::RgbaImage::new(0, 0);
            while !done.load(std::sync::atomic::Ordering::Relaxed) {
                if let Some(asked) = block.wanted(openvrx_core::time::shared_now_ns()) {
                    let (mut width, height) = (asked.width.max(16), asked.height.max(16));
                    if asked.flags & openvrx_ipc::shared::MIRROR_WHOLE != 0 {
                        width = width.min(height * 2);
                    }
                    if fits.dimensions() != (width, height) {
                        fits = sample.resize_to_fill(width, height, image::imageops::FilterType::Nearest).to_rgba8();
                    }
                    let now = openvrx_core::time::shared_now_ns();
                    assert!(MirrorBlock::publish(&block, width, height, now, |pixels| pixels[..fits.len()].copy_from_slice(&fits)));
                }
                std::thread::sleep(Duration::from_millis(30));
            }
        });
        thread_local!(static VIEW: std::cell::RefCell<VrView> = std::cell::RefCell::default());
        let show = |ui: &mut egui::Ui, ctx: &mut PageCtx<'_>| {
            ui.spacing_mut().item_spacing.y = 0.0;
            VIEW.with_borrow_mut(|view| view.show(ui, ctx.model, ctx.view, ctx.prefs, ctx.renderer, ctx.now, ctx.actions));
        };
        let rows = |ui: &mut egui::Ui, ctx: &mut PageCtx<'_>| {
            crate::windows::vrview::options::rows(ui, &mut ctx.prefs.vr_view, Default::default());
        };
        let shot = |prefs: &mut Prefs, options: bool, name: &str| {
            VIEW.set(VrView::showing(options, name.ends_with("-saved")));
            picture(&gpu, prefs, &model, Of::Window(show), &folder.join(format!("vr-view-{name}.png")));
        };
        for (mode, name) in [(Mode::Light, "light"), (Mode::Dark, "dark")] {
            let mut prefs = Prefs::default();
            prefs.set_look(openvrx_brand::look::Look { mode, ..Default::default() });
            shot(&mut prefs, false, &format!("{name}-saved"));
            shot(&mut prefs, true, &format!("{name}-options"));
            prefs.vr_view.steady.profile = SteadyProfile::Custom;
            (prefs.vr_view.whole, prefs.vr_view.eyes) = (true, EyeMode::Left);
            shot(&mut prefs, true, &format!("{name}-options-custom"));
            picture(&gpu, &mut prefs, &model, Of::Tall(rows), &folder.join(format!("vr-view-{name}-rows.png")));
            prefs.vr_view.hide_bar = true;
            shot(&mut prefs, false, &format!("{name}-hidden-bar"));
        }
        // It ends a thread of its own, which a thread that is ending can't wait for.
        drop(VIEW.take());
        done.store(true, std::sync::atomic::Ordering::Relaxed);
    });
}

/// What the Room page says about the look of the boundary.
#[test]
#[ignore = "only makes pictures"]
fn boundary_pictures() {
    use openvrx_config::headset::BoundaryPreset;
    use openvrx_config::BoundaryStyle;

    let folder = PathBuf::from(std::env::var_os("OVX_PAGE_PICTURES").expect("OVX_PAGE_PICTURES names a folder"));
    let gpu = Gpu::new(Adapter::Software).unwrap();
    let card = |ui: &mut egui::Ui, ctx: &mut PageCtx<'_>| {
        egui::ScrollArea::vertical().show(ui, |ui| crate::pages::boundary::card(ui, ctx));
    };
    let mut model = Model::default();
    (model.conn, model.config) = (Conn::Connected, Some(Default::default()));
    let mut prefs = Prefs::default();
    let mut save = |model: &Model, advanced: bool, name: &str| {
        prefs.advanced = advanced;
        picture(&gpu, &mut prefs, model, Of::Tall(card), &folder.join(format!("pc-boundary-{name}.png")));
    };
    save(&model, false, "standard");
    save(&model, true, "advanced");
    for preset in &BoundaryPreset::ALL[1..] {
        if let Some(config) = &mut model.config {
            config.boundary = preset.applied_to(&config.boundary);
        }
        save(&model, false, &preset.label().to_lowercase().replace(' ', "-"));
    }
    if let Some(config) = &mut model.config {
        config.boundary = openvrx_config::BoundaryConfig { style: BoundaryStyle::Floor, ..Default::default() };
    }
    save(&model, true, "floor-only");
    if let Some(config) = &mut model.config {
        config.boundary = openvrx_config::BoundaryConfig { headset: false, controllers: false, ..Default::default() };
    }
    save(&model, false, "never");
    for style in [BoundaryStyle::Squares, BoundaryStyle::Dots] {
        if let Some(config) = &mut model.config {
            config.boundary = openvrx_config::BoundaryConfig { style, floor_opacity: Some(0.5), ..Default::default() };
        }
        save(&model, true, &style.label().to_lowercase());
    }
}

/// The search in the sidebar with a hit opened, and the guide and the Apps
/// page with OpenVRX in SteamVR's place and without, light and dark.
#[test]
#[ignore = "only makes pictures"]
fn search_and_games_pictures() {
    use openvrx_brand::color::Mode;
    use openvrx_core::device::DeviceClass;

    let folder = PathBuf::from(std::env::var_os("OVX_PAGE_PICTURES").expect("OVX_PAGE_PICTURES names a folder"));
    let gpu = Gpu::new(Adapter::Software).unwrap();
    let mut model = Model::default();
    (model.conn, model.config, model.room) = (Conn::Connected, Some(Default::default()), Some(Default::default()));
    model.devices = vec![crate::model::test_device(0, DeviceClass::HeadMountedDisplay), crate::model::test_device(1, DeviceClass::Controller)];
    model.live.applications = Some(Ok(vec![entry(1, "Sample game", None)]));
    let guide = |ui: &mut egui::Ui, ctx: &mut PageCtx<'_>| {
        crate::windows::guide::show(ui, ctx.model, ctx.config().as_ref(), ctx.prefs, ctx.view, ctx.now, ctx.actions);
    };
    for (mode, name) in [(Mode::Light, "light"), (Mode::Dark, "dark")] {
        let mut prefs = Prefs::default();
        prefs.choose_mode(mode);
        for (query, open, file) in
            [("", false, "none"), ("vibration", true, "hit"), ("boundary", false, "many"), ("smoothing", false, "advanced"), ("toaster", false, "nothing")]
        {
            picture(&gpu, &mut prefs, &model, Of::Search(query, open), &folder.join(format!("pc-search-{file}-{name}.png")));
        }
        for (act, state) in [(false, "off"), (true, "on")] {
            model.config.iter_mut().for_each(|config| config.compat.act_as_steamvr = act);
            picture(&gpu, &mut prefs, &model, Of::Tall(guide), &folder.join(format!("pc-guide-{state}-{name}.png")));
            picture(&gpu, &mut prefs, &model, Of::Page(Page::Apps, 260.0), &folder.join(format!("pc-games-{state}-{name}.png")));
        }
    }
}

/// The room page: before anything is set up, with a play area, and while it
/// is being set up in the headset.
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
    let mut headset = device(0, DeviceClass::HeadMountedDisplay, None, [-0.3, 1.65, 0.2]);
    headset.descriptor.tracking_system = "lighthouse".into();
    model.devices = vec![
        headset,
        device(1, DeviceClass::Controller, Some(Handedness::Left), [-0.6, 1.0, 0.0]),
        device(2, DeviceClass::Controller, Some(Handedness::Right), [0.1, 1.0, -0.1]),
    ];
    model.room = Some(RoomSetup::default());
    let mut prefs = Prefs::default();
    let mut save = |model: &Model, down: f32, name: &str| picture(&gpu, &mut prefs, model, Of::Page(Page::Room, down), &folder.join(format!("pc-room-{name}.png")));
    save(&model, 0.0, "first");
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
    model.room_status.set_up_by = Some(openvrx_room_setup::SetupPlace::Headset);
    save(&model, 0.0, "drawn-in-headset");
}

/// Every step of setting up a play area, in a window of its own.
#[test]
#[ignore = "only makes pictures"]
fn setup_pictures() {
    use openvrx_core::device::DeviceClass;
    use openvrx_core::pose::Pose;
    use openvrx_room_setup::{heading_of, CalibrationQuality, Method, RoomSetup, Seen, SetupPlace, SpaceKind, Stage, Wizard};

    /// The window on this page, after somebody did something there.
    fn step(ui: &mut egui::Ui, ctx: &mut PageCtx<'_>, stage: Stage, act: impl Fn(&mut Wizard)) {
        if ctx.state.room.wizard.as_ref().is_none_or(|wizard| wizard.stage() == Stage::Welcome && stage != Stage::Welcome) {
            let head = ctx.model.devices[0].pose;
            let head = head.result.is_valid().then(|| (head.position, heading_of(&head)));
            let seen = Seen { headset: true, head: Some(head.unwrap_or_default()), controllers_on: 2, controllers: 2, ..Seen::default() };
            let mut wizard = Wizard::new(&RoomSetup::default());
            wizard.choose(SpaceKind::RoomScale);
            wizard.set_floor(0.0, CalibrationQuality::Good);
            while wizard.stage() < stage.min(Stage::Area) {
                assert!(wizard.next(&seen));
            }
            if stage == Stage::Floor {
                wizard.forget_floor();
            }
            wizard.follow(&seen);
            act(&mut wizard);
            while wizard.stage() < stage {
                assert!(wizard.next(&seen) || wizard.finish(&RoomSetup::default()).is_some());
            }
            ctx.state.room.wizard = Some(wizard);
        }
        egui::Frame::new().inner_margin(egui::Margin { left: 24, right: 24, top: 18, bottom: 12 }).show(ui, |ui| {
            ui.label(egui::RichText::new("Room setup").text_style(theme::text::title()).color(theme::palette().text_strong));
            ui.add_space(10.0);
            let height = ui.available_height();
            egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| crate::pages::room::show(ui, ctx, height));
        });
    }

    fn draw(wizard: &mut Wizard, corners: &[(f32, f32)]) {
        wizard.trigger(None, false);
        for pair in corners.windows(2) {
            let (from, to) = (glam::Vec2::from(pair[0]), glam::Vec2::from(pair[1]));
            (0..=40).for_each(|i| _ = wizard.trigger(Some(from.lerp(to, i as f32 / 40.0)), true));
        }
    }

    type Show = fn(&mut egui::Ui, &mut PageCtx<'_>);
    let shows: [(&str, Show); 17] = [
        ("1-welcome", |ui, ctx| step(ui, ctx, Stage::Welcome, |_| {})),
        ("2-space", |ui, ctx| step(ui, ctx, Stage::Space, |w| w.choose(SpaceKind::Stationary))),
        ("3-found", |ui, ctx| step(ui, ctx, Stage::Floor, |w| w.set_floor(0.0, CalibrationQuality::Good))),
        ("4-begin", |ui, ctx| step(ui, ctx, Stage::Area, |_| {})),
        ("4-drawing", |ui, ctx| step(ui, ctx, Stage::Area, |w| draw(w, &[(1.6, 1.4), (-1.7, 1.3), (-1.8, -1.2), (0.6, -1.3)]))),
        ("4-small", |ui, ctx| step(ui, ctx, Stage::Area, |w| draw(w, &[(0.4, 1.4), (1.6, 1.4), (1.6, 1.9), (0.4, 1.9), (0.4, 1.42)]))),
        ("4-corners", |ui, ctx| {
            step(ui, ctx, Stage::Area, |w| {
                w.use_method(Method::Corners);
                for corner in [(-1.7, -1.2), (1.5, -1.3)] {
                    w.trigger(None, false);
                    w.trigger(Some(corner.into()), true);
                }
            });
        }),
        ("4-size", |ui, ctx| step(ui, ctx, Stage::Area, |w| w.use_method(Method::Size))),
        ("4-spot", |ui, ctx| step(ui, ctx, Stage::Area, |w| w.choose(SpaceKind::Stationary))),
        ("4-spot-fixed", |ui, ctx| {
            step(ui, ctx, Stage::Area, |w| {
                w.choose(SpaceKind::Stationary);
                w.fix();
            });
        }),
        ("4-size-fixed", |ui, ctx| {
            step(ui, ctx, Stage::Area, |w| {
                w.use_method(Method::Size);
                w.fix();
            });
        }),
        ("4-spot-narrow", |ui, ctx| {
            let narrow = ui.max_rect().with_max_x(560.0);
            step(&mut ui.new_child(egui::UiBuilder::new().max_rect(narrow)), ctx, Stage::Area, |w| w.choose(SpaceKind::Stationary));
        }),
        ("by-hand", |ui, ctx| {
            (ctx.state.room.adjust, ctx.state.room.wizard) = (true, None);
            egui::ScrollArea::vertical().show(ui, |ui| crate::pages::room::show(ui, ctx, 700.0));
        }),
        ("5-check", |ui, ctx| {
            step(ui, ctx, Stage::Check, |w| draw(w, &[(1.6, 1.4), (-1.7, 1.3), (-1.8, -1.2), (0.6, -1.3), (0.6, 0.1), (1.6, 0.1), (1.6, 1.35)]));
        }),
        ("5-spot", |ui, ctx| step(ui, ctx, Stage::Check, |w| w.choose(SpaceKind::Stationary))),
        ("4-narrow", |ui, ctx| {
            let narrow = ui.max_rect().with_max_x(560.0);
            let mut ui = ui.new_child(egui::UiBuilder::new().max_rect(narrow));
            step(&mut ui, ctx, Stage::Area, |w| draw(w, &[(1.6, 1.4), (-1.7, 1.3), (-1.8, -1.2), (0.6, -1.3)]));
        }),
        ("2-narrow", |ui, ctx| {
            let narrow = ui.max_rect().with_max_x(560.0);
            step(&mut ui.new_child(egui::UiBuilder::new().max_rect(narrow)), ctx, Stage::Space, |_| {});
        }),
    ];
    let folder = PathBuf::from(std::env::var_os("OVX_PAGE_PICTURES").expect("OVX_PAGE_PICTURES names a folder"));
    let gpu = Gpu::new(Adapter::Software).unwrap();
    let device = |id, class, at: [f32; 3]| {
        let mut device = crate::model::test_device(id, class);
        device.descriptor.tracking_system = "lighthouse".into();
        device.pose = Pose { position: at.into(), orientation: glam::Quat::from_rotation_y(0.3), ..Pose::identity_valid() };
        device
    };
    let mut model = Model::default();
    (model.conn, model.config, model.room) = (Conn::Connected, Some(Default::default()), Some(RoomSetup::default()));
    model.devices = vec![
        device(0, DeviceClass::HeadMountedDisplay, [-0.3, 1.65, 0.2]),
        device(1, DeviceClass::Controller, [-0.6, 1.0, 0.0]),
        device(2, DeviceClass::Controller, [0.1, 0.0, -0.1]),
    ];
    let mut prefs = Prefs::default();
    for (name, show) in shows {
        picture(&gpu, &mut prefs, &model, Of::Window(show), &folder.join(format!("pc-setup-{name}.png")));
    }
    // In the headset something else is going on meanwhile.
    model.live.dashboard = true;
    let spot: Show = |ui, ctx| step(ui, ctx, Stage::Area, |w| w.choose(SpaceKind::Stationary));
    picture(&gpu, &mut prefs, &model, Of::Window(spot), &folder.join("pc-setup-4-spot-dashboard.png"));
    model.live.dashboard = false;
    model.room_status.set_up_by = Some(SetupPlace::Headset);
    picture(&gpu, &mut prefs, &model, Of::Window(|ui, ctx| step(ui, ctx, Stage::Welcome, |_| {})), &folder.join("pc-setup-elsewhere.png"));
    model.room_status.set_up_by = None;
    // A controller at rest on the floor is measured at once, one that is held
    // is waited for.
    let resting = model.devices.pop();
    picture(&gpu, &mut prefs, &model, Of::Window(|ui, ctx| step(ui, ctx, Stage::Floor, |_| {})), &folder.join("pc-setup-3-waiting.png"));
    model.devices.extend(resting);
    let done: Show = |ui, ctx| step(ui, ctx, Stage::Done, |w| w.choose(SpaceKind::Stationary));
    let mut room = RoomSetup::default();
    room.make_stationary(glam::Vec3::new(-0.3, 0.0, 0.2), 0.3, 1.0, 0.0, CalibrationQuality::Good);
    model.room = Some(room);
    picture(&gpu, &mut prefs, &model, Of::Window(done), &folder.join("pc-setup-6-done.png"));
    model.config.iter_mut().for_each(|config| config.boundary.enabled = false);
    picture(&gpu, &mut prefs, &model, Of::Window(done), &folder.join("pc-setup-6-done-off.png"));
    if let Some(config) = &mut model.config {
        (config.boundary.enabled, config.boundary.headset, config.boundary.controllers) = (true, false, false);
    }
    picture(&gpu, &mut prefs, &model, Of::Window(done), &folder.join("pc-setup-6-done-never.png"));
    model.devices[0].pose.result = openvrx_core::pose::TrackingResult::Lost;
    model.devices.truncate(1);
    model.room = Some(RoomSetup::default());
    picture(&gpu, &mut prefs, &model, Of::Window(|ui, ctx| step(ui, ctx, Stage::Welcome, |_| {})), &folder.join("pc-setup-1-missing.png"));
}
