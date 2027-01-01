//! The page with a runtime that never answers: what is saved, and what the
//! user keeps when it isn't.

use std::sync::{Arc, Mutex};

use egui::{Rect, Shape};
use glam::Quat;
use openvrx_assets::{AssetLibrary, SteamVrInstall};
use openvrx_core::pose::{Pose, TrackingResult};
use openvrx_room_setup::{CalibrationQuality, Method, SpaceKind, Stage};

use super::floor::{measure, use_floor, Purpose};
use super::*;
use crate::app::{AppAction, RuntimeView};
use crate::backend::{Backend, Conn};
use crate::model::{test_device, Model};
use crate::pages::PageState;
use crate::prefs::Prefs;
use crate::render::Renderer;

const LEFT: u32 = 1;
const RIGHT: u32 = 2;

struct Bench {
    ctx: egui::Context,
    backend: Backend,
    library: Arc<AssetLibrary>,
    renderer: Arc<Mutex<Renderer>>,
    prefs: Prefs,
    state: PageState,
    model: Model,
    now: f64,
    /// Titles of what the user was told.
    told: Vec<String>,
}

impl Bench {
    /// A headset at 1.6 m, and two controllers in somebody's hands.
    fn new(room: RoomSetup) -> Self {
        let ctx = egui::Context::default();
        openvrx_brand::theme::install_fonts(&ctx);
        let name = format!("openvrx-room-page-{}", std::process::id());
        #[cfg(windows)]
        let nowhere = openvrx_ipc::Endpoint::NamedPipe(format!(r"\\.\pipe\{name}"));
        #[cfg(not(windows))]
        let nowhere = openvrx_ipc::Endpoint::Unix(std::env::temp_dir().join(name));
        let library = Arc::new(AssetLibrary::new(SteamVrInstall::default()));
        let mut model = Model::default();
        (model.conn, model.room) = (Conn::Connected, Some(room));
        let mut headset = test_device(0, DeviceClass::HeadMountedDisplay);
        headset.descriptor.tracking_system = "lighthouse".into();
        model.devices = vec![headset, test_device(LEFT, DeviceClass::Controller), test_device(RIGHT, DeviceClass::Controller)];
        let renderer = Arc::new(Mutex::new(Renderer::new(library.clone())));
        let backend = Backend::start(egui::Context::default(), nowhere);
        let mut bench =
            Self { ctx, backend, library, renderer, prefs: Prefs::default(), state: PageState::default(), model, now: 10.0, told: Vec::new() };
        bench.put(0, 0.0, 1.6);
        bench.put(LEFT, -0.3, 1.0);
        bench.put(RIGHT, 0.3, 1.0);
        // The user has been on the page for a moment.
        bench.state.room.seen = bench.now;
        bench
    }

    fn put(&mut self, device: u32, x: f32, y: f32) {
        let pose = Pose { position: Vec3::new(x, y, 0.0), orientation: Quat::IDENTITY, ..Pose::identity_valid() };
        self.model.devices.iter_mut().find(|d| d.descriptor.id.0 == device).unwrap().pose = pose;
    }

    /// Pull a controller's trigger, or let it go.
    fn pull(&mut self, device: u32, trigger: f32) {
        let found = self.model.devices.iter_mut().find(|d| d.descriptor.id.0 == device);
        found.unwrap().input.axes.insert("trigger".into(), trigger);
    }

    /// Use the setup that goes on.
    fn wizard(&mut self) -> &mut Wizard {
        self.state.room.wizard.as_mut().expect("it goes on")
    }

    /// Go to the next page, as its button does.
    fn next(&mut self) {
        self.once(|page| {
            let seen = seen(page);
            let wizard = page.state.room.wizard.as_mut().unwrap();
            assert!(wizard.next(&seen), "{:?}", wizard.obstacle(&seen));
        });
        self.wait(0.05);
    }

    fn texts(&mut self) -> Vec<String> {
        self.page(|ui, page| show(ui, page, 700.0))
    }

