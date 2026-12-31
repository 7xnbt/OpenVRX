//! Programs that misbehave, and things that go away while they are in use.

use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use openvrx_client::ClientError;
use openvrx_compositor::api::CompositorApi;
use openvrx_config::OutputChoice;
use openvrx_core::pose::Pose;
use openvrx_ipc::overlay::{OverlayAnchor, OverlayPurpose, OverlayState};
use openvrx_ipc::session::AppKind;
use openvrx_ipc::shared::{
    FrameSubmission, ImageRef, Layer, LayerView, Placement, SessionState, LAYER_BLEND, LAYER_CUBE, LAYER_CYLINDER, LAYER_EQUIRECT,
    LAYER_PROJECTION, LAYER_QUAD, RUNTIME_PRESENTING,
};
use openvrx_sessions::testing::{wait_until, HEADSET};

use crate::common::{close, Image, Program, Room, Setup, SECOND};

const RED: [f32; 4] = [1.0, 0.0, 0.0, 1.0];
const GREEN: [f32; 4] = [0.0, 1.0, 0.0, 1.0];
const BLUE: [f32; 4] = [0.0, 0.0, 1.0, 1.0];

/// Every pixel of the left eye's middle row has this colour.
fn filled(image: &Image, color: [u8; 3]) -> bool {
    (0..200).step_by(10).all(|x| close(image.at(x, 100), color))
}

/// Draw one colour until it is all the user sees.
#[track_caller]
fn fill(room: &Room, program: &Program, chain: &openvrx_client::graphics::OpenSwapchain, color: [f32; 4]) {
    let start = Instant::now();
    loop {
        for _ in 0..20 {
            program.frame(chain, [(color, &[]), (color, &[])]).expect("a frame");
        }
        if filled(&room.eyes(), [color[0], color[1], color[2]].map(|c| (c * 255.0) as u8)) {
            return;
        }
        assert!(start.elapsed() < 10 * SECOND, "the program is never seen");
    }
}

/// Draw for so long that the program doesn't count as loading any more.
fn play(program: &Program, chain: &openvrx_client::graphics::OpenSwapchain, color: [f32; 4]) {
    let start = Instant::now();
    while start.elapsed() < 7 * SECOND {
        program.frame(chain, [(color, &[]), (color, &[])]).expect("a frame");
    }
}

#[test]
fn without_a_headset_programs_go_on_and_are_seen_again_with_one() {
    let room = Room::start();
    let program = Program::scene("waits");
    let chain = program.swapchain(200, 200, 2);
    fill(&room, &program, &chain, RED);

    room.test.set_connected(HEADSET, false);
    wait_until("the compositor says so", || room.renderer.status().problem.as_deref() == Some("No headset is connected."));
    let flags = || program.session.link().block().flags.load(std::sync::atomic::Ordering::Acquire);
    assert_eq!(flags() & RUNTIME_PRESENTING, 0);
    wait_until("the program hears it", || program.session.state() < SessionState::Visible);
    // Its frame loop goes on at the same pace, with nothing to draw.
    let start = Instant::now();
    let idle = (0..45)
        .filter(|_| {
            let ticket = program.session.wait_frame(SECOND).expect("a ticket");
            program.session.begin_frame(ticket.index);
            ticket.should_render == 0
        })
        .count();
    assert!(idle >= 43, "{idle} of 45 frames needn't be drawn");
    let took = start.elapsed();
    assert!((Duration::from_millis(400)..Duration::from_secs(3)).contains(&took), "45 frames at 90 Hz took {took:?}");

    room.test.set_connected(HEADSET, true);
    room.wait_for_headset();
    wait_until("the program is wanted again", || program.session.state() >= SessionState::Visible);
    fill(&room, &program, &chain, GREEN);
    assert_eq!(room.renderer.status().problem, None);
}

/// The app on the PC goes by the size of the images: it asks for them although
/// there is a problem.
#[test]
fn what_cant_go_to_the_headset_is_still_seen_in_the_vr_view() {
    let mut setup = Setup::default();
    setup.config.output = OutputChoice::Monitor("nowhere".into());
    let room = Room::with(setup);
    wait_until("the compositor says what is wrong", || room.renderer.status().problem.is_some());
    let program = Program::scene("unseen");
    fill(&room, &program, &program.swapchain(200, 200, 2), RED);
    let status = room.renderer.status();
    assert!(!status.presenting && status.problem.is_some() && status.render_size == [200, 200], "{status:?}");
}

#[test]
fn a_program_that_freezes_gives_way_to_the_surroundings_and_comes_back() {
    let room = Room::start();
    let program = Program::scene("freezes");
    let chain = program.swapchain(200, 200, 2);
    fill(&room, &program, &chain, RED);
    play(&program, &chain, RED);
    let frozen = Instant::now();
    room.see("the surroundings", |image| image.at(100, 10)[2] > 200 && image.at(100, 10)[0] < 250);
    let took = frozen.elapsed();
    assert!(took > Duration::from_millis(800), "a hitch is no reason to take its world away: {took:?}");
    // It wakes up and draws as if nothing had happened.
    fill(&room, &program, &chain, GREEN);
    let stats = program.session.stats();
    assert!(stats.reprojected > 50, "its last frame was shown again while it was quiet: {stats:?}");
}

