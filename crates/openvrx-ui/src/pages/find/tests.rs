//! Tests of the search: what is found, and that every hit leads somewhere.

use std::sync::{Arc, Mutex};

use egui::{vec2, Event, Key, Modifiers, RawInput, Rect};
use openvrx_assets::{AssetLibrary, SteamVrInstall};

use super::*;
use crate::app::{AppAction, RuntimeView};
use crate::backend::{Backend, Conn};
use crate::model::{test_device, Model};
use crate::pages::PageState;
use crate::prefs::Prefs;
use crate::render::Renderer;
use crate::windows::settings::SettingsWindow;

const SIZE: egui::Vec2 = vec2(800.0, 760.0);

/// A room with a play area: without one the page only sets one up.
fn room() -> openvrx_room_setup::RoomSetup {
    let corners: Vec<glam::Vec2> = [(-1.5, -1.5), (1.5, -1.5), (1.5, 1.5), (-1.5, 1.5)].map(glam::Vec2::from).to_vec();
    let mut room = openvrx_room_setup::RoomSetup { floor_height: Some(0.0), ..Default::default() };
    let play_area = openvrx_room_setup::largest_rectangle(&corners).unwrap();
    room.set_walls(openvrx_room_setup::Walls { play_area, corners }, 0.0);
    room
}

/// The Settings window without a window, of a made-up runtime.
pub struct Shown {
    ctx: egui::Context,
    pub size: egui::Vec2,
    backend: Backend,
    library: Arc<AssetLibrary>,
    renderer: Arc<Mutex<Renderer>>,
    pub model: Model,
    pub view: RuntimeView,
    pub prefs: Prefs,
    pub state: PageState,
    pub window: SettingsWindow,
    pub now: f64,
    pub actions: Vec<AppAction>,
}

impl Shown {
    pub fn new(name: &str) -> Shown {
        let ctx = egui::Context::default();
        openvrx_brand::theme::install_fonts(&ctx);
        let name = format!("openvrx-find-{name}-{}", std::process::id());
        let nowhere = if cfg!(windows) {
            openvrx_ipc::Endpoint::NamedPipe(format!(r"\\.\pipe\{name}"))
        } else {
            openvrx_ipc::Endpoint::Unix(std::env::temp_dir().join(name))
        };
        let backend = Backend::start(egui::Context::default(), nowhere);
        let library = Arc::new(AssetLibrary::new(SteamVrInstall::default()));
        let renderer = Arc::new(Mutex::new(Renderer::new(library.clone())));
        let mut model = Model::default();
        (model.conn, model.config, model.room) = (Conn::Connected, Some(Default::default()), Some(room()));
        model.info = Some(Default::default());
        model.devices =
            vec![test_device(0, DeviceClass::HeadMountedDisplay), test_device(1, DeviceClass::Controller), test_device(2, DeviceClass::GenericTracker)];
        let (prefs, state, window) = Default::default();
        let view = RuntimeView::Running;
        Shown { ctx, size: SIZE, backend, library, renderer, model, view, prefs, state, window, now: 1.0, actions: Vec::new() }
    }

    /// Draw it a tenth of a second later, and maybe do something to it first.
    pub fn frame(&mut self, events: Vec<Event>, act: impl FnOnce(&mut SettingsWindow, &mut PageCtx<'_>)) -> egui::FullOutput {
        self.now += 0.1;
        let modifiers = events.iter().find_map(|e| if let Event::Key { modifiers, .. } = e { Some(*modifiers) } else { None }).unwrap_or_default();
        let input =
            RawInput { screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, self.size)), time: Some(self.now), events, modifiers, focused: true, ..Default::default() };
        let mut act = Some(act);
        self.ctx.run(input, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let mut page = PageCtx {
                    model: &self.model,
                    backend: &self.backend,
                    prefs: &mut self.prefs,
                    state: &mut self.state,
                    now: self.now,
                    view: self.view,
                    actions: &mut self.actions,
                    daemon_exe: None,
                    library: &self.library,
                    renderer: &self.renderer,
                    skin_error: None,
                    font_problem: None,
                };
                if let Some(act) = act.take() {
                    act(&mut self.window, &mut page);
                }
                self.window.show(ui, &mut page);
            });
        })
    }

    fn press(&mut self, key: Key, modifiers: Modifiers) {
        self.frame(vec![Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers }], |_, _| {});
    }

    fn type_in(&mut self, text: &str) -> egui::FullOutput {
        self.frame(vec![Event::Text(text.to_owned())], |_, _| {})
    }

    pub fn click(&mut self, pos: egui::Pos2) {
        let button = |pressed| Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
        self.frame(vec![Event::PointerMoved(pos)], |_, _| {});
        self.frame(vec![button(true)], |_, _| {});
        self.frame(vec![button(false)], |_, _| {});
    }
}

