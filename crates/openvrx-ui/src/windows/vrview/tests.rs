//! What keys and clicks do to the window of the VR View.

use egui::{Context, Event, Modifiers, PointerButton, Pos2, RawInput, Shape, ViewportInfo};
use openvrx_assets::{AssetLibrary, SteamVrInstall};
use openvrx_ipc::shared::{MirrorBlock, SharedBlock};
use openvrx_ipc::status::CompositorStatus;

use super::*;
use crate::model::test_device;

const SIZE: egui::Vec2 = vec2(1000.0, 700.0);

#[test]
fn devices_are_as_high_above_the_floor_as_in_the_room() {
    let mut device = test_device(0, DeviceClass::HeadMountedDisplay);
    device.pose = openvrx_core::pose::Pose { position: Vec3::new(0.5, 0.8, -1.0), ..openvrx_core::pose::Pose::identity_valid() };
    let mut model = Model::default();
    model.devices.push(device);
    let place = |model: &Model| objects(model, None)[0].transform.w_axis.truncate();
    assert_eq!(place(&model), Vec3::new(0.5, 0.8, -1.0), "without a room its floor is where the scene's is");
    // Base stations may count heights from one of them.
    model.room = Some(openvrx_room_setup::RoomSetup { floor_height: Some(-0.9), ..Default::default() });
    assert!(place(&model).distance(Vec3::new(0.5, 1.7, -1.0)) < 1e-6);
}

#[test]
fn the_spectator_goes_around_the_middle_of_the_play_area() {
    let mut model = Model::default();
    let orbit = Orbit::default();
    let from = |model: &Model| orbit.in_room(origin(model));
    let (_, nowhere) = from(&model);
    let room = openvrx_room_setup::RoomSetup { play_area_center: Vec3::new(0.5, 0.0, -2.5), play_area_yaw: 1.2, ..Default::default() };
    model.room = Some(room);
    let (view, eye) = from(&model);
    let middle = view.transform_point3(Vec3::new(0.5, 1.0, -2.5));
    assert!(middle.distance(Vec3::NEG_Z * orbit.distance) < 1e-4, "it looks at the middle: {middle}");
    assert!(view.transform_point3(eye).length() < 1e-4);
    // It sees the front of the play area from the same side in every room.
    let turned = glam::Quat::from_rotation_y(1.2) * nowhere + Vec3::new(0.5, 0.0, -2.5);
    assert!(eye.distance(turned) < 1e-4, "{eye}");
}

/// The window with nobody to send it pictures.
struct Window {
    ctx: Context,
    view: VrView,
    prefs: Prefs,
    model: Model,
    runtime: RuntimeView,
    renderer: Arc<Mutex<Renderer>>,
    fullscreen: bool,
    now: f64,
    saved: usize,
    size: egui::Vec2,
    /// What was written in it last, and where.
    words: Vec<(String, Rect)>,
    /// Areas that were filled, with their color.
    fills: Vec<(Rect, Color32)>,
}

impl Window {
    fn new(prefs: Prefs) -> Window {
        let ctx = Context::default();
        openvrx_brand::theme::install_look(&ctx, &prefs.appearance());
        let library = Arc::new(AssetLibrary::new(SteamVrInstall::default()));
        let renderer = Arc::new(Mutex::new(Renderer::new(library)));
        Window {
            ctx,
            view: VrView::default(),
            prefs,
            model: Model::default(),
            runtime: RuntimeView::Stopped,
            renderer,
            fullscreen: false,
            now: 1.0,
            saved: 0,
            size: SIZE,
            words: Vec::new(),
            fills: Vec::new(),
        }
    }