    /// Something happens on the page.  Returns everything it wrote.
    fn page(&mut self, part: impl Fn(&mut Ui, &mut PageCtx<'_>)) -> Vec<String> {
        let mut actions = Vec::new();
        let screen_rect = Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(1100.0, 1600.0)));
        let input = egui::RawInput { screen_rect, time: Some(self.now), ..Default::default() };
        let output = self.ctx.run(input, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let mut page = PageCtx {
                    model: &self.model,
                    backend: &self.backend,
                    prefs: &mut self.prefs,
                    state: &mut self.state,
                    now: self.now,
                    view: RuntimeView::Running,
                    actions: &mut actions,
                    daemon_exe: None,
                    library: &self.library,
                    renderer: &self.renderer,
                    skin_error: None,
                    font_problem: None,
                };
                part(ui, &mut page);
            });
        });
        self.told.extend(actions.into_iter().filter_map(|action| match action {
            AppAction::Notify(notice) => Some(notice.title),
            _ => None,
        }));
        let mut texts = Vec::new();
        output.shapes.iter().for_each(|clipped| write_down(&clipped.shape, &mut texts));
        texts
    }

    /// Do something once.
    fn once(&mut self, part: impl Fn(&mut PageCtx<'_>)) {
        let done = std::cell::Cell::new(false);
        self.page(|_, page| {
            if !done.replace(true) {
                part(page);
            }
        });
    }

    /// Show the page for some time.
    fn wait(&mut self, seconds: f64) {
        let end = self.now + seconds;
        while self.now < end {
            self.now += 0.05;
            self.page(|ui, page| show(ui, page, 700.0));
        }
    }

    fn sent(&self) -> Option<&RoomSetup> {
        self.state.room.sent_room.as_ref()
    }
}

fn write_down(shape: &Shape, texts: &mut Vec<String>) {
    match shape {
        Shape::Text(text) => texts.push(text.galley.text().to_owned()),
        Shape::Vec(shapes) => shapes.iter().for_each(|shape| write_down(shape, texts)),
        _ => {}
    }
}

fn set_up() -> RoomSetup {
    let mut room = RoomSetup {
        floor_height: Some(0.0),
        play_area_size: Vec2::new(3.0, 2.0),
        calibration_quality: CalibrationQuality::RoomScale,
        ..RoomSetup::default()
    };
    room.chaperone = room.play_area_corners().to_vec();
    room
}

#[test]
fn a_room_that_cannot_be_saved_is_kept() {
    for before in [RoomSetup::default(), set_up()] {
        let mut bench = Bench::new(before.clone());
        let mut new = set_up();
        new.play_area_size = Vec2::new(2.5, 1.5);
        bench.once(|page| save_now(page, &new));
        // Nobody answers for a long time.
        bench.wait(ANSWER + 2.0);
        assert_eq!(bench.state.room.draft.as_ref(), Some(&new), "it can be saved again");
        assert!(!bench.told.iter().any(|t| t == "The room has changed"), "nobody has changed it: {:?}", bench.told);
        bench.state.room.wizard = None;
        let header = bench.page(header);
        assert!(header.iter().any(|t| t == "Save room setup") && header.iter().any(|t| t == "Discard"), "{header:?}");
        // Then it worked.
        bench.model.room = Some(new.clone());
        bench.wait(0.1);
        assert_eq!(bench.state.room.draft, None);
        // Changed by somebody else while there are unsaved changes.
        bench.wait(ANSWER);
        bench.once(|page| keep_draft(page, &before));
        bench.model.room = Some(RoomSetup { play_area_yaw: 1.0, ..new.clone() });
        bench.wait(0.1);
        assert_eq!(bench.state.room.draft, None);
        assert!(bench.told.iter().any(|t| t == "The room has changed"));
    }
}