/// Where a text was drawn, if any of it can be seen.
pub fn place_of(output: &egui::FullOutput, text: &str) -> Vec<Rect> {
    fn look(shape: &egui::Shape, text: &str, clip: Rect, places: &mut Vec<Rect>) {
        match shape {
            egui::Shape::Text(drawn) if drawn.galley.text() == text => {
                let rect = drawn.visual_bounding_rect();
                if clip.contains_rect(rect) {
                    places.push(rect);
                }
            }
            egui::Shape::Vec(shapes) => shapes.iter().for_each(|shape| look(shape, text, clip, places)),
            _ => {}
        }
    }
    let mut places = Vec::new();
    output.shapes.iter().for_each(|shape| look(&shape.shape, text, shape.clip_rect, &mut places));
    places
}

fn titles(query: &str) -> Vec<(&'static str, &'static str)> {
    found(query).iter().map(|hit| (hit.title(), hit.page.title())).collect()
}

#[test]
fn settings_are_found_by_what_people_call_them() {
    for (query, title, page) in [
        ("IPD", "Eye distance (IPD)", "Video"),
        ("eye distance", "Eye distance (IPD)", "Video"),
        ("ipd adjustment", "Eye distance (IPD)", "Video"),
        ("fade to the surroundings when a game hangs", "Fade out when a game hangs", "Video"),
        ("available to apps", "Use in games", "Devices"),
        ("launch at login", "Open at sign-in", "Startup"),
        ("supersampling", "Render resolution", "Video"),
        ("haptics", "Vibration", "Devices"),
        ("mic", "Microphone", "Audio"),
        ("boundary height", "Height", "Play area"),
        ("turn off controllers", "Turn unused devices off", "Devices"),
        ("tracker foot", "Worn on", "Devices"),
        ("chaperone", "Show the boundary", "Play area"),
        ("jitter", "Strength", "Tracking"),
        ("vive controllers calibration", "Tracker on your headset", "Tracking"),
        ("bluetooth", "Base stations", "Base stations"),
        ("accent", "Accent color", "Personalize"),
        ("replace picture", "Each device icon", "Personalize"),
        ("scale the surroundings", "Scene", "Personalize"),
        ("act as steamvr", "Act as SteamVR", "Startup"),
    ] {
        assert!(titles(query).contains(&(title, page)), "{query}: {:?}", titles(query));
    }
    assert!(found("toaster").is_empty() && found("  ").is_empty());
    assert!(found("ipd toaster").is_empty(), "every word has to occur");
}