    /// One frame; the window does what it is told.  Returns the commands.
    fn frame(&mut self, events: Vec<Event>) -> Vec<ViewportCommand> {
        self.now += 0.05;
        let info = ViewportInfo { fullscreen: Some(self.fullscreen), focused: Some(true), ..Default::default() };
        let input = RawInput {
            viewports: std::iter::once((egui::ViewportId::ROOT, info)).collect(),
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, self.size)),
            time: Some(self.now),
            focused: true,
            events,
            ..Default::default()
        };
        let mut actions = Vec::new();
        let output = self.ctx.run(input, |ctx| {
            egui::CentralPanel::default().frame(egui::Frame::NONE).show(ctx, |ui| {
                self.view.show(ui, &self.model, self.runtime, &mut self.prefs, &self.renderer, self.now, &mut actions);
            });
        });
        self.saved += actions.iter().filter(|action| matches!(action, AppAction::SavePrefs)).count();
        (self.words, self.fills) = (Vec::new(), Vec::new());
        for shape in &output.shapes {
            match &shape.shape {
                Shape::Text(text) => self.words.push((text.galley.text().to_owned(), text.visual_bounding_rect())),
                Shape::Rect(rect) => self.fills.push((rect.rect, rect.fill)),
                _ => {}
            }
        }
        let commands = output.viewport_output.into_values().flat_map(|viewport| viewport.commands).collect::<Vec<_>>();
        for command in &commands {
            if let ViewportCommand::Fullscreen(fullscreen) = command {
                self.fullscreen = *fullscreen;
            }
        }
        commands
    }

    fn press(&mut self, key: Key) {
        let event = |pressed| Event::Key { key, physical_key: None, pressed, repeat: false, modifiers: Modifiers::NONE };
        self.frame(vec![event(true)]);
        self.frame(vec![event(false)]);
    }

    fn click(&mut self, at: Pos2) {
        self.frame(vec![Event::PointerMoved(at)]);
        for pressed in [true, false] {
            self.frame(vec![Event::PointerButton { pos: at, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE }]);
        }
    }

    fn wait(&mut self, seconds: f64) {
        for _ in 0..(seconds / 0.05) as usize {
            self.frame(Vec::new());
        }
    }

    /// Where this was written last, if it was.
    fn finds(&self, text: &str) -> Option<Rect> {
        self.words.iter().find(|(word, _)| word.contains(text)).map(|(_, place)| *place)
    }

    /// The bar is there.
    fn has_bar(&self) -> bool {
        self.finds("Spectator").is_some()
    }
}

fn prefs(change: impl FnOnce(&mut crate::prefs::VrViewPrefs)) -> Prefs {
    let mut prefs = Prefs::default();
    change(&mut prefs.vr_view);
    prefs
}

const MIDDLE: Pos2 = pos2(500.0, 400.0);

/// Whatever the reason is, the view is as black as a screen that is off.
#[test]
fn without_a_picture_the_view_is_black_and_says_nothing() {
    let broken = CompositorStatus { problem: Some("Its cable is out.".into()), ..CompositorStatus::default() };
    let headset = vec![test_device(0, DeviceClass::HeadMountedDisplay)];
    for (runtime, devices, compositor) in [
        (RuntimeView::Stopped, Vec::new(), None),
        (RuntimeView::Starting, Vec::new(), None),
        (RuntimeView::Running, Vec::new(), None),
        (RuntimeView::Running, headset.clone(), None),
        (RuntimeView::Running, headset, Some(broken)),
        (RuntimeView::Stopping, Vec::new(), None),
    ] {
        for (eyes, hide_bar) in [(EyeMode::Both, false), (EyeMode::Left, true)] {
            let mut window = Window::new(prefs(|view| (view.eyes, view.hide_bar) = (eyes, hide_bar)));
            (window.runtime, window.model.devices) = (runtime, devices.clone());
            window.model.live.compositor = compositor.clone();
            window.wait(3.0);
            let top = if hide_bar { 0.0 } else { BAR + 4.0 };
            let below: Vec<_> = window.words.iter().filter(|(_, place)| place.bottom() > top).collect();
            assert!(below.is_empty(), "{runtime:?}: {below:?}");
            let view = Rect::from_min_max(pos2(0.0, top), SIZE.to_pos2());
            let (_, color) = window.fills.iter().rfind(|(place, color)| place.contains_rect(view) && *color != Color32::TRANSPARENT).unwrap();
            assert_eq!(*color, Color32::BLACK, "{runtime:?}");
        }
    }
    // It is drawn, and doesn't arrive.
    let name = format!("Local\\OpenVRX.Test.Waiting.{}", std::process::id());
    let block = SharedBlock::<MirrorBlock>::create(&name).unwrap();
    block.publish();
    let mut window = Window::new(Prefs::default());
    for now in [0.0, 0.5, 5.0, 60.0] {
        let output = window.ctx.run(RawInput::default(), |ctx| {
            egui::CentralPanel::default().frame(egui::Frame::NONE).show(ctx, |ui| {
                window.view.headset(ui, ui.max_rect(), Some(&name), &window.prefs, now);
            });
        });
        let seen = |shape: &Shape| !matches!(shape, Shape::Noop) && !matches!(shape, Shape::Rect(rect) if rect.fill == Color32::TRANSPARENT);
        assert!(!output.shapes.iter().any(|shape| seen(&shape.shape)), "after {now} s: {:?}", output.shapes);
    }
    assert!(block.wanted(openvrx_core::time::shared_now_ns()).is_some(), "it goes on asking");
}

