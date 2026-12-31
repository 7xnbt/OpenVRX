//! Tests of the word "Outdated" in the title row: where it is, and what a
//! click on it does.

use egui::{Context, Event, FullOutput, Modifiers, PointerButton, RawInput};
use openvrx_assets::{AssetLibrary, SteamVrInstall};
use openvrx_brand::theme;
use openvrx_ipc::protocol::{ProviderSummary, RuntimeInfo};

use super::*;
use crate::backend::Conn;
use crate::model::test_device;
use crate::themes::built_in;

/// The status window without a window, with a newer version.
struct Shown {
    ctx: Context,
    window: StatusWindow,
    prefs: Prefs,
    model: Model,
    icons: DeviceIcons,
    menus: Menus,
    now: f64,
    actions: Vec<AppAction>,
}

impl Shown {
    fn new(devices: u32) -> Shown {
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

    fn frame(&mut self, events: Vec<Event>) -> FullOutput {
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