#[test]
fn measuring_the_floor_does_not_save_other_changes() {
    let saved = set_up();
    let mut bench = Bench::new(saved.clone());
    let draft = RoomSetup { play_area_yaw: 0.3, ..saved.clone() };
    bench.once(|page| {
        keep_draft(page, &draft);
        measure(page, Some(LEFT), Purpose::Room);
    });
    bench.wait(0.5);
    bench.put(LEFT, -0.3, -0.05);
    bench.wait(2.6);
    let floor = bench.sent().and_then(|room| room.floor_height).expect("it was sent");
    assert!((floor + 0.05).abs() < 1e-3);
    assert_eq!(bench.sent().unwrap(), &RoomSetup { floor_height: Some(floor), ..saved }, "and nothing else");
    bench.model.room = bench.sent().cloned();
    bench.wait(ANSWER + 1.0);
    assert_eq!(bench.state.room.draft, Some(RoomSetup { floor_height: Some(floor), ..draft }), "the rest is still unsaved");
    assert_eq!(bench.told, ["The floor is measured"]);
}

#[test]
fn a_device_that_is_not_there_tells_so() {
    let mut bench = Bench::new(set_up());
    bench.model.devices[1].pose.result = TrackingResult::Lost;
    bench.once(|page| measure(page, Some(LEFT), Purpose::Room));
    bench.wait(26.0);
    assert!(bench.state.room.floor.is_none() && bench.sent().is_none());
    assert_eq!(bench.told, ["The floor wasn't measured"]);
}

#[test]
fn a_tracker_on_a_foot_does_not_stand_in_for_a_hidden_controller() {
    const FOOT: u32 = 3;
    let mut bench = Bench::new(RoomSetup::default());
    bench.model.devices.push(test_device(FOOT, DeviceClass::GenericTracker));
    bench.put(FOOT, 0.1, 0.1);
    bench.wait(0.1);
    bench.next();
    bench.wizard().choose(SpaceKind::RoomScale);
    bench.next();
    bench.wait(0.5);
    // Both are hidden, and their places only guessed.
    for device in [LEFT, RIGHT] {
        let found = bench.model.devices.iter_mut().find(|d| d.descriptor.id.0 == device).unwrap();
        found.pose.result = TrackingResult::Limited;
    }
    bench.wait(8.0);
    assert!(bench.wizard().floor().is_none() && bench.state.room.floor.as_ref().is_some_and(|cal| cal.unsure.is_none()));
    // One is seen again, on the floor.
    bench.put(RIGHT, 0.3, 0.0);
    bench.wait(2.6);
    assert!(bench.wizard().floor().is_some_and(|floor| floor.abs() < 1e-3));
}

#[test]
fn a_headset_whose_place_is_guessed_is_not_laid_on_the_floor() {
    let mut bench = Bench::new(RoomSetup::default());
    bench.put(0, 0.0, 0.05);
    let heights = std::cell::RefCell::new(Vec::new());
    for result in [TrackingResult::Valid, TrackingResult::Limited, TrackingResult::Lost] {
        bench.model.devices[0].pose.result = result;
        bench.once(|page| heights.borrow_mut().push(super::floor::below_headset(page)));
    }
    assert!(matches!(heights.borrow()[..], [Some(floor), None, None] if floor.abs() < 0.05), "{heights:?}");
}

#[test]
fn a_stationary_play_area_is_set_up_step_by_step() {
    let mut bench = Bench::new(RoomSetup::default());
    bench.wait(0.1);
    let texts = bench.texts();
    for text in ["Set up your play area", "Step 1 of 5", "Connected and tracked", "2 are ready", "Next"] {
        assert!(texts.iter().any(|t| t == text), "{text}: {texts:?}");
    }
    bench.next();
    let texts = bench.texts();
    assert!(texts.iter().any(|t| t == "Room scale") && texts.iter().any(|t| t == "Pick one of the two."), "{texts:?}");
    bench.wizard().choose(SpaceKind::Stationary);
    bench.next();
    // It measures by itself: the left one is held, the right one laid down.
    for i in 0..80 {
        bench.put(LEFT, -0.3, 1.0 + (f64::from(i) * 0.8).sin() as f32 * 0.02);
        bench.put(RIGHT, 0.3, if i < 20 { 1.0 - i as f32 * 0.05 } else { 0.0 });
        bench.wait(0.04);
    }
    assert!(bench.wizard().floor().is_some_and(|floor| floor.abs() < 1e-3));
    assert_eq!((bench.sent(), &bench.state.room.draft), (None, &None), "half a room isn't saved");
    bench.next();
    bench.put(0, 0.7, 1.6);
    bench.wait(0.1);
    assert!(bench.state.room.trace.is_shown(), "the circle is seen in the headset");
    bench.next();
    assert_eq!(bench.wizard().stage(), Stage::Check);
    bench.once(|page| {
        let saved = page.model.room.clone().unwrap();
        let room = page.state.room.wizard.as_mut().and_then(|wizard| wizard.finish(&saved)).unwrap();
        save_now(page, &room);
    });
    assert!(bench.texts().iter().any(|t| t == "Saving…"));
    let room = bench.sent().cloned().unwrap();
    assert!(room.stationary_radius().is_some() && (room.play_area_center.x - 0.7).abs() < 1e-5);
    bench.model.room = Some(room);
    bench.wait(0.1);
    let texts = bench.texts();
    assert!(texts.iter().any(|t| t == "Your play area is ready") && texts.iter().any(|t| t.starts_with("Stationary")), "{texts:?}");
    assert!(!bench.state.room.trace.is_shown() && bench.told.is_empty(), "the page says it");
}