#[test]
fn the_spectators_help_comes_when_its_switch_is_asked() {
    let mut window = Window::new(Prefs::default());
    window.wait(0.2);
    let part = |window: &Window, name: &str| window.finds(name).expect("the switch is there").center();
    for (name, helps) in [("Left eye", false), ("Spectator", true)] {
        window.frame(vec![Event::PointerMoved(part(&window, name))]);
        window.wait(2.0);
        assert_eq!(window.finds("Drag to turn").is_some(), helps, "{name}");
    }
    // Nothing is written over the room itself.
    window.click(part(&window, "Spectator"));
    window.frame(vec![Event::PointerMoved(MIDDLE)]);
    window.wait(1.0);
    assert_eq!(window.prefs.vr_view.eyes, EyeMode::Spectator);
    assert!(window.words.iter().all(|(_, place)| place.bottom() < BAR + 10.0), "{:?}", window.words);
}

/// Whatever doesn't work there, it is told elsewhere.
#[test]
fn nothing_is_written_over_the_spectators_view() {
    let mut window = Window::new(prefs(|view| view.eyes = EyeMode::Spectator));
    let stats = window.renderer.lock().unwrap().stats();
    for failure in [None, Some("the graphics driver is too old".to_owned())] {
        let missing_models = crate::render::MissingModels { replaced: vec!["a_headset".into()], not_drawn: vec!["a_glove".into()] };
        *stats.lock().unwrap() =
            crate::render::RenderStats { failure: failure.clone(), missing_models, panorama_problem: Some("it isn't a picture".into()), ..Default::default() };
        window.wait(0.2);
        let below: Vec<_> = window.words.iter().filter(|(_, place)| place.bottom() > BAR + 4.0).collect();
        assert!(window.has_bar() && below.is_empty(), "{failure:?}: {below:?}");
        let (_, color) = window.fills.iter().rfind(|(place, _)| place.contains(MIDDLE)).unwrap();
        assert_eq!(*color, Color32::BLACK, "{failure:?}");
    }
}

#[test]
fn f11_and_a_double_click_fill_the_screen_and_esc_leaves_it() {
    let mut window = Window::new(Prefs::default());
    window.wait(0.2);
    assert!(!window.fullscreen);
    window.press(Key::F11);
    assert!(window.fullscreen && window.prefs.vr_view.fullscreen && window.saved == 1);
    window.press(Key::F11);
    assert!(!window.fullscreen && !window.prefs.vr_view.fullscreen);
    window.click(MIDDLE);
    window.click(MIDDLE);
    assert!(window.fullscreen, "a double click");
    window.press(Key::Escape);
    assert!(!window.fullscreen);
    window.press(Key::Escape);
    assert!(!window.fullscreen && window.saved == 4);
    window.prefs.vr_view.eyes = EyeMode::Spectator;
    window.wait(1.0);
    window.click(MIDDLE);
    window.click(MIDDLE);
    assert!(!window.fullscreen, "there it turns the camera back");
}

#[test]
fn it_opens_in_fullscreen_only_when_it_was_left_so_and_the_user_wants_that() {
    for (left, again) in [(false, false), (true, false), (false, true), (true, true)] {
        let mut window = Window::new(prefs(|view| (view.fullscreen, view.fullscreen_again) = (left, again)));
        window.wait(0.3);
        assert_eq!(window.fullscreen, left && again, "left in fullscreen: {left}, return to it: {again}");
        assert_eq!(window.prefs.vr_view.fullscreen, left && again);
        window.view.close();
        assert_eq!(window.prefs.vr_view.fullscreen, left && again, "closing it changes nothing");
    }
}

