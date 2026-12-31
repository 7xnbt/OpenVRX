use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use egui::{Event, Modifiers, PointerButton, RawInput, Shape, ViewportId};
use openvrx_assets::{AssetLibrary, SteamVrInstall};
use openvrx_core::camera::Bend;
use openvrx_core::time::shared_now_ns;
use openvrx_ipc::protocol::CameraLens;
use openvrx_ipc::shared::{MirrorBlock, SharedBlock};

use super::*;
use crate::backend::{Backend, Conn};
use crate::model::Model;
use crate::pages::PageState;
use crate::prefs::Prefs;
use crate::render::Renderer;

/// A lens like those of the Index.
fn lens(center: [f32; 2]) -> Lens {
    Lens::from_pixels([415.0; 2], center, [960; 2], Bend::Fisheye([0.19, 0.03, -0.2, 0.08])).unwrap()
}

fn stereo() -> CameraStatus {
    let part = |part, center| CameraPart { part, lens: Some(CameraLens::from(lens(center))) };
    let views = vec![part([0.0, 0.0, 0.5, 1.0], [474.0, 486.0]), part([0.5, 0.0, 1.0, 1.0], [483.0, 477.0])];
    CameraStatus { present: true, allowed: true, streaming: true, cameras: 2, knows_view: true, views, ..CameraStatus::default() }
}

/// The window, and shared memory of its own for the camera's pictures.
struct Bench {
    ctx: egui::Context,
    window: CameraWindow,
    backend: Backend,
    library: Arc<AssetLibrary>,
    renderer: Arc<Mutex<Renderer>>,
    prefs: Prefs,
    state: PageState,
    model: Model,
    view: RuntimeView,
    name: String,
    block: SharedBlock<MirrorBlock>,
    /// The camera sends pictures.
    live: bool,
    now: f64,
    saved: usize,
    words: Vec<(String, Rect)>,
    pictures: usize,
    /// How soon it wants to be drawn again.
    again: Duration,
}

const SIZE: Vec2 = vec2(960.0, 480.0);

impl Bench {
    fn new(test: &str, status: Option<Result<CameraStatus, String>>) -> Self {
        let ctx = egui::Context::default();
        openvrx_brand::theme::install_look(&ctx, &Prefs::default().appearance());
        let own = format!("{test}.{}", std::process::id());
        #[cfg(windows)]
        let nowhere = openvrx_ipc::Endpoint::NamedPipe(format!(r"\\.\pipe\openvrx-{own}"));
        #[cfg(not(windows))]
        let nowhere = openvrx_ipc::Endpoint::Unix(std::env::temp_dir().join(&own));
        let library = Arc::new(AssetLibrary::new(SteamVrInstall::default()));
        let mut model = Model::default();
        (model.conn, model.config) = (Conn::Connected, Some(Default::default()));
        model.live.camera = status;
        let name = format!("Local\\OpenVRX.Test.{own}");
        let block = SharedBlock::<MirrorBlock>::create(&name).unwrap();
        block.publish();
        Bench {
            ctx,
            window: CameraWindow::default(),
            backend: Backend::start(egui::Context::default(), nowhere),
            renderer: Arc::new(Mutex::new(Renderer::new(Arc::clone(&library)))),
            library,
            prefs: Prefs::default(),
            state: PageState::default(),
            model,
            view: RuntimeView::Running,
            name,
            block,
            live: false,
            now: 10.0,
            saved: 0,
            words: Vec::new(),
            pictures: 0,
            again: Duration::ZERO,
        }
    }