#[test]
fn a_controller_on_a_desk_is_asked_about() {
    let mut bench = Bench::new(RoomSetup::default());
    bench.wait(0.1);
    bench.next();
    bench.wizard().choose(SpaceKind::RoomScale);
    bench.next();
    bench.wait(0.3);
    bench.put(RIGHT, 0.3, 0.75);
    bench.wait(2.6);
    let lying = bench.state.room.floor.as_ref().and_then(|cal| cal.unsure).expect("the user is asked");
    assert_eq!((lying.device, bench.wizard().floor()), (RIGHT, None));
    let texts = bench.texts();
    assert!(texts.iter().any(|t| t.contains("Is it on the floor")) && texts.iter().any(|t| t == "No, measure again"), "{texts:?}");
    bench.once(|page| {
        let mut room = page.model.room.clone().unwrap();
        use_floor(page, &mut room, lying);
    });
    assert!(bench.wizard().floor().is_some_and(|floor| (floor - 0.75).abs() < 1e-3), "the user knows better");
}

#[test]
fn corners_are_marked_with_a_controller_and_leaving_the_page_keeps_them() {
    let mut bench = Bench::new(set_up());
    bench.once(|page| steps::start(page, true));
    bench.wizard().use_method(Method::Corners);
    bench.wait(0.1);
    bench.put(LEFT, -1.0, 0.1);
    bench.pull(LEFT, 1.0);
    bench.wait(0.2);
    bench.pull(LEFT, 0.0);
    bench.wait(0.1);
    assert_eq!(bench.wizard().marks(), [Vec2::new(-1.0, 0.0)]);
    // Somewhere else for a minute, and the headset is off meanwhile.
    bench.now += 60.0;
    bench.model.devices[0].pose.result = TrackingResult::Lost;
    bench.wait(0.1);
    assert_eq!(bench.wizard().marks().len(), 1);
    assert!(bench.texts().iter().any(|t| t == "Now the front right corner."));
    assert_eq!(bench.sent(), None);
}

#[test]
fn a_setup_for_another_room_ends() {
    let mut bench = Bench::new(set_up());
    bench.once(|page| steps::start(page, true));
    bench.wait(0.1);
    bench.model.room = Some(RoomSetup { floor_height: Some(0.4), ..set_up() });
    bench.wait(0.1);
    assert!(bench.state.room.wizard.is_none());
    assert_eq!(bench.told, ["The room has changed"]);
}