#[test]
fn the_window_stays_on_top_while_the_user_wants_it() {
    let level = |commands: Vec<ViewportCommand>| {
        commands.into_iter().find_map(|command| if let ViewportCommand::WindowLevel(level) = command { Some(level) } else { None })
    };
    let mut window = Window::new(Prefs::default());
    assert_eq!(level(window.frame(Vec::new())), None, "nobody asked for anything");
    window.prefs.vr_view.on_top = true;
    assert_eq!(level(window.frame(Vec::new())), Some(WindowLevel::AlwaysOnTop));
    assert_eq!(level(window.frame(Vec::new())), None, "once");
    window.prefs.vr_view.on_top = false;
    assert_eq!(level(window.frame(Vec::new())), Some(WindowLevel::Normal));
}

#[test]
fn a_hidden_bar_comes_with_the_mouse_and_can_be_used() {
    let mut window = Window::new(prefs(|view| view.hide_bar = true));
    window.frame(vec![Event::PointerMoved(MIDDLE)]);
    window.wait(3.0);
    assert!(!window.has_bar());
    // Where its options button is when it's there: nothing happens.
    let options = pos2(SIZE.x - 60.0, BAR / 2.0);
    window.click(options);
    assert!(!window.view.options);
    window.wait(1.0);
    window.frame(vec![Event::PointerMoved(pos2(500.0, 1.0))]);
    window.wait(0.5);
    assert!(window.has_bar());
    window.click(options);
    assert!(window.view.options, "the button is pressed");
    window.frame(vec![Event::PointerMoved(MIDDLE)]);
    window.wait(2.0);
    assert!(window.has_bar(), "it stays while its options are open");
    window.press(Key::Escape);
    window.wait(2.0);
    assert!(!window.view.options && !window.has_bar());
}

#[test]
fn the_options_close_with_a_click_beside_them() {
    let mut window = Window::new(Prefs::default());
    window.wait(0.2);
    window.click(pos2(SIZE.x - 60.0, BAR / 2.0));
    window.wait(0.5);
    assert!(window.view.options);
    window.click(pos2(SIZE.x - 200.0, 150.0));
    window.wait(0.2);
    assert!(window.view.options, "a click on them");
    window.click(pos2(200.0, 500.0));
    assert!(!window.view.options);
}

#[test]
fn the_window_is_fitted_to_the_picture_and_only_to_a_bar_that_takes_room() {
    // All options are seen without scrolling.
    const TALL: f32 = 1400.0;
    // All that the window asks for when the button is pressed over a picture
    // there.
    let fitted = |hide_bar: bool, picture: Rect| {
        let mut window = Window::new(prefs(|view| (view.whole, view.hide_bar) = (true, hide_bar)));
        window.size = vec2(1000.0, TALL);
        window.view.options = true;
        window.wait(1.0);
        let button = window.finds("Fit the window").expect("the button is there").center();
        let click = |pressed| Event::PointerButton { pos: button, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
        let mut sizes = Vec::new();
        for event in [Event::PointerMoved(button), click(true), click(false)] {
            // Nobody sends one here.
            window.view.picture = Some(picture);
            let commands = window.frame(vec![event]);
            sizes.extend(commands.into_iter().filter_map(|command| if let ViewportCommand::InnerSize(size) = command { Some(size) } else { None }));
        }
        sizes
    };
    let wide = |top: f32, height: f32| Rect::from_min_size(pos2(0.0, top), vec2(1000.0, height));
    let above = match fitted(false, wide(300.0, 600.0))[..] {
        [size] if size.x == 1000.0 => size.y - 600.0,
        ref other => panic!("one size as wide as the picture: {other:?}"),
    };
    assert!((BAR..BAR + 20.0).contains(&above), "the bar is above it, not over it: {above}");
    assert_eq!(fitted(true, wide(300.0, 600.0)), [vec2(1000.0, 600.0)], "the bar is over it");
    assert_eq!(fitted(false, wide(above, TALL - above)), [], "it fits already");
    assert_eq!(fitted(true, wide(0.0, TALL)), [], "it fits already, also below the bar");
    assert_eq!(fitted(true, wide(BAR / 2.0, TALL - BAR)), [vec2(1000.0, TALL - BAR)], "edges as high as the bar are empty too");
}
