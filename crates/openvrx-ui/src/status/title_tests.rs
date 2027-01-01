//! Tests of the word "Outdated" in the title row, and of the message with a
//! button below it: where they are, and what a click on them does.

use egui::{Context, Event, FullOutput, Modifiers, PointerButton, RawInput};
use openvrx_assets::{AssetLibrary, SteamVrInstall};
use openvrx_brand::theme;
use openvrx_core::hardware::{DriverMatch, HardwareItem, HardwareKind, HardwareReport, PanelState};
use openvrx_ipc::protocol::{LeftOutDriver, ProviderSummary, RuntimeInfo};
use openvrx_ipc::session::{AppApi, AppKind};
use openvrx_ipc::shared::SessionState;
use openvrx_ipc::status::SessionSummary;

use super::*;
use crate::backend::Conn;
use crate::model::test_device;
use crate::themes::built_in;

/// The status window without a window, with a newer version.
pub(super) struct Shown {
    ctx: Context,
    pub window: StatusWindow,
    pub prefs: Prefs,
    pub model: Model,
    icons: DeviceIcons,
    menus: Menus,
    pub now: f64,
    actions: Vec<AppAction>,
}

impl Shown {
    pub fn new(devices: u32) -> Shown {
        let ctx = Context::default();
        theme::install_fonts(&ctx);
        let mut window = StatusWindow::default();
        window.skip_boot();
        window.set_newer(Version::parse("9.9.9"));
        let mut model = Model::default();
        model.conn = Conn::Connected;
        model.devices = (0..devices).map(|i| test_device(i, DeviceClass::GenericTracker)).collect();
        let icons = DeviceIcons::new(Arc::new(AssetLibrary::new(SteamVrInstall::default())));
        Shown { ctx, window, prefs: Prefs::default(), model, icons, menus: Menus::default(), now: 1.0, actions: Vec::new() }
    }

    pub fn frame(&mut self, events: Vec<Event>) -> FullOutput {
        self.now += 0.05;
        let screen = Rect::from_min_size(Pos2::ZERO, vec2(1200.0, 500.0));
        let input = RawInput { screen_rect: Some(screen), time: Some(self.now), events, focused: true, ..Default::default() };
        self.ctx.run(input, |ctx| {
            let mut sc = StatusCtx {
                model: &self.model,
                config: None,
                prefs: &self.prefs,
                view: RuntimeView::Running,
                icons: &mut self.icons,
                menus: &mut self.menus,
                now: self.now,
                actions: &mut self.actions,
                detail: None,
            };
            self.window.show(ctx, &mut sc);
        })
    }

    /// Where something that can be clicked is.
    fn place(&mut self, id: Id) -> Option<Rect> {
        self.frame(Vec::new());
        self.ctx.read_response(id).map(|response| response.rect)
    }

    fn word(&mut self) -> Option<Rect> {
        self.place(Id::new("status-outdated"))
    }

    /// Press the mouse at one place and release it at another.  Returns what
    /// the window is told meanwhile.
    fn mouse(&mut self, from: Pos2, to: Pos2) -> Vec<ViewportCommand> {
        let button = |pos, pressed| Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
        let steps = [vec![Event::PointerMoved(from)], vec![button(from, true)], vec![Event::PointerMoved(to)], vec![button(to, false)], Vec::new()];
        steps.into_iter().flat_map(|events| self.frame(events).viewport_output.into_values().flat_map(|root| root.commands)).collect()
    }

    fn clicked(&mut self, at: Pos2) -> (Vec<AppAction>, Vec<ViewportCommand>) {
        let commands = self.mouse(at, at);
        (std::mem::take(&mut self.actions), commands)
    }
}

/// A game that is running.
pub(super) fn game() -> SessionSummary {
    SessionSummary {
        session: 2,
        api: AppApi::OpenVr,
        kind: AppKind::Scene,
        name: "A game".into(),
        app_key: "test.game".into(),
        pid: 4000,
        state: SessionState::Focused,
        fps: 90.0,
        render_size: [0, 0],
    }
}

/// The window with a driver that was left out after its last starts.
fn with_a_driver_left_out(text: &str, headset: bool) -> Shown {
    let mut shown = Shown::new(0);
    shown.window.set_newer(None);
    let left_out = vec![LeftOutDriver { name: "lighthouse".into(), text: text.into() }];
    shown.model.info = Some(RuntimeInfo { problems: vec![text.into()], left_out, ..RuntimeInfo::default() });
    if headset {
        let item = HardwareItem {
            key: "headset/1".into(),
            name: "A headset".into(),
            vendor: String::new(),
            kind: HardwareKind::Headset,
            serial: None,
            usb: Vec::new(),
            panel: PanelState::Missing,
            display: None,
            driver: DriverMatch::Installed { name: "lighthouse".into(), path: String::new() },
            blocked: None,
        };
        shown.model.live.hardware = Some(Ok(HardwareReport { items: vec![item], generation: 1 }));
    }
    shown
}