    fn frame(&mut self, events: Vec<Event>) {
        self.now += 0.05;
        if self.live {
            assert!(MirrorBlock::publish(&self.block, 8, 4, shared_now_ns(), |pixels| pixels.fill(90)));
        }
        let screen_rect = Some(Rect::from_min_size(Pos2::ZERO, SIZE));
        let input = RawInput { screen_rect, time: Some(self.now), focused: true, events, ..Default::default() };
        let mut actions = Vec::new();
        let output = self.ctx.run(input, |ctx| {
            egui::CentralPanel::default().frame(egui::Frame::NONE).show(ctx, |ui| {
                let mut page = PageCtx {
                    model: &self.model,
                    backend: &self.backend,
                    prefs: &mut self.prefs,
                    state: &mut self.state,
                    now: self.now,
                    view: self.view,
                    actions: &mut actions,
                    daemon_exe: None,
                    library: &self.library,
                    renderer: &self.renderer,
                    skin_error: None,
                    font_problem: None,
                };
                self.window.show_from(&self.name, ui, &mut page);
            });
        });
        self.saved += actions.iter().filter(|action| matches!(action, AppAction::SavePrefs)).count();
        (self.words, self.pictures) = (Vec::new(), 0);
        self.again = output.viewport_output[&ViewportId::ROOT].repaint_delay;
        let mut black = false;
        for shape in &output.shapes {
            match &shape.shape {
                Shape::Text(text) => self.words.push((text.galley.text().to_owned(), text.visual_bounding_rect())),
                Shape::Mesh(_) => self.pictures += 1,
                Shape::Rect(rect) => black |= rect.rect.size() == SIZE && rect.fill == Color32::BLACK,
                _ => {}
            }
        }
        assert!(black, "it is black all over behind everything else");
    }

    fn wait(&mut self, seconds: f64) {
        for _ in 0..(seconds / 0.05) as usize {
            self.frame(Vec::new());
        }
    }

    fn point(&mut self, at: Pos2) {
        self.frame(vec![Event::PointerMoved(at)]);
        self.wait(0.3);
    }

    fn click(&mut self, text: &str) {
        let at = self.words.iter().find(|(word, _)| word == text).unwrap_or_else(|| panic!("no {text} in {:?}", self.words)).1.center();
        self.frame(vec![Event::PointerMoved(at)]);
        for pressed in [true, false] {
            self.frame(vec![Event::PointerButton { pos: at, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE }]);
        }
    }

    fn said(&self) -> Vec<&str> {
        self.words.iter().map(|(word, _)| word.as_str()).collect()
    }
}

#[test]
fn without_a_picture_the_window_is_black_and_says_only_what_the_user_can_do() {
    let none = CameraStatus { problem: Some("its driver offers none".into()), ..CameraStatus::default() };
    let status = |change: fn(&mut CameraStatus)| {
        let mut status = CameraStatus { streaming: false, ..stereo() };
        change(&mut status);
        Some(Ok(status))
    };
    let busy = "Another program may be using it.";
    for (test, view, camera, said) in [
        ("stopped", RuntimeView::Stopped, status(|_| {}), &[][..]),
        ("starting", RuntimeView::Starting, None, &[]),
        ("asking", RuntimeView::Running, None, &[]),
        ("unknown", RuntimeView::Running, Some(Err("it can't tell".into())), &[]),
        ("none", RuntimeView::Running, Some(Ok(none)), &[]),
        ("waiting", RuntimeView::Running, status(|_| {}), &[]),
        ("busy", RuntimeView::Running, status(|status| status.problem = Some("another program may be using it".into())), &[busy]),
        ("off", RuntimeView::Running, status(|status| status.allowed = false), &["The camera is switched off.", "Allow the camera"]),
    ] {
        let mut bench = Bench::new(test, camera);
        bench.view = view;
        bench.point(pos2(400.0, 100.0));
        bench.wait(9.0);
        assert_eq!((bench.said(), bench.pictures), (said.to_vec(), 0), "{test}");
    }
    let lost = help(&stereo(), 9.0, false).expect("the runtime can be started again");
    assert!(lost.text.contains("Restarting the runtime") && !lost.allows);
    assert_eq!(help(&stereo(), 1.0, false), None, "not at once");
}

#[test]
fn a_camera_that_is_switched_off_can_be_allowed_right_here() {
    let mut bench = Bench::new("allow", Some(Ok(CameraStatus { allowed: false, ..stereo() })));
    bench.model.config.as_mut().unwrap().camera.enabled = false;
    bench.wait(0.2);
    bench.click("Allow the camera");
    assert!(bench.state.config.current(&bench.model).is_some_and(|config| config.camera.enabled));
}

#[test]
fn the_choice_between_two_cameras_comes_and_goes_with_the_mouse() {
    let mut bench = Bench::new("two", Some(Ok(stereo())));
    bench.live = true;
    bench.wait(1.0);
    assert_eq!((bench.said(), bench.pictures), (Vec::new(), 2), "nothing but the picture");
    bench.point(pos2(100.0, 400.0));
    assert_eq!(bench.said(), ["Left", "Right", "Both"]);
    bench.wait(2.5);
    assert_eq!(bench.said(), [""; 0], "the mouse rests");
    bench.point(pos2(110.0, 400.0));
    bench.click("Left");
    assert_eq!((bench.prefs.camera_window.eyes, bench.saved), (CameraEyes::Left, 1));
    bench.wait(5.0);
    assert_eq!((bench.said().len(), bench.pictures), (3, 1), "it stays under the mouse");
    bench.frame(vec![Event::PointerGone]);
    bench.wait(0.5);
    assert_eq!(bench.said(), [""; 0], "the mouse has left");
}