/// Who learned the titles of before 0.1.4 still finds everything by them.
#[test]
fn settings_are_found_by_what_they_were_called() {
    for (old, title, page) in [
        ("IPD adjustment", "Eye distance (IPD)", "Video"),
        ("IPD override", "Eye distance (IPD)", "Video"),
        ("Frame rate cap", "Frame rate limit", "Video"),
        ("Fade to the surroundings when a game hangs", "Fade out when a game hangs", "Video"),
        ("Available to apps", "Use in games", "Devices"),
        ("Headset lying still counts as taken off", "Pause when the headset lies still", "Devices"),
        ("Pause VR when the computer is locked", "Pause when the PC is locked", "Devices"),
        ("Exit OpenVRX", "Close OpenVRX when unused", "Devices"),
        ("Turn devices off when OpenVRX ends", "Turn devices off on exit", "Devices"),
        ("Base station power management", "Power", "Base stations"),
        ("When OpenVRX ends", "When not in use", "Base stations"),
        ("Follow the headset", "Switch to the headset", "Audio"),
        ("Give Windows its devices back", "Switch back afterwards", "Audio"),
        ("Mirror to desktop", "Also play on the PC", "Audio"),
        ("Enable the camera", "Use the camera", "Camera"),
        ("Double-click the system button", "Show with a double-click", "Camera"),
        ("Show it", "View", "Camera"),
        ("Distance of the room", "Room distance", "Camera"),
        ("System button opens it", "Open with the system button", "Dashboard"),
        ("Dashboard opens on", "Opens on", "Dashboard"),
        ("Dim the application", "Dim the game", "Dashboard"),
        ("Pointer steadiness", "Steadiness", "Dashboard"),
        ("Pointer length", "Length", "Dashboard"),
        ("Recent ones on top", "Recent games on top", "Dashboard"),
        ("Detached width", "Width", "Dashboard"),
        ("Detached curvature", "Curvature", "Dashboard"),
        ("Come along when I turn away", "Follow me", "Dashboard"),
        ("Desktop opacity", "Opacity", "Dashboard"),
        ("Use it while the dashboard is closed", "Use it in games", "Dashboard"),
        ("Lean on a hand", "Tilt on a hand", "Dashboard"),
        ("Buttons beside the panel", "Side buttons", "Dashboard"),
        ("On the bar", "Layout", "Dashboard"),
        ("Bottom bar", "Batteries", "Dashboard"),
        ("Detached desktop", "Desktop outside the dashboard", "Dashboard"),
        ("Theater and hand", "Desktop outside the dashboard", "Dashboard"),
        ("Asynchronous reprojection", "Smooth late frames", "Video"),
        ("Filtering", "Smooth tracking", "Tracking"),
        ("Filter tracking", "Strength", "Tracking"),
        ("Boundary in the headset", "Boundary", "Play area"),
        ("Ready-made looks", "Preset", "Play area"),
        ("Starts to appear at", "Appears at", "Play area"),
        ("Fully there at", "Fully visible at", "Play area"),
        ("Own distance for the hands", "Own distance for controllers", "Play area"),
        ("Reach along the edge", "Visible width", "Play area"),
        ("Always show it", "Always show the line", "Play area"),
        ("Whole boundary outside", "Color everything when outside", "Play area"),
        ("Close the game that is running when another starts", "Close the running game when another starts", "Apps"),
        ("Applications with their own settings", "Apps with their own settings", "Apps"),
        ("For single applications", "For single apps", "Import from SteamVR"),
        ("Launch at login", "Open at sign-in", "Startup"),
        ("Start the runtime with OpenVRX", "Start VR when OpenVRX opens", "Startup"),
        ("Stop the runtime on exit", "Stop VR when OpenVRX closes", "Startup"),
        ("Start-up animation", "Startup animation", "Startup"),
        ("Show Getting Started", "Show the guide next time", "Startup"),
        ("Act as SteamVR while OpenVRX runs", "Act as SteamVR", "Startup"),
        ("Games start the runtime", "Games start VR", "Startup"),
        ("Warn when SteamVR runs too", "Warn when SteamVR is running", "Startup"),
        ("Look for drivers nothing registered", "Look for unregistered drivers", "Drivers"),
        ("Tell me when a headset's driver is off", "Warn when a headset's driver is off", "Drivers"),
        ("Drivers you added", "Your own drivers", "Drivers"),
        ("Where devices come from", "Device sources", "Drivers"),
        ("Startup / Shutdown", "Startup", "Startup"),
        ("Bluetooth", "Base stations", "Base stations"),
    ] {
        assert!(titles(old).contains(&(title, page)), "{old}: {:?}", titles(old));
    }
}

#[test]
fn what_is_called_so_comes_before_what_is_only_about_it() {
    assert_eq!(titles("vibration")[0], ("Vibration", "Devices"));
    assert_eq!(titles("audio")[0], ("Audio", "Audio"));
    let sound = titles("sound");
    let place = |title| sound.iter().position(|(found, _)| *found == title).expect("it is found");
    assert!(place("Sound") < place("Switch to the headset"), "{sound:?}");
}

#[test]
fn every_group_of_personalize_is_found() {
    for (section, title, _) in personalize::groups() {
        assert!(found(title).iter().any(|hit| hit.section == Some(section) && hit.title() == title), "{title}");
    }
}

#[test]
fn a_hit_inside_a_fold_opens_it() {
    let mut shown = Shown::new("fold");
    let hit = found("asynchronous reprojection")[0];
    shown.frame(Vec::new(), |window, page| window.go(Page::Video, page.now));
    let output = (0..5).map(|_| shown.frame(Vec::new(), |_, _| {})).last().unwrap();
    assert!(place_of(&output, "Smooth late frames").is_empty(), "it is folded away");
    shown.frame(Vec::new(), |window, page| window.open(hit, page));
    let output = (0..14).map(|_| shown.frame(Vec::new(), |_, _| {})).last().unwrap();
    assert!(!place_of(&output, "Smooth late frames").is_empty(), "it can be seen");
}