/// What the runtime says about them (`left_out_text` in `openvrxd`).
const LEFT_OUT: [&str; 2] = ["lighthouse crashed twice while starting.", "OpenVRX closed several times while lighthouse was starting."];

#[test]
fn a_driver_that_was_left_out_fits_with_its_button() {
    for (text, headset) in LEFT_OUT.into_iter().flat_map(|text| [(text, true), (text, false)]) {
        let mut shown = with_a_driver_left_out(text, headset);
        shown.frame(Vec::new());
        let mut said = Vec::new();
        for shape in shown.frame(Vec::new()).shapes {
            if let egui::Shape::Text(text) = shape.shape {
                assert!(!text.galley.elided, "{} is cut off", text.galley.job.text);
                said.push(text.galley.job.text.clone());
            }
        }
        let title = if headset { "Headset driver off" } else { "Driver turned off" };
        assert!([title, text, "Try again"].iter().all(|part| said.iter().any(|said| said == part)), "{said:?}");
        let button = shown.place(Id::new("status-try-again")).unwrap();
        assert!(shown.window.panel.contains_rect(button));
        let (actions, commands) = shown.clicked(button.center());
        assert!(matches!(&actions[..], [AppAction::Send(Command::TryDriver(driver))] if driver == "lighthouse"), "{}", actions.len());
        assert_eq!(commands, []);
        // Beside it is the way to more about it.
        let (actions, _) = shown.clicked(button.left_center() - vec2(30.0, 0.0));
        assert!(matches!(actions[..], [AppAction::Navigate(Page::Devices)]), "{}", actions.len());
    }
}

/// Drivers may have any name.
#[test]
fn a_driver_with_a_long_name_leaves_the_button_its_place() {
    let name = "a_driver_for_headsets_of_a_company_with_a_very_long_name".to_owned();
    for text in LEFT_OUT {
        let mut shown = with_a_driver_left_out(&text.replace("lighthouse", &name), false);
        shown.model.info.as_mut().unwrap().left_out[0].name = name.clone();
        let button = shown.place(Id::new("status-try-again")).unwrap();
        for shape in shown.frame(Vec::new()).shapes {
            if let egui::Shape::Text(text) = shape.shape {
                let (rect, said) = (text.visual_bounding_rect(), text.galley.job.text.clone());
                assert!(shown.window.panel.contains_rect(rect), "{said:?} is outside of the window");
                assert!(said == "Try again" || !button.intersects(rect), "{said:?} is on the button");
            }
        }
        let (actions, _) = shown.clicked(button.center());
        assert!(matches!(&actions[..], [AppAction::Send(Command::TryDriver(driver))] if *driver == name), "{}", actions.len());
    }
}

/// `OVX_PAGE_PICTURES=<folder>`, as for [`crate::page_pictures`].
#[cfg(windows)]
#[test]
#[ignore = "only makes pictures"]
fn left_out_driver_pictures() {
    use openvrx_dashboard::gpu::{Adapter, Canvas, Gpu, Painter};
    const SCALE: f32 = 2.0;

    let folder = std::path::PathBuf::from(std::env::var_os("OVX_PAGE_PICTURES").expect("OVX_PAGE_PICTURES names a folder"));
    let gpu = Gpu::new(Adapter::Software).unwrap();
    for (n, text) in LEFT_OUT.into_iter().enumerate() {
        let mut shown = with_a_driver_left_out(text, n == 0);
        shown.ctx.set_pixels_per_point(SCALE);
        let mut painter = Painter::new(&gpu).unwrap();
        let mut picture = None;
        for _ in 0..5 {
            let output = shown.frame(Vec::new());
            painter.update(&gpu, &output.textures_delta).unwrap();
            let size = (shown.window.panel.max + shown.window.panel.min.to_vec2()).to_vec2() * output.pixels_per_point;
            let canvas = Canvas::new(&gpu, size.x as u32, size.y as u32).unwrap();
            let shapes = shown.ctx.tessellate(output.shapes, output.pixels_per_point);
            painter.paint(&gpu, &canvas, &shapes, output.pixels_per_point).unwrap();
            painter.forget(&output.textures_delta.free);
            picture = Some((canvas, size));
        }
        let (canvas, size) = picture.unwrap();
        let bytes: Vec<u8> = canvas.read(&gpu).unwrap().chunks_exact(4).flat_map(|p| [p[0], p[1], p[2]]).collect();
        let file = folder.join(format!("status-left-out-{n}.png"));
        image::save_buffer(file, &bytes, size.x as u32, size.y as u32, image::ExtendedColorType::Rgb8).unwrap();
    }
}