fn mono() -> CameraStatus {
    CameraStatus { cameras: 1, views: vec![CameraPart { part: [0.0, 0.0, 1.0, 1.0], lens: None }], ..stereo() }
}

#[test]
fn one_camera_leaves_nothing_to_choose() {
    let mut bench = Bench::new("one", Some(Ok(mono())));
    bench.live = true;
    bench.point(pos2(480.0, 30.0));
    assert_eq!((bench.said(), bench.pictures), (Vec::new(), 1));
}

/// A frame of this window draws all of the app's, which takes the graphics
/// card's time from a game.
#[test]
fn the_window_is_drawn_for_a_new_picture_and_hardly_ever_without() {
    const RARELY: Duration = Duration::from_millis(100);
    fn until(what: &str, mut is: impl FnMut() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while !is() {
            assert!(Instant::now() < deadline, "{what}");
            std::thread::sleep(Duration::from_millis(10));
        }
    }
    fn rests(bench: &mut Bench) {
        until("it goes on being drawn", || {
            bench.frame(Vec::new());
            bench.again >= RARELY
        });
        assert!(bench.again < Duration::from_millis(500) && bench.block.wanted(shared_now_ns()).is_some(), "the camera stays on");
    }
    let mut bench = Bench::new("rests", Some(Ok(mono())));
    let soon = Arc::new(AtomicBool::new(false));
    let asked = Arc::clone(&soon);
    bench.ctx.set_request_repaint_callback(move |request| _ = asked.fetch_or(request.delay < RARELY, Ordering::AcqRel));
    rests(&mut bench);
    for _ in 0..3 {
        soon.store(false, Ordering::Release);
        assert!(MirrorBlock::publish(&bench.block, 8, 4, shared_now_ns(), |pixels| pixels.fill(90)));
        until("nobody has it drawn for a new picture", || soon.load(Ordering::Acquire));
        rests(&mut bench);
        assert_eq!(bench.pictures, 1);
    }
    let failed = CameraStatus { problem: Some("another program may be using it".into()), ..mono() };
    let mut bench = Bench::new("rests-failed", Some(Ok(failed)));
    rests(&mut bench);
    assert_eq!(bench.said(), ["Another program may be using it."]);
}

#[test]
fn a_covered_window_lets_the_camera_go_off_and_keeps_its_picture() {
    let mut bench = Bench::new("covered", Some(Ok(mono())));
    bench.live = true;
    bench.wait(0.5);
    assert_eq!(bench.pictures, 1);
    bench.live = false;
    bench.window.cover = Cover::found(bench.now);
    let covered = shared_now_ns();
    bench.frame(Vec::new());
    assert_eq!(bench.pictures, 0, "nobody sees it");
    assert!(bench.again >= Duration::from_millis(100));
    assert!(bench.block.wanted(covered + 500_000_000).is_none(), "the runtime turns the camera off after half a second");
    // A long time later it can be seen again.
    bench.now += 60.0;
    let seen = shared_now_ns();
    bench.frame(Vec::new());
    assert_eq!(bench.pictures, 1, "the last one until there is another");
    assert!(bench.block.wanted(seen + 499_000_000).is_some(), "it is asked for again");
    // The runtime has ended meanwhile: there is no other.
    bench.name.push_str(".gone");
    bench.wait(2.0);
    assert_eq!(bench.pictures, 0, "it isn't live");

    // One that nobody could see from the start waits from when it is seen.
    let mut bench = Bench::new("covered-first", Some(Ok(mono())));
    bench.name.push_str(".gone");
    bench.window.cover = Cover::found(bench.now);
    bench.frame(Vec::new());
    bench.now += 60.0;
    bench.wait(STARTING_S + 1.0);
    assert_eq!(bench.said().len(), 1, "what the user can do");
}