#[test]
fn nobody_sets_up_over_somebody_in_the_headset() {
    let mut bench = Bench::new(RoomSetup::default());
    bench.model.room_status.set_up_by = Some(SetupPlace::Headset);
    bench.wait(0.1);
    let has = |texts: &[String], text: &str| texts.iter().any(|t| t.contains(text));
    let texts = bench.texts();
    assert!(has(&texts, "being set up in the headset") && has(&texts, "Set it up here instead") && !has(&texts, "Next"), "{texts:?}");
    assert!(bench.state.room.wizard.is_none(), "it doesn't begin by itself");
    // The user would rather go on here.
    bench.once(steps::take_over);
    let texts = bench.texts();
    assert!(has(&texts, "Step 1 of 5") && !has(&texts, "in the headset instead"), "{texts:?}");
    // The runtime has heard it, and later the headset takes it back.
    bench.model.room_status.set_up_by = Some(SetupPlace::Pc);
    bench.wait(4.0);
    bench.next();
    bench.wizard().choose(SpaceKind::RoomScale);
    bench.model.room_status.set_up_by = Some(SetupPlace::Headset);
    bench.wait(0.1);
    assert!(has(&bench.texts(), "being set up in the headset"));
    // They give up there: it goes on here, where it was.
    bench.model.room_status.set_up_by = None;
    bench.wait(0.1);
    assert!(has(&bench.texts(), "Step 2 of 5") && bench.wizard().kind() == Some(SpaceKind::RoomScale));
    // With a play area, the overview says it too.
    let mut bench = Bench::new(set_up());
    bench.model.room_status.set_up_by = Some(SetupPlace::Headset);
    bench.wait(0.1);
    let texts = bench.texts();
    assert!(has(&texts, "being set up in the headset") && !has(&texts, "Set up again"), "{texts:?}");
}

#[test]
fn a_line_of_its_own_doesnt_hide_the_page() {
    let mut bench = Bench::new(set_up());
    bench.once(|page| steps::start(page, true));
    bench.wizard().choose(SpaceKind::Stationary);
    bench.wait(0.2);
    assert!(bench.state.room.trace.is_shown());
    // The runtime says so to everybody, and says it a little late.
    bench.model.room_status.set_up_by = Some(SetupPlace::Pc);
    bench.wizard().choose(SpaceKind::RoomScale);
    bench.wait(0.1);
    assert!(!bench.state.room.trace.is_shown());
    let texts = bench.texts();
    assert!(texts.iter().any(|t| t == "Next") && !texts.iter().any(|t| t.contains("being set up")), "{texts:?}");
}

/// On the page of the area, with a circle around the user at 0.7 m.
fn at_the_spot() -> Bench {
    let mut bench = Bench::new(set_up());
    bench.once(|page| steps::start(page, true));
    bench.wizard().choose(SpaceKind::Stationary);
    bench.put(0, 0.7, 1.6);
    bench.wait(0.2);
    bench
}

#[test]
fn a_trigger_leaves_the_circle_where_the_user_stood() {
    let mut bench = at_the_spot();
    bench.pull(LEFT, 1.0);
    bench.wait(0.1);
    bench.pull(LEFT, 0.0);
    // They walk to the PC and press Next.
    bench.put(0, 3.0, 1.6);
    bench.wait(0.2);
    let texts = bench.texts();
    assert!(texts.iter().any(|t| t.starts_with("Fixed here")) && texts.iter().any(|t| t == "Follow the headset again"), "{texts:?}");
    bench.next();
    assert_eq!(bench.wizard().preview().play_area_center.x, 0.7);
}

#[test]
fn without_a_controller_a_countdown_fixes_the_circle() {
    let mut bench = at_the_spot();
    bench.model.devices.truncate(1);
    let texts = bench.texts();
    assert!(texts.iter().any(|t| t == "Fix in 5 seconds") && texts.iter().any(|t| t.contains("If you have to walk there")), "{texts:?}");
    let start = |bench: &mut Bench| bench.once(|page| page.state.room.countdown = Some((Stage::Area, Countdown::new(5.0, page.now))));
    start(&mut bench);
    bench.put(0, 1.2, 1.6);
    bench.wait(4.0);
    assert!(!bench.wizard().is_fixed() && bench.texts().iter().any(|t| t == "1" || t == "2"));
    bench.wait(1.5);
    assert!(bench.wizard().is_fixed() && bench.told.is_empty());
    bench.put(0, 3.0, 1.6);
    bench.wait(0.2);
    assert_eq!(bench.wizard().preview().play_area_center.x, 1.2);
    // Not tracked when the time is over: the user hears about it.
    bench.wizard().free();
    start(&mut bench);
    bench.model.devices[0].pose.result = TrackingResult::Lost;
    bench.wait(5.5);
    assert!(!bench.wizard().is_fixed());
    assert_eq!(bench.told, ["Nothing was fixed"]);
    // The user has left the page meanwhile: nothing is fixed behind them.
    bench.model.devices[0].pose.result = TrackingResult::Valid;
    start(&mut bench);
    bench.now += 20.0;
    bench.wait(0.2);
    assert!(!bench.wizard().is_fixed() && bench.state.room.countdown.is_none());
}