/// Every title, note and width that the word has to get along with.
fn windows() -> Vec<(String, Shown)> {
    let mut windows = Vec::new();
    let long = "The computer in the living room, upstairs";
    for (devices, simulated, title) in [(0, false, ""), (1, true, ""), (0, true, long), (0, false, long), (12, true, "Living room")] {
        for (show_title, shadow) in [(true, true), (false, false)] {
            let mut shown = Shown::new(devices);
            shown.prefs.status_layout.title = title.into();
            (shown.prefs.skin.show_title, shown.prefs.skin.shadow) = (show_title, shadow);
            if simulated {
                let simulation = ProviderSummary { simulation: true, ..ProviderSummary::default() };
                shown.model.info = Some(RuntimeInfo { providers: vec![simulation], ..RuntimeInfo::default() });
                assert!(shown.model.simulated());
            }
            windows.push((format!("{devices} devices, simulated {simulated}, title {title:?} {show_title}"), shown));
        }
    }
    windows
}

#[test]
fn outdated_has_its_place_between_the_title_and_the_buttons() {
    for (name, mut shown) in windows() {
        let word = shown.word().unwrap();
        let [menu, minimize, close] = ["Menu", "Minimize", "Exit OpenVRX"].map(|button| shown.place(Id::new(("status-title", button))).unwrap());
        assert!(word.left() > menu.right() && word.right() <= minimize.left() && minimize.right() <= close.left() + 0.01, "{name}: {word:?}, {minimize:?}");
        assert!(shown.window.panel.contains_rect(word) && word.width() > 40.0 && word.y_range().contains(minimize.center().y), "{name}: {word:?}");
    }
}

#[test]
fn a_click_on_outdated_opens_about_and_doesnt_move_the_window() {
    for (name, mut shown) in windows() {
        let word = shown.word().unwrap();
        let (actions, commands) = shown.clicked(word.center());
        assert!(matches!(actions[..], [AppAction::Navigate(Page::About)]), "{name}: {}", actions.len());
        assert_eq!(commands, [], "{name}");
        // Pressed there and moved away, it isn't the window that is meant.
        let commands = shown.mouse(word.center(), word.center() + vec2(0.0, 60.0));
        assert!(shown.actions.is_empty() && commands.is_empty(), "{name}: {commands:?}");

        // Everything beside it works as before.
        let [minimize, close] = ["Minimize", "Exit OpenVRX"].map(|button| shown.place(Id::new(("status-title", button))).unwrap());
        assert_eq!(shown.clicked(minimize.left_center() + vec2(1.0, 0.0)).1, [ViewportCommand::Minimized(true)], "{name}");
        assert!(matches!(shown.clicked(close.center()).0[..], [AppAction::Exit]), "{name}");
        let message = pos2(shown.window.panel.center().x, shown.window.panel.top() + font::grown(50.0));
        assert_eq!(shown.mouse(message, message + vec2(30.0, 0.0)), [ViewportCommand::StartDrag], "{name}");
    }
}

#[test]
fn nothing_is_outdated_while_there_is_no_newer_version() {
    let mut shown = Shown::new(1);
    shown.window.set_newer(None);
    assert_eq!(shown.word(), None);
}

/// How far two colors are apart, as the web's accessibility rules count.
fn contrast(a: Color32, b: Color32) -> f32 {
    let light = |color: Color32| {
        let [r, g, b, _] = egui::Rgba::from(color).to_array();
        0.2126 * r + 0.7152 * g + 0.0722 * b + 0.05
    };
    let (a, b) = (light(a), light(b));
    a.max(b) / a.min(b)
}

#[test]
fn outdated_reads_well_on_every_theme() {
    for theme in built_in(&crate::skin::Skin::default()) {
        let mut prefs = Prefs::default();
        theme.apply(&mut prefs);
        let ink = Ink::new(&prefs.skin, &BackgroundCache::default(), &prefs.look);
        let color = ink.readable(Palette::of(&prefs.look).warn);
        assert!(contrast(color, ink.ground().back) >= 3.0, "{}: {color:?} on {:?}", theme.name, ink.ground().back);
        assert_ne!(color, ink.text, "{}", theme.name);
    }
}
