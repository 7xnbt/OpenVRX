//! The page with made-up files of SteamVR: what is offered, what a click
//! does, and what isn't touched.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use egui::{Event, PointerButton, Pos2, Rect, Shape};
use openvrx_assets::{AssetLibrary, SteamVrInstall};
use openvrx_core::device::DeviceClass;
use openvrx_room_setup::RoomSetup;

use super::*;
use crate::backend::Backend;
use crate::model::{test_device, Model};
use crate::pages::{room, PageState};
use crate::prefs::Prefs;
use crate::render::Renderer;

/// A binding file with one button.
fn binding(app: &str, controller: &str, name: &str, more: &str) -> String {
    format!(
        r#"{{ "app_key" : "{app}", "controller_type" : "{controller}", "name" : "{name}", "category" : "steamvr_input", {more} "bindings" : {{ "/actions/main" : {{
            "sources" : [ {{ "path" : "/user/hand/left/input/trigger", "mode" : "button", "inputs" : {{ "click" : {{ "output" : "/actions/main/in/fire" }} }} }} ] }} }} }}"#
    )
}

/// Made-up files of SteamVR below `folder`: play areas in the tracking
/// spaces 26 and 2, and bindings in every state.
pub(crate) fn made_up(folder: &Path) {
    let write = |name: &str, content: &str| {
        let file = folder.join(name);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, content).unwrap();
    };
    let wall = |a: [f32; 2], b: [f32; 2]| format!("[[{}, 0, {}], [{0}, 2.43, {1}], [{2}, 2.43, {3}], [{2}, 0, {3}]]", a[0], a[1], b[0], b[1]);
    let walls = |corners: &[[f32; 2]]| -> String {
        corners.iter().zip(corners.iter().cycle().skip(1)).map(|(a, b)| wall(*a, *b)).collect::<Vec<_>>().join(", ")
    };
    let l_shape = walls(&[[-1.6, -1.2], [-1.6, 1.3], [0.4, 1.3], [0.4, 0.7], [1.5, 0.7], [1.5, -1.2]]);
    let square = walls(&[[-1.0, -1.0], [-1.0, 1.0], [1.0, 1.0], [1.0, -1.0]]);
    write(
        "steam/config/chaperone_info.vrchap",
        &format!(
            r#"{{ "jsonid" : "chaperone_info", "version" : 5, "universes" : [
                {{ "collision_bounds" : [ {l_shape} ], "play_area" : [3, 1.75], "seated" : {{ "translation" : [0.2, 0.1, 0], "yaw" : 0.4 }},
                   "standing" : {{ "translation" : [-0.3, 1.2, 0.2], "yaw" : 0.35 }}, "time" : "Sat Mar 07 12:00:00 2026", "universeID" : "26" }},
                {{ "collision_bounds" : [ {square} ], "play_area" : [2, 2], "standing" : {{ "translation" : [0, 0, 0], "yaw" : 0 }},
                   "time" : "Sun Mar 08 09:05:00 2026", "universeID" : "2" }} ] }}"#
        ),
    );
    write(
        "steam/config/steamvr.vrsettings",
        r#"{ "steamvr" : { "motionSmoothing" : true, "renderTargetMultiplier" : 1.25, "enableHomeApp" : false },
            "steam.app.1" : { "worldScale" : 0.8,
                "knuckles_250820_CurrentURL_steamvrinput" : "vr-input-workshop://11", "knuckles_250820_AutosaveURL_steamvrinput" : "vr-input-workshop://11",
                "oculus_touch_250820_CurrentURL_steamvrinput" : "vr-input-workshop://12", "oculus_touch_250820_AutosaveURL_steamvrinput" : "vr-input-workshop://13" },
            "steam.app.2" : { "knuckles_250820_CurrentURL_steamvrinput" : "vr-input-workshop://14", "vive_tracker_waist_250820_CurrentURL" : "vr-input-workshop://15" },
            "sample.overlay" : { "vive_controller_250820_CurrentURL_openxr" : "vr-input-workshop://16" } }"#,
    );
    write("steam/steamapps/appmanifest_1.acf", r#""AppState" { "name" "Sample game" }"#);
    write("steam/steamapps/appmanifest_2.acf", r#""AppState" { "name" "Clay" }"#);
    let other = r#""options" : { "simulated_controller_type" : "oculus_touch" },"#;
    write("steam/steamapps/workshop/content/250820/12/12_legacy.bin", &binding("steam.app.1", "oculus_touch", "Left-handed", ""));
    write("steam/steamapps/workshop/content/250820/14/14.json", &binding("steam.app.2", "knuckles", "Grip to grab", other));
    write("documents/steamvr/input/steam.app.1_knuckles.json", &binding("steam.app.1", "knuckles", "Mine", ""));
    write("documents/steamvr/input/steam.app.1_oculus_touch.json", &binding("steam.app.1", "oculus_touch", "An older try", ""));
}

struct Bench {
    ctx: egui::Context,
    backend: Backend,
    library: Arc<AssetLibrary>,
    renderer: Arc<Mutex<Renderer>>,
    prefs: Prefs,
    state: PageState,
    model: Model,
    now: f64,
    folder: PathBuf,
    actions: Vec<AppAction>,
}

impl Bench {
    fn new(name: &str) -> Self {
        let folder = std::env::temp_dir().join(format!("openvrx-steamvr-page-{name}-{}", std::process::id()));
        std::fs::remove_dir_all(&folder).ok();
        made_up(&folder);
        let ctx = egui::Context::default();
        openvrx_brand::theme::install_fonts(&ctx);
        let nowhere = format!("openvrx-steamvr-page-{name}-{}", std::process::id());
        #[cfg(windows)]
        let nowhere = openvrx_ipc::Endpoint::NamedPipe(format!(r"\\.\pipe\{nowhere}"));
        #[cfg(not(windows))]
        let nowhere = openvrx_ipc::Endpoint::Unix(std::env::temp_dir().join(nowhere));
        let library = Arc::new(AssetLibrary::new(SteamVrInstall::default()));
        let renderer = Arc::new(Mutex::new(Renderer::new(library.clone())));
        let mut model = Model::default();
        (model.conn, model.config, model.room) = (Conn::Connected, Some(RuntimeConfig::default()), Some(own_room()));
        model.room_status.space = Some("lighthouse:1a".into());
        model.devices = vec![test_device(0, DeviceClass::HeadMountedDisplay)];
        let state = PageState { steamvr: State::in_folder(&folder), ..PageState::default() };
        let backend = Backend::start(egui::Context::default(), nowhere);
        Self { ctx, backend, library, renderer, prefs: Prefs::default(), state, model, now: 10.0, folder, actions: Vec::new() }
    }

    /// Draw the page and return every text on it, and where it is.
    fn frame(&mut self, events: Vec<Event>, page: fn(&mut Ui, &mut PageCtx<'_>)) -> Vec<(String, Rect)> {
        self.now += 0.05;
        let screen_rect = Some(Rect::from_min_size(Pos2::ZERO, vec2(800.0, 3000.0)));
        let input = egui::RawInput { screen_rect, time: Some(self.now), events, focused: true, ..Default::default() };
        let output = self.ctx.run(input, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let mut ctx = PageCtx {
                    model: &self.model,
                    backend: &self.backend,
                    prefs: &mut self.prefs,
                    state: &mut self.state,
                    now: self.now,
                    view: if self.model.connected() { RuntimeView::Running } else { RuntimeView::Stopped },
                    actions: &mut self.actions,
                    daemon_exe: None,
                    library: &self.library,
                    renderer: &self.renderer,
                    skin_error: None,
                    font_problem: None,
                };
                page(ui, &mut ctx);
            });
        });
        fn look(shape: &Shape, texts: &mut Vec<(String, Rect)>) {
            match shape {
                Shape::Text(text) => texts.push((text.galley.text().to_owned(), text.visual_bounding_rect())),
                Shape::Vec(shapes) => shapes.iter().for_each(|shape| look(shape, texts)),
                _ => {}
            }
        }
        let mut texts = Vec::new();
        output.shapes.iter().for_each(|clipped| look(&clipped.shape, &mut texts));
        texts
    }

    /// Draw the page until this is so.
    fn wait(&mut self, page: fn(&mut Ui, &mut PageCtx<'_>), until: fn(&State) -> bool) {
        for _ in 0..200 {
            self.frame(Vec::new(), page);
            if until(&self.state.steamvr) {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        panic!("SteamVR's files aren't read");
    }

    /// Every text on SteamVR's page, once its files are read.
    fn texts(&mut self) -> Vec<String> {
        self.wait(show, |state| state.bindings.is_read() && state.boundary.is_read());
        self.frame(Vec::new(), show).into_iter().map(|(text, _)| text).collect()
    }

    fn click_on(&mut self, page: fn(&mut Ui, &mut PageCtx<'_>), at: Pos2) {
        let button = |pressed| Event::PointerButton { pos: at, button: PointerButton::Primary, pressed, modifiers: Default::default() };
        self.frame(vec![Event::PointerMoved(at)], page);
        self.frame(vec![button(true)], page);
        self.frame(vec![button(false)], page);
    }

    /// Click the first thing with this text.
    fn click(&mut self, page: fn(&mut Ui, &mut PageCtx<'_>), text: &str) {
        let texts = self.frame(Vec::new(), page);
        let (_, at) = texts.iter().find(|(shown, _)| shown == text).unwrap_or_else(|| panic!("no {text:?} in {texts:#?}"));
        self.click_on(page, at.center());
    }

    /// Click the last one: a card's title can have the text of its button.
    fn click_last(&mut self, page: fn(&mut Ui, &mut PageCtx<'_>), text: &str) {
        let texts = self.frame(Vec::new(), page);
        let (_, at) = texts.iter().rfind(|(shown, _)| shown == text).unwrap_or_else(|| panic!("no {text:?} in {texts:#?}"));
        self.click_on(page, at.center());
    }

    /// The runtime takes what was changed and answers.
    fn answer(&mut self) {
        if let Some(room) = self.state.room.sent_room() {
            self.model.room = Some(room.clone());
        }
        self.model.config = self.state.config.current(&self.model);
    }

    fn chosen(&self, app: &str, controller: &str) -> Option<String> {
        let file = self.model.config.as_ref()?.applications.get(app)?.bindings.get(controller)?;
        Some(std::fs::read_to_string(file).unwrap())
    }
}

impl Drop for Bench {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.folder).ok();
    }
}

/// A play area that the user has in OpenVRX.
fn own_room() -> RoomSetup {
    RoomSetup { floor_height: Some(0.1), play_area_size: glam::Vec2::new(1.5, 1.25), ..RoomSetup::default() }
}

fn has(texts: &[String], part: &str) -> bool {
    texts.iter().any(|text| text.contains(part))
}

#[test]
fn the_play_area_of_the_headsets_tracking_is_offered_and_the_old_one_can_come_back() {
    let mut bench = Bench::new("boundary");
    let texts = bench.texts();
    // Tracking space 26 is 1a in the runtime's words.
    assert!(has(&texts, "belongs to your headset's tracking") && has(&texts, "another tracking space"));
    assert!(has(&texts, "It replaces your play area, 1.5 × 1.2 m") && !has(&texts, "wrong place"), "{texts:#?}");
    assert_eq!(bench.state.room.sent_room(), None, "nothing happens without a click");

    bench.click_last(show, "Import boundary");
    let new = bench.state.room.sent_room().unwrap().clone();
    assert_eq!((new.floor_height, new.chaperone.len(), new.play_area_yaw), (Some(-1.2), 6, 0.35));
    bench.answer();
    let texts = bench.texts();
    assert!(has(&texts, "This is your play area in OpenVRX now") && has(&texts, "The import is done"), "{texts:#?}");

    // Also after a restart of the app.
    bench.state.steamvr = State::in_folder(&bench.folder);
    assert!(has(&bench.texts(), "from before the last import"));
    bench.click(show, "Bring the old one back");
    assert_eq!(bench.state.room.sent_room(), Some(&own_room()));
    bench.answer();
    assert!(!has(&bench.texts(), "Bring the old one back"));
}

#[test]
fn a_play_area_of_another_tracking_space_comes_with_a_warning() {
    let mut bench = Bench::new("other-space");
    bench.model.room_status.space = Some("lighthouse:99".into());
    let texts = bench.texts();
    assert!(has(&texts, "None of them belongs to the tracking space") && !has(&texts, "Import it anyway"), "{texts:#?}");
    bench.state.steamvr.boundary.pick(2);
    let texts = bench.texts();
    assert!(has(&texts, "in the wrong place") && has(&texts, "Import it anyway"), "{texts:#?}");
    // While the runtime doesn't know where the headset is, that is said.
    bench.model.room_status.space = None;
    assert!(has(&bench.texts(), "OpenVRX can't tell yet"));
}

#[test]
fn an_imported_play_area_keeps_its_warning_and_survives_a_new_seated_position() {
    let mut bench = Bench::new("imported");
    bench.model.room_status.space = Some("lighthouse:99".into());
    bench.state.steamvr.boundary.pick(2);
    bench.texts();
    bench.click(show, "Import it anyway");
    assert_eq!(bench.state.room.sent_room().unwrap().measured_in, None, "the user wants it here");
    bench.answer();
    let texts = bench.texts();
    assert!(has(&texts, "This is your play area in OpenVRX now, but it was set up in another tracking space"), "{texts:#?}");

    // Where nobody knows yet, the runtime is told where it belongs.
    bench.model.room_status.space = None;
    bench.state.steamvr.boundary.pick(26);
    assert!(has(&bench.texts(), "and it belongs to another one, it isn't used"));
    bench.click_last(show, "Import boundary");
    assert_eq!(bench.state.room.sent_room().unwrap().measured_in, Some(26));
    bench.answer();
    assert!(has(&bench.texts(), "When your headset turns out to be in another tracking space"));

    // A new seated position makes no other room of it.
    bench.model.room_status.space = Some("lighthouse:1a".into());
    let seated_origin = Some(openvrx_room_setup::SeatedOrigin { position: glam::Vec3::Y, yaw: 0.5 });
    bench.model.room.as_mut().unwrap().seated_origin = seated_origin;
    let texts = bench.texts();
    assert!(texts.iter().any(|text| text == "This is your play area in OpenVRX now.") && !has(&texts, "It replaces"), "{texts:#?}");
}

#[test]
fn a_binding_that_is_missing_points_to_a_saved_one() {
    let mut bench = Bench::new("missing");
    let saved = bench.folder.join("documents/steamvr/input/steam.app.2_vive_tracker_waist.json");
    std::fs::write(saved, binding("steam.app.2", "vive_tracker_waist", "Mine", "")).unwrap();
    assert!(has(&bench.texts(), "Also saved in SteamVR (2)"));
    bench.click(show, "Can't be imported (2)");
    bench.now += 1.0;
    let texts = bench.texts();
    assert_eq!(texts.iter().filter(|text| text.contains("You also have a saved one, in the list above")).count(), 1, "{texts:#?}");
}

#[test]
fn without_a_runtime_a_play_area_can_be_seen_but_not_imported() {
    let mut bench = Bench::new("no-runtime");
    bench.model.conn = Conn::Down("it isn't there".into());
    let texts = bench.texts();
    assert!(has(&texts, "While the runtime runs") && !has(&texts, "None of them"), "nobody knows that: {texts:#?}");
    bench.state.steamvr.boundary.pick(26);
    let texts = bench.texts();
    assert!(has(&texts, "The runtime keeps your play area, so it has to run") && !has(&texts, "It replaces"), "{texts:#?}");
    bench.click(show, "Start runtime");
    assert!(bench.actions.iter().any(|action| matches!(action, AppAction::StartRuntime)));
}

#[test]
fn the_room_page_leads_to_the_import_and_back() {
    let page: fn(&mut Ui, &mut PageCtx<'_>) = |ui, ctx| room::show(ui, ctx, 700.0);
    let mut bench = Bench::new("room-page");
    // Also when there is no play area yet and the setup has begun.
    for room in [own_room(), RoomSetup::default()] {
        bench.model.room = Some(room.clone());
        bench.click(page, "Import from SteamVR");
        assert!(bench.state.room.importing && bench.state.room.wizard.is_none());
        bench.wait(page, |state| state.boundary.is_read());
        bench.click_last(page, "Import boundary");
        assert_eq!(bench.state.room.sent_room().unwrap().chaperone.len(), 6);
        bench.answer();
        bench.click(page, "Play area");
        assert!(!bench.state.room.importing);
        bench.frame(Vec::new(), page);
        assert!(bench.state.room.wizard.is_none(), "there is a play area now");
        assert!(!bench.actions.iter().any(|action| matches!(action, AppAction::Notify(_))), "no warning about a change that the user made");
    }
}

#[test]
fn bindings_are_copied_and_chosen_but_never_replace_the_users_by_themselves() {
    let mut bench = Bench::new("bindings");
    let mine = bench.folder.join("mine.json");
    std::fs::write(&mine, binding("steam.app.1", "knuckles", "My own", "")).unwrap();
    let mut config = RuntimeConfig::default();
    // SteamVR doesn't tell upper from lower case.
    crate::pages::apps::bindings::choose(&mut config, "Steam.App.1", "knuckles", Some(mine.clone()));
    bench.model.config = Some(config);

    let texts = bench.texts();
    assert!(has(&texts, "You chose another") && has(&texts, "another controller (Oculus Touch)"), "{texts:#?}");
    assert!(has(&texts, "Also saved in SteamVR (1)") && has(&texts, "Can't be imported (2)"));
    bench.click(show, "Import 2 bindings");
    bench.answer();
    assert_eq!(bench.chosen("Steam.App.1", "oculus_touch").as_deref(), Some(binding("steam.app.1", "oculus_touch", "Left-handed", "").as_str()));
    assert!(bench.chosen("steam.app.2", "knuckles").unwrap().contains("Grip to grab"));
    assert_eq!(bench.model.config.as_ref().unwrap().applications["Steam.App.1"].bindings["knuckles"], mine);
    let copied = &bench.model.config.as_ref().unwrap().applications["steam.app.2"].bindings["knuckles"];
    assert!(copied.starts_with(bench.folder.join("openvrx").join("bindings")), "not a file of Steam's");
    crate::pages::apps::bindings::read_binding(copied).unwrap();

    // Once more there is nothing left to do, and the user's own is replaced
    // when they say so.
    let texts = bench.texts();
    assert_eq!(texts.iter().filter(|text| *text == "Imported").count(), 2, "{texts:#?}");
    bench.click(show, "Sample game");
    assert!(has(&bench.texts(), "Replaces your choice"));
    bench.click(show, "Import 1 binding");
    bench.answer();
    assert!(bench.chosen("Steam.App.1", "knuckles").unwrap().contains("Mine"));
    assert!(mine.is_file(), "it can be chosen again");
}

#[test]
fn bindings_and_settings_come_along_without_a_runtime() {
    let mut bench = Bench::new("stopped");
    bench.model = Model::default();
    bench.model.conn = Conn::Down("it isn't there".into());
    bench.texts();
    bench.click(show, "Import 3 bindings");
    bench.click(show, "Import");
    let stored = openvrx_config::load(&bench.folder.join("openvrx").join("openvrx.toml")).unwrap();
    assert_eq!(stored.applications["steam.app.1"].bindings.len(), 2);
    assert_eq!((stored.compositor.motion_smoothing, stored.compositor.render_scale), (true, 1.25));
    assert!(has(&bench.texts(), "Took over"));
    // And those of single applications, without losing the bindings.
    bench.now += 10.0;
    bench.click_last(show, "Import");
    let stored = openvrx_config::load(&bench.folder.join("openvrx").join("openvrx.toml")).unwrap();
    let application = &stored.applications["steam.app.1"];
    assert_eq!((application.world_scale, application.bindings.len()), (Some(0.8), 2));
}

#[test]
fn without_steamvr_every_card_says_so() {
    let mut bench = Bench::new("nothing");
    std::fs::remove_dir_all(bench.folder.join("steam")).unwrap();
    std::fs::remove_dir_all(bench.folder.join("documents")).unwrap();
    let texts = bench.texts();
    assert_eq!(texts.iter().filter(|text| text.contains("There is no file")).count(), 2, "{texts:#?}");
    assert!(has(&texts, "SteamVR has no settings file on this PC"));
    // A file that is broken is another reason.
    let file = bench.folder.join("steam/config/chaperone_info.vrchap");
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(file, "{ broken").unwrap();
    bench.now += 10.0;
    assert!(has(&bench.texts(), "can't be understood"));
}