#[test]
fn a_countdown_ends_with_its_page() {
    let mut bench = at_the_spot();
    let start = |bench: &mut Bench, page: Stage| bench.once(|ctx| ctx.state.room.countdown = Some((page, Countdown::new(5.0, ctx.now))));
    start(&mut bench, Stage::Area);
    bench.wait(0.2);
    bench.next();
    let front = bench.wizard().preview().play_area_yaw;
    // The headset looks somewhere else when the time would be over.
    bench.model.devices[0].pose.orientation = Quat::from_rotation_y(1.0);
    bench.wait(6.0);
    assert_eq!(bench.wizard().preview().play_area_yaw, front, "nobody has asked for another front");
    assert!(bench.told.is_empty(), "{:?}", bench.told);
    // Started on this page it turns the front.
    start(&mut bench, Stage::Check);
    bench.wait(6.0);
    assert!((bench.wizard().preview().play_area_yaw - 1.0).abs() < 1e-4);
    // And going back ends that one.
    start(&mut bench, Stage::Check);
    bench.wizard().back();
    bench.wizard().free();
    bench.wait(6.0);
    assert!(!bench.wizard().is_fixed() && bench.state.room.countdown.is_none());
}

#[test]
fn a_setup_ends_when_somebody_in_the_headset_has_finished_theirs() {
    // On the floor that was there, with another circle.
    let mut theirs = set_up();
    theirs.make_stationary(Vec3::new(0.4, 0.0, 0.0), 0.0, 1.2, 0.0, CalibrationQuality::RoomScale);
    for page_is_shown in [true, false] {
        let mut bench = at_the_spot();
        // Recentering, or a tool that drags the room, ends nothing.
        bench.model.room = Some(RoomSetup { play_area_yaw: 0.2, ..set_up() });
        bench.wait(0.2);
        assert!(bench.state.room.wizard.is_some());
        if page_is_shown {
            bench.model.room_status.set_up_by = Some(SetupPlace::Headset);
            bench.wait(1.0);
            assert!(bench.state.room.wizard.is_some(), "they may give up");
        } else {
            // The user looks at another page for a while.
            bench.now += 30.0;
        }
        (bench.model.room, bench.model.room_status.set_up_by) = (Some(theirs.clone()), None);
        bench.wait(0.2);
        assert!(bench.state.room.wizard.is_none() && !bench.state.room.trace.is_shown());
        let texts = bench.texts();
        assert!(texts.iter().any(|t| t == "Set up again") && texts.iter().any(|t| t.starts_with("Stationary")), "{texts:?}");
        assert_eq!(bench.told, ["The room has changed"]);
    }
}

#[test]
fn a_setup_that_got_its_turn_back_survives_a_dragged_room() {
    for page_is_shown in [true, false] {
        let mut bench = at_the_spot();
        if page_is_shown {
            bench.model.room_status.set_up_by = Some(SetupPlace::Headset);
            bench.wait(1.0);
        } else {
            bench.now += 30.0;
        }
        // Nobody has saved anything, and it goes on here.
        bench.model.room_status.set_up_by = None;
        bench.wait(0.2);
        bench.model.room_status.set_up_by = Some(SetupPlace::Pc);
        bench.wait(0.2);
        bench.model.room = Some(RoomSetup { play_area_center: Vec3::X, ..set_up() });
        bench.wait(0.2);
        assert!(bench.state.room.wizard.is_some() && bench.told.is_empty(), "{:?}", bench.told);
    }
}