#[test]
fn a_program_that_draws_now_and_then_while_it_loads_doesnt_hang_in_front_of_the_eyes() {
    let room = Room::start();
    let program = Program::scene("loads");
    let chain = program.swapchain(200, 200, 2);
    // One frame, a wait, another one: the second isn't shown on its own.
    fill(&room, &program, &chain, RED);
    let surroundings = |image: &Image| image.at(100, 10)[2] > 200 && image.at(100, 10)[0] < 250;
    room.see("the surroundings", surroundings);
    std::thread::sleep(Duration::from_millis(600));
    program.frame(&chain, [(RED, &[]), (RED, &[])]).expect("a frame");
    let until = Instant::now() + Duration::from_millis(900);
    while Instant::now() < until {
        assert!(!filled(&room.eyes(), [255, 0, 0]), "a single frame doesn't bring its world back");
        std::thread::sleep(Duration::from_millis(50));
    }
    fill(&room, &program, &chain, GREEN);
}

#[test]
fn without_fading_on_a_hang_the_last_picture_of_a_frozen_program_stays() {
    let mut setup = Setup::default();
    setup.config.compositor.fade_on_hang = false;
    let room = Room::with(setup);
    let program = Program::scene("freezes and stays");
    let chain = program.swapchain(200, 200, 2);
    fill(&room, &program, &chain, RED);
    play(&program, &chain, RED);
    let frozen = Instant::now();
    while frozen.elapsed() < Duration::from_millis(2500) {
        let image = room.eyes();
        assert!(filled(&image, [255, 0, 0]), "its picture is still there after {:?}", frozen.elapsed());
        std::thread::sleep(Duration::from_millis(250));
    }
}

#[test]
fn nonsense_is_left_out_and_disturbs_nobody_else() {
    let room = Room::start();
    let program = Program::scene("nonsense");
    let chain = program.swapchain(200, 200, 2);
    let neighbour = Program::start("neighbour", AppKind::Overlay);
    let ahead = OverlayAnchor::Room { transform: [[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 1.7], [0.0, 0.0, 1.0, -1.0]], seated: false };
    let state = OverlayState { visible: true, width_m: 0.2, anchor: ahead, ..Default::default() };
    let _panel = neighbour.panel("neighbour.panel", OverlayPurpose::World, [32, 32], (BLUE, &[]), &state);
    let is_there = |image: &Image| close(image.at(100, 100), [0, 0, 255]);
    room.see("the neighbour's panel", is_there);

    let image = chain.swapchain.next_image(SECOND).expect("an image");
    let image = chain.swapchain.image_ref(image, 0);
    let view = LayerView { image, bounds: [0.0, 0.0, 1.0, 1.0], fov: [-1.0, 1.0, 1.0, -1.0], ..Default::default() };
    let sane = Layer { kind: LAYER_PROJECTION, views: [view; 2], color_scale: [1.0; 4], size: [1.0; 2], shape: [1.0; 4], ..Default::default() };
    let strange = |change: fn(&mut Layer)| {
        let mut layer = sane;
        change(&mut layer);
        layer
    };
    let layers = [
        strange(|l| l.views[0].image = ImageRef { swapchain: 4000, ..Default::default() }),
        strange(|l| l.views[1].image.image = u32::MAX),
        strange(|l| l.views[1].image.slice = 77),
        strange(|l| l.views[0].fov = [f32::NAN; 4]),
        strange(|l| l.views[0].fov = [1.0, -1.0, -1.0, 1.0]),
        strange(|l| l.views[0].pose = Placement { position: [f32::INFINITY; 3], orientation: [0.0; 4] }),
        strange(|l| l.views[0].bounds = [f32::NEG_INFINITY, 0.0, f32::MAX, 1.0]),
        strange(|l| (l.kind, l.flags) = (LAYER_QUAD, LAYER_BLEND | 0xFFFF_0000)),
        strange(|l| (l.kind, l.size) = (LAYER_QUAD, [f32::NAN, -1.0])),
        strange(|l| (l.kind, l.shape) = (LAYER_CYLINDER, [-1.0, f32::MAX, 0.0, 0.0])),
        strange(|l| (l.kind, l.shape) = (LAYER_EQUIRECT, [f32::NAN, 1e30, 1.0, 2.0])),
        strange(|l| l.kind = LAYER_CUBE),
        strange(|l| l.kind = 12345),
        strange(|l| l.eye = 9),
        strange(|l| l.color_scale = [f32::NAN, f32::INFINITY, -1e38, 5.0]),
    ];
    for layer in layers {
        let mut submission = FrameSubmission { frame: u64::MAX, display_time_ns: u64::MAX, ..Default::default() };
        submission.push(layer);
        let number = program.session.submit(submission);
        wait_until("the compositor has looked at it", || program.session.stats().shown >= number);
    }
    // A number of layers that doesn't fit, and a value nobody ever reaches.
    let mut many = FrameSubmission { fence_value: 0, ..Default::default() };
    many.push(sane);
    many.layer_count = u32::MAX;
    program.session.submit(many);
    program.session.submit(FrameSubmission { fence_value: u64::MAX - 1, ..Default::default() });
    room.see("the neighbour, undisturbed", is_there);
    // And now a good frame.
    let stats = program.session.stats();
    let ticket = program.session.wait_frame(SECOND).expect("a ticket");
    program.session.begin_frame(ticket.index);
    for _ in 0..60 {
        program.frame(&chain, [(GREEN, &[]), (GREEN, &[])]).expect("a frame");
    }
    assert!(program.session.stats().fresh > stats.fresh);
    let image = room.see("its picture", |image| close(image.at(20, 20), [0, 255, 0]));
    assert!(is_there(&image), "the overlay is still in front");
}

