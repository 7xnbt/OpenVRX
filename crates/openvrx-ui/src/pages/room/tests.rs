//! The page with a runtime that never answers: what is saved, and what the
//! user keeps when it isn't.

use std::sync::{Arc, Mutex};

use egui::{Rect, Shape};
use glam::Quat;
use openvrx_assets::{AssetLibrary, SteamVrInstall};
use openvrx_core::pose::{Pose, TrackingResult};
use openvrx_room_setup::STATIONARY_SIZE_M;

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
        model.devices = vec![
            test_device(0, DeviceClass::HeadMountedDisplay),
            test_device(LEFT, DeviceClass::Controller),
            test_device(RIGHT, DeviceClass::Controller),
        ];
        let renderer = Arc::new(Mutex::new(Renderer::new(library.clone())));
        let backend = Backend::start(egui::Context::default(), nowhere);
        let mut bench = Self { ctx, backend, library, renderer, prefs: Prefs::default(), state: PageState::default(), model, now: 10.0, told: Vec::new() };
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
    let mut room = RoomSetup { floor_height: Some(0.0), play_area_size: Vec2::new(3.0, 2.0), calibration_quality: CalibrationQuality::RoomScale, ..RoomSetup::default() };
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
        measure(page, Some(LEFT), Then::Nothing);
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
fn the_controller_in_the_hand_is_not_the_floor() {
    let mut bench = Bench::new(RoomSetup::default());
    bench.once(|page| measure(page, None, Then::Draw));
    // The left one is held, and the right one is laid down.
    for i in 0..80 {
        bench.put(LEFT, -0.3, 1.0 + (f64::from(i) * 0.8).sin() as f32 * 0.02);
        bench.put(RIGHT, 0.3, if i < 20 { 1.0 - i as f32 * 0.05 } else { 0.0 });
        bench.wait(0.04);
    }
    let floor = bench.state.room.trace.as_ref().expect("the line can be drawn").floor();
    assert!(floor.is_some_and(|floor| floor.abs() < 1e-3), "{floor:?}");
    assert_eq!((bench.sent(), &bench.state.room.draft), (None, &None), "half a room isn't saved");
    // Given up: it is asked for again.
    bench.once(trace::stop);
    let texts = bench.page(|ui, page| show(ui, page, 700.0));
    assert!(texts.iter().any(|t| t == "Set up your play area"), "{texts:?}");
}

#[test]
fn a_controller_on_a_desk_is_asked_about() {
    let mut bench = Bench::new(RoomSetup::default());
    bench.once(|page| measure(page, None, Then::StandingOnly));
    bench.wait(0.3);
    bench.put(RIGHT, 0.3, 0.75);
    bench.wait(2.6);
    let lying = bench.state.room.floor.as_ref().and_then(|cal| cal.unsure).expect("the user is asked");
    assert_eq!((lying.device, bench.sent()), (RIGHT, None));
    let texts = bench.page(|ui, page| show(ui, page, 700.0));
    assert!(texts.iter().any(|t| t.contains("Is it on the floor")) && texts.iter().any(|t| t == "Measure again"), "{texts:?}");
    bench.once(|page| {
        let mut room = page.model.room.clone().unwrap();
        use_floor(page, &mut room, lying);
    });
    let room = bench.sent().expect("the user knows better");
    assert_eq!((room.play_area_size, room.play_area_center.x), (Vec2::splat(STATIONARY_SIZE_M), 0.3));
}

#[test]
fn a_device_that_is_not_there_tells_so() {
    let mut bench = Bench::new(set_up());
    bench.model.devices[1].pose.result = TrackingResult::Lost;
    bench.once(|page| measure(page, Some(LEFT), Then::Nothing));
    bench.wait(26.0);
    assert!(bench.state.room.floor.is_none() && bench.sent().is_none());
    assert_eq!(bench.told, ["The floor wasn't measured"]);
}

#[test]
fn nobody_draws_over_a_line_from_the_headset() {
    let mut bench = Bench::new(RoomSetup::default());
    let texts = bench.page(|ui, page| show(ui, page, 700.0));
    assert!(texts.iter().any(|t| t == "Draw") && texts.iter().any(|t| t == "Measure with a controller"), "{texts:?}");
    bench.model.room_line = Some((vec![Vec2::ZERO, Vec2::X], false, std::time::Instant::now()));
    let texts = bench.page(|ui, page| show(ui, page, 700.0));
    assert!(texts.iter().any(|t| t.contains("being drawn in the headset")), "{texts:?}");
    assert!(!texts.iter().any(|t| t == "Draw" || t == "Measure with a controller"), "{texts:?}");
}