#[test]
fn a_click_in_the_dashboard_fixes_nothing_here() {
    let mut bench = at_the_spot();
    bench.model.live.dashboard = true;
    bench.wait(0.1);
    bench.pull(LEFT, 1.0);
    bench.wait(0.1);
    assert!(!bench.wizard().is_fixed());
    assert!(bench.texts().iter().any(|t| t.contains("dashboard is open in the headset")), "the page says why");
}

#[test]
fn the_last_page_tells_what_the_boundary_does() {
    use openvrx_config::{BoundaryConfig, BoundaryStyle, RuntimeConfig};

    let nobody = BoundaryConfig { headset: false, controllers: false, ..BoundaryConfig::default() };
    let line = BoundaryConfig { style: BoundaryStyle::Floor, floor_outline: true, ..nobody.clone() };
    let not_read = None;
    for (boundary, says) in [
        (Some(BoundaryConfig::default()), Some("The boundary appears")),
        (Some(BoundaryConfig { enabled: false, ..BoundaryConfig::default() }), Some("The boundary is switched off")),
        (Some(BoundaryConfig { floor_outline: false, ..nobody }), Some("The boundary is switched on. Nothing makes it appear")),
        (Some(line), None),
        (not_read, None),
    ] {
        let off = boundary.as_ref().is_some_and(|boundary| !boundary.enabled);
        let mut bench = at_the_spot();
        bench.model.config = boundary.map(|boundary| RuntimeConfig { boundary, ..RuntimeConfig::default() });
        bench.next();
        bench.once(|page| {
            let saved = page.model.room.clone().unwrap();
            page.state.room.wizard.as_mut().and_then(|wizard| wizard.finish(&saved)).unwrap();
        });
        let texts = bench.texts();
        let said: Vec<&String> = texts.iter().filter(|t| t.starts_with("The boundary")).collect();
        assert!(said.len() == usize::from(says.is_some()) && said.iter().all(|t| t.starts_with(says.unwrap())), "{says:?}: {texts:?}");
        assert_eq!(texts.iter().any(|t| t == "Switch the boundary on"), off, "{texts:?}");
    }
}

#[test]
fn by_hand_nothing_can_be_sized_before_there_is_a_floor() {
    let mut bench = Bench::new(RoomSetup::default());
    (bench.state.room.adjust, bench.state.room.wizard) = (true, None);
    bench.wait(0.1);
    let texts = bench.texts();
    assert!(texts.iter().any(|t| t.starts_with("Measure the floor first")), "{texts:?}");
    assert!(!texts.iter().any(|t| t.contains("Only the height")), "a circle is made as well: {texts:?}");
    for text in ["Width", "Depth", "Turned", "Height", "Used for"] {
        assert!(!texts.iter().any(|t| t == text), "{text}: {texts:?}");
    }
    assert!(!texts.iter().any(|t| t.contains("keeps its size")), "there is none: {texts:?}");
    assert!(bench.state.room.draft.is_none(), "so there is nothing to save");
}

#[test]
fn a_room_that_is_there_is_shown_with_what_can_be_done() {
    let mut bench = Bench::new(set_up());
    let texts = bench.texts();
    for text in ["Your play area", "Room scale · 3.0 × 2.0 m (10 × 7 ft)", "Set up again", "Only the boundary", "Adjust"] {
        assert!(texts.iter().any(|t| t == text), "{text}: {texts:?}");
    }
    assert!(!texts.iter().any(|t| t == "Quick calibrate"));
    bench.state.room.adjust = true;
    let texts = bench.texts();
    for text in ["Measure", "Quick calibrate", "Center on headset", "Front where headset looks", "Fit into boundary", "Width", "Used for"] {
        assert!(texts.iter().any(|t| t == text), "{text}: {texts:?}");
    }
}

#[test]
fn headsets_with_a_floor_of_their_own_are_told_that_nothing_is_needed() {
    let mut bench = Bench::new(RoomSetup::default());
    bench.model.devices[0].descriptor.tracking_system = "vrlink".into();
    assert!(bench.texts().iter().any(|t| t.contains("You don't have to")));
    bench.state.room.adjust = true;
    bench.state.room.wizard = None;
    let texts = bench.texts();
    assert!(texts.iter().any(|t| t.contains("nothing has to be set up")), "{texts:?}");
}