#[test]
fn after_a_device_loss_programs_start_over_and_everything_is_back() {
    let room = Room::start();
    let program = Program::scene("before");
    let chain = program.swapchain(200, 200, 2);
    fill(&room, &program, &chain, RED);
    room.renderer.lose_device();
    // It is told to quit, and nothing it does makes it hang.
    wait_until("the program is told", || program.session.should_quit());
    let start = Instant::now();
    for _ in 0..5 {
        match program.frame(&chain, [(RED, &[]), (RED, &[])]) {
            Ok(_) | Err(ClientError::Timeout | ClientError::Refused { .. } | ClientError::Graphics(_)) => {}
            Err(other) => panic!("{other}"),
        }
        assert!(start.elapsed() < 12 * SECOND);
    }
    drop((chain, program));
    room.see("the surroundings on the new device", |image| image.at(100, 10)[2] > 200 && image.at(100, 10)[0] < 250);
    let program = Program::scene("after");
    let chain = program.swapchain(200, 200, 2);
    fill(&room, &program, &chain, GREEN);
    assert_eq!(room.renderer.status().problem, None);
}

const CHILD: &str = "OPENVRX_TEST_CHILD";

/// Not a test of its own: [`a_killed_program_fades_out_and_leaves_nothing`]
/// runs it in another process and kills that.
#[test]
fn child_program() {
    if std::env::var_os(CHILD).is_none() {
        return;
    }
    let program = Program::scene("child");
    let chain = program.swapchain(200, 200, 2);
    let state = OverlayState {
        visible: true,
        width_m: 0.5,
        anchor: OverlayAnchor::Device { index: HEADSET, transform: [[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, -1.0]] },
        ..Default::default()
    };
    let _panel = program.panel("child.panel", OverlayPurpose::World, [32, 32], (BLUE, &[]), &state);
    let end = Instant::now() + 20 * SECOND;
    while Instant::now() < end {
        program.frame(&chain, [(RED, &[]), (GREEN, &[])]).expect("a frame");
    }
}

#[test]
fn a_killed_program_fades_out_and_leaves_nothing() {
    let room = Room::start();
    let mut child = Command::new(std::env::current_exe().expect("the test is a file"))
        .args(["--exact", "trouble::child_program"])
        .env(CHILD, "1")
        .stdout(Stdio::null())
        .spawn()
        .expect("another process");
    // Its textures belong to another process, and yet its pixels are here.
    let seen = room.see("the program in the other process", |image| {
        close(image.at(20, 20), [255, 0, 0]) && close(image.at(220, 20), [0, 255, 0]) && close(image.at(100, 100), [0, 0, 255])
    });
    seen.save("other-process");
    let session = room.test.manager.sessions().first().expect("its session").clone();
    assert_eq!(session.pid, child.id());
    child.kill().expect("it can be killed");
    child.wait().expect("it ends");
    let place = room.see("the surroundings", |image| image.at(20, 10)[2] > 200 && image.at(100, 100) != [0, 0, 255]);
    place.save("after-the-kill");
    wait_until("its session is gone", || room.test.manager.sessions().is_empty());
    assert_eq!(room.renderer.activity(session.session).fps, 0.0);
    // And the next program runs as if nothing had happened.
    let program = Program::scene("next");
    let chain = program.swapchain(200, 200, 2);
    fill(&room, &program, &chain, GREEN);
}

#[test]
fn the_compositor_ends_while_everything_is_in_use() {
    let room = Room::with(Setup::default());
    let program = Program::scene("surprised");
    let chain = program.swapchain(200, 200, 2);
    fill(&room, &program, &chain, RED);
    room.test.set_pose(HEADSET, Pose::identity_valid());
    let start = Instant::now();
    room.renderer.shutdown();
    assert!(start.elapsed() < SECOND, "it took {:?}", start.elapsed());
    assert_eq!(room.renderer.status().problem.as_deref(), Some("The compositor was shut down."));
    // Whoever calls it now gets an answer, and nothing happens.
    room.renderer.shutdown();
    room.renderer.show_scene(None);
    assert!(room.renderer.open_mirror(0).is_err());
    assert_eq!(room.renderer.adapter_luid(), None);
}