/// Fails when a page calls something differently than [`CARDS`] does.
#[test]
fn every_hit_leads_to_a_place_on_its_page() {
    let mut shown = Shown::new("every");
    let mut lost = Vec::new();
    for (hit, _) in all() {
        shown.frame(Vec::new(), |window, page| window.open(hit, page));
        assert_eq!(shown.window.page, hit.page);
        let there = (0..7).any(|_| {
            shown.frame(Vec::new(), |_, _| {});
            shown.window.is_there()
        });
        if !there {
            lost.push((hit.page.title(), hit.card, hit.row));
        }
    }
    assert!(lost.is_empty(), "not on their pages: {lost:#?}");
}

#[test]
fn the_category_of_a_page_that_was_opened_from_elsewhere_is_in_view() {
    let mut shown = Shown::new("category");
    // A new window only knows its size after its first frame.
    shown.size = vec2(10_000.0, 10_000.0);
    shown.frame(Vec::new(), |window, page| window.go(Page::About, page.now));
    shown.size = vec2(800.0, 560.0);
    let output = (0..12).map(|_| shown.frame(Vec::new(), |_, _| {})).last().unwrap();
    let places = place_of(&output, "About");
    assert!(places.iter().any(|place| place.right() < 208.0), "beside its title: {places:?}");
}

#[test]
fn a_click_on_a_hit_opens_its_page_at_the_setting() {
    let mut shown = Shown::new("click");
    shown.frame(Vec::new(), |_, _| {});
    shown.press(Key::F, Modifiers::COMMAND);
    shown.type_in("dead zone");
    let output = shown.frame(Vec::new(), |_, _| {});
    let line = place_of(&output, "Thumbstick dead zone");
    assert_eq!(line.len(), 1, "in the sidebar only");
    let click = |pressed| Event::PointerButton { pos: line[0].center(), button: egui::PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
    shown.frame(vec![Event::PointerMoved(line[0].center()), click(true)], |_, _| {});
    shown.frame(vec![click(false)], |_, _| {});
    assert_eq!(shown.window.page, Page::Devices);
    let output = (0..12).map(|_| shown.frame(Vec::new(), |_, _| {})).last().unwrap();
    let places = place_of(&output, "Thumbstick dead zone");
    assert!(places.iter().any(|place| place.left() > 220.0), "it can be seen on the page: {places:?}");
    assert_eq!(shown.window.search, "dead zone", "the other hits are still there");
    // Then the page is the user's again.
    (0..20).for_each(|_| _ = shown.frame(Vec::new(), |_, _| {}));
    assert!(!shown.window.leads(), "nothing is looked for any more");
}

#[test]
fn the_keyboard_searches_opens_and_clears() {
    let mut shown = Shown::new("keys");
    shown.frame(Vec::new(), |_, _| {});
    shown.type_in("x");
    assert_eq!(shown.window.search, "", "the field doesn't take the keyboard by itself");
    shown.press(Key::F, Modifiers::COMMAND);
    shown.type_in("microphone");
    assert_eq!(shown.window.search, "microphone");
    shown.press(Key::Enter, Modifiers::NONE);
    assert_eq!(shown.window.page, Page::Audio);
    shown.press(Key::Escape, Modifiers::NONE);
    assert_eq!(shown.window.search, "", "also after a hit was opened");
    shown.press(Key::F, Modifiers::COMMAND);
    shown.type_in("ipd");
    shown.press(Key::Escape, Modifiers::NONE);
    assert_eq!(shown.window.search, "");
}

#[test]
fn a_hit_among_the_advanced_settings_turns_them_on() {
    let mut shown = Shown::new("advanced");
    let hit = found("filter tracking")[0];
    assert!(hit.place(true).ends_with("Advanced") && !hit.place(false).contains("Advanced"));
    shown.frame(Vec::new(), |window, page| window.open(hit, page));
    shown.frame(Vec::new(), |_, _| {});
    assert!(shown.prefs.advanced);
    assert_eq!(shown.window.page, Page::Tracking);
    assert!(shown.actions.iter().any(|action| matches!(action, AppAction::SavePrefs)));
}

#[test]
fn the_user_is_told_when_a_setting_isnt_there() {
    let mut shown = Shown::new("missing");
    shown.model.devices.clear();
    let hit = found("worn on")[0];
    shown.frame(Vec::new(), |window, page| window.open(hit, page));
    (0..15).for_each(|_| _ = shown.frame(Vec::new(), |_, _| {}));
    let told = shown.actions.iter().filter(|action| matches!(action, AppAction::Notify(notice) if notice.title.contains("Worn on"))).count();
    assert_eq!(told, 1);
}