#[test]
fn pictures_keep_their_shape_in_every_window() {
    for window in [vec2(1000.0, 300.0), vec2(300.0, 1000.0), vec2(640.0, 480.0)] {
        let full = Rect::from_min_size(pos2(10.0, 50.0), window);
        let sizes = [vec2(2.4, 2.0), vec2(2.2, 2.1)];
        let rects = places(full, &sizes);
        for (rect, size) in rects.iter().zip(sizes) {
            assert!(full.expand(0.01).contains_rect(*rect), "{rect:?} in {full:?}");
            assert!((rect.width() / rect.height() - size.x / size.y).abs() < 1e-3);
        }
        assert!((rects[1].left() - rects[0].right() - GAP).abs() < 1e-3);
        assert!((rects[0].width() / 2.4 - rects[1].width() / 2.2).abs() < 1e-3, "both in the same scale");
    }
    assert!(places(Rect::ZERO, &[Vec2::ZERO]).is_empty());
}

#[test]
fn without_a_lens_the_picture_has_the_shape_of_its_pixels() {
    let mut status = stereo();
    status.views[1].lens = None;
    let views = views(&status, vec2(1280.0, 480.0));
    assert!(views.iter().all(|view| view.lens.is_none()), "never one straight and the other bent");
    assert!((views[0].size.x / views[0].size.y - 640.0 / 480.0).abs() < 1e-4);
    // A runtime that says nothing about its cameras: the whole picture.
    let whole = super::views(&CameraStatus::default(), vec2(612.0, 460.0));
    assert!((whole[0].size.x / whole[0].size.y - 612.0 / 460.0).abs() < 1e-4);
    assert_eq!(seen_at(&whole[0], vec2(0.5, 0.5)), pos2(0.5, 0.5));
}

#[test]
fn each_place_shows_what_is_in_that_direction() {
    let status = stereo();
    let views = views(&status, vec2(1920.0, 960.0));
    for (i, view) in views.iter().enumerate() {
        let (lens, fov) = view.lens.unwrap();
        for at in [vec2(0.0, 0.0), vec2(0.3, 0.8), vec2(1.0, 0.5), vec2(1.0, 1.0)] {
            let uv = seen_at(view, at);
            let camera = pos2(uv.x * 2.0 - i as f32, uv.y);
            let [x, y] = lens.project(Vec3::new(fov.left + at.x * fov.width(), fov.up - at.y * fov.height(), -1.0)).unwrap();
            assert!((camera - pos2(x, y)).length() < 3e-3, "{camera:?} for {x}, {y}");
            assert!(uv.x > i as f32 * 0.5 && uv.x < i as f32 * 0.5 + 0.5, "never the other camera's part");
        }
        // Between the corners of the pieces the picture is hardly off.
        let step = 1.0 / PIECES as f32;
        for at in [vec2(0.0, 0.0), vec2(0.5, 0.0), vec2(1.0 - step, 1.0 - step)] {
            let [a, b] = [at, at + Vec2::splat(step)].map(|at| seen_at(view, at));
            let middle = seen_at(view, at + Vec2::splat(step / 2.0));
            let off = (a.lerp(b, 0.5) - middle) * vec2(1920.0, 960.0);
            assert!(off.length() < 0.5, "{off:?} pixels");
        }
    }
}

#[test]
fn the_camera_is_asked_for_only_while_the_window_is_open() {
    let name = format!("Local\\OpenVRX.Test.CameraWindow.{}", std::process::id());
    let block = SharedBlock::<MirrorBlock>::create(&name).unwrap();
    block.publish();
    // What somebody saw here long ago isn't live.
    assert!(MirrorBlock::publish(&block, 2, 2, 1, |pixels| pixels.fill(50)));
    let ctx = egui::Context::default();
    let mut pictures = Pictures::default();
    pictures.update(&ctx, &name, 0.0);
    assert!(pictures.connected() && pictures.newest(0.0).is_none());
    assert!(block.wanted(shared_now_ns()).is_some());
    assert!(MirrorBlock::publish(&block, 4, 2, shared_now_ns(), |pixels| pixels.fill(90)));
    pictures.update(&ctx, &name, 0.1);
    assert_eq!(pictures.newest(0.1).map(|texture| texture.size()), Some([4, 2]));
    assert!(pictures.newest(5.0).is_none(), "nothing new for seconds");
    assert!((pictures.waited(5.0) - 4.9).abs() < 1e-9);
    pictures.close();
    assert!(block.wanted(shared_now_ns()).is_none(), "off at once");
    assert!(pictures.newest(0.1).is_none(), "nothing is kept");
}
