//! What a program asks for besides its frames, and what the runtime adds to
//! the picture.

use std::f32::consts::PI;

use glam::{Vec2, Vec3};
use openvrx_core::display::HeadsetDisplay as _;
use openvrx_core::pose::Pose;
use openvrx_ipc::overlay::{OverlayAnchor, OverlayPurpose, OverlayState, OverlayStereo};
use openvrx_ipc::protocol::ClientKind;
use openvrx_ipc::requests::{AppRequest, AppResponse};
use openvrx_ipc::room::{Sky, SkyImage, SkyLayout};
use openvrx_ipc::session::AppKind;
use openvrx_room_setup::RoomSetup;
use openvrx_sessions::testing::{HEADSET, LEFT};

use crate::common::{close, connect, with_scene, Image, Program, Room, Setup, SECOND};

const BLACK: [f32; 4] = [0.0, 0.0, 0.0, 1.0];
const RED: [f32; 4] = [1.0, 0.0, 0.0, 1.0];
const GREEN: [f32; 4] = [0.0, 1.0, 0.0, 1.0];
const WHITE: [f32; 4] = [1.0, 1.0, 1.0, 1.0];

/// Straight ahead of the eyes, this far away.
fn ahead(distance: f32) -> [[f32; 4]; 3] {
    [[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, -distance]]
}

fn at(x: f32, y: f32, z: f32) -> Pose {
    Pose { position: Vec3::new(x, y, z), ..Pose::identity_valid() }
}

/// The horizon's blue is above, and another colour below.
fn is_the_place(image: &Image) -> bool {
    let [red, _, blue] = image.at(100, 5);
    blue > 150 && blue > red && image.at(100, 5) != image.at(100, 195)
}

#[test]
fn a_program_can_colour_its_world_and_bring_its_own_sky() {
    let room = Room::start();
    with_scene([(RED, &[]); 2], |program| {
        let ask = |request: AppRequest| {
            let answer = program.app(request).expect("an answer");
            assert_eq!(answer, AppResponse::Done);
        };
        let red = |image: &Image| close(image.at(20, 20), [255, 0, 0]) && close(image.at(300, 100), [255, 0, 0]);
        room.see("its world", red);
        ask(AppRequest::SetFade { color: [0.0, 0.0, 1.0, 1.0], seconds: 0.1 });
        room.see("a blue world", |image| close(image.at(20, 20), [0, 0, 255]) && close(image.at(300, 100), [0, 0, 255]));
        ask(AppRequest::SetFade { color: [0.0; 4], seconds: 0.0 });
        room.see("its world again", red);
        ask(AppRequest::ShowSurroundings { visible: true, seconds: 0.1 });
        room.see("the place instead", is_the_place);
        ask(AppRequest::ShowSurroundings { visible: false, seconds: 0.0 });
        room.see("its world once more", red);
    });

    // A sky is shown before the program has drawn anything.
    let program = Program::scene("sky");
    let chain = program.swapchain(64, 32, 1);
    let image = chain.swapchain.next_image(SECOND).expect("an image");
    program.paint(&chain, image, 0, (GREEN, &[]));
    let fence_value = program.session.signal(&program.graphics).expect("the fence");
    let images = vec![SkyImage { swapchain: chain.swapchain.id(), image, slice: 0 }];
    let sky = Some(Sky { layout: SkyLayout::Panorama, images, fence_value });
    assert_eq!(program.session.link().app(AppRequest::SetSky { sky }).expect("an answer"), AppResponse::Done);
    room.see("a green sky all around", |image| (0..400).step_by(20).all(|x| close(image.at(x, 150), [0, 255, 0])));
    // It stays when the program throws the swapchain away, and goes with it.
    drop(chain);
    room.see("the sky, still", |image| close(image.at(20, 20), [0, 255, 0]));
    drop(program);
    room.see("the place", is_the_place);
}

/// Where the white is that the left eye sees.
fn white(image: &Image) -> Option<[f32; 2]> {
    let lit = (0..200 * 200).map(|i| (i % 200, i / 200)).filter(|(x, y)| image.at(*x, *y).iter().all(|c| *c > 120));
    let [sum_x, sum_y, count] = lit.fold([0.0; 3], |[x, y, n], (at_x, at_y)| [x + at_x as f32 + 0.5, y + at_y as f32 + 0.5, n + 1.0]);
    (count > 0.0).then(|| [sum_x / count, sum_y / count])
}

#[test]
fn the_picture_around_gets_a_size_at_once_and_only_where_the_floor_is_known() {
    // Black, with a white spot where somebody in the middle of the room, 1.6 m
    // above the floor, sees a point of it three metres ahead.
    let spot = Vec3::new(0.0, -1.6, -3.0).normalize();
    let pixels = (0..512 * 1024).flat_map(|i| {
        let (around, down) = ((((i % 1024) as f32 + 0.5) / 512.0 - 1.0) * PI, ((i / 1024) as f32 + 0.5) / 512.0 * PI);
        let to = Vec3::new(down.sin() * around.sin(), down.cos(), -down.sin() * around.cos());
        let light = if to.angle_between(spot) < 0.03 { 255 } else { 0 };
        [light, light, light, 255]
    });
    let image = openvrx_assets::Rgba { width: 1024, height: 512, pixels: pixels.collect() };
    let path = std::env::temp_dir().join(format!("openvrx-spot-{}.png", std::process::id()));
    std::fs::write(&path, image.to_png().expect("a PNG file")).expect("it is written");

    let known = RoomSetup { floor_height: Some(0.0), play_area_size: Vec2::new(2.0, 2.0), ..RoomSetup::default() };
    let mut setup = Setup { room: known.clone(), ..Setup::default() };
    setup.config.environment.panorama = Some(path.clone());
    let room = Room::with(setup);
    let mut config = room.test.config();
    let mut set = |change: fn(&mut openvrx_config::DomeConfig)| {
        change(&mut config.environment.dome);
        room.test.manager.set_config(&config);
    };
    let is_at = |x: f32, y: f32| move |image: &Image| white(image).is_some_and(|[a, b]| (a - x).abs() < 2.5 && (b - y).abs() < 2.5);
    // A hundred pixels are as much as the distance.
    let endless = || is_at(100.0, 100.0 + 100.0 * 1.6 / 3.0);
    // What lies on the floor this far ahead of the middle, for the left eye.
    let half = room.test.display().geometry().ipd() / 2.0;
    let on_floor = |ahead: f32, [x, y, z]: [f32; 3]| is_at(100.0 - 100.0 * (x - half) / (ahead + z), 100.0 + 100.0 * y / (ahead + z));
    room.test.set_pose(HEADSET, at(0.0, 1.6, 0.0));
    room.see("the spot", endless());
    room.test.set_pose(HEADSET, at(0.6, 0.9, 0.0));
    for _ in 0..3 {
        assert!(endless()(&room.eyes()), "it goes along with the head");
    }
    set(|dome| dome.enabled = true);
    room.see("the spot on the floor", on_floor(3.0, [0.6, 0.9, 0.0]));
    // Taken from lower, the same picture shows a point that is closer.
    set(|dome| dome.camera_height = 0.8);
    room.see("the spot closer by", on_floor(1.5, [0.6, 0.9, 0.0]));
    // Somebody turns the IPD knob, a good deal further than there are any.
    let eyes = |half: f32| room.test.display().change(|g| [g.eyes[0].eye_to_head[0][3], g.eyes[1].eye_to_head[0][3]] = [-half, half]);
    eyes(0.25);
    room.see("the spot from the eye's new place", is_at(100.0 - 100.0 * (0.6 - 0.25) / 1.5, 100.0 + 100.0 * 0.9 / 1.5));
    eyes(half);
    room.see("the spot closer by, as before", on_floor(1.5, [0.6, 0.9, 0.0]));

    // A program's own sky has no size, whatever the user has chosen.
    let program = Program::scene("spot");
    let chain = program.swapchain(64, 32, 1);
    let image = chain.swapchain.next_image(SECOND).expect("an image");
    program.paint(&chain, image, 0, (BLACK, &[([30, 18, 34, 22], WHITE)]));
    let fence_value = program.session.signal(&program.graphics).expect("the fence");
    let images = vec![SkyImage { swapchain: chain.swapchain.id(), image, slice: 0 }];
    let sky = Some(Sky { layout: SkyLayout::Panorama, images, fence_value });
    assert_eq!(program.session.link().app(AppRequest::SetSky { sky }).expect("an answer"), AppResponse::Done);
    let its_own = room.see("the program's sky", |image| white(image).is_some_and(|[x, _]| (x - 100.0).abs() < 2.5));
    room.test.set_pose(HEADSET, at(-0.7, 1.5, 0.5));
    let [x, y] = white(&its_own).expect("its spot");
    for _ in 0..3 {
        assert!(is_at(x, y)(&room.eyes()), "it goes along with the head");
    }
    drop(chain);
    drop(program);
    room.see("the user's picture again", on_floor(1.5, [-0.7, 1.5, 0.5]));

    room.test.set_room(RoomSetup::default());
    room.see("the picture endlessly far away, without a floor", endless());
    room.test.set_room(known);
    room.see("the picture on the floor", on_floor(1.5, [-0.7, 1.5, 0.5]));
    set(|dome| dome.enabled = false);
    room.see("the same without a size", endless());
    // It is only a file for the test; the system clears it away if this can't.
    let _ = std::fs::remove_file(path);
}

#[test]
fn the_dashboard_darkens_the_world_but_not_itself() {
    let room = Room::start();
    with_scene([(RED, &[]); 2], |_| {
        let dashboard = Program::on(connect("dashboard", ClientKind::ControlPanel), AppKind::Overlay);
        let anchor = OverlayAnchor::Device { index: HEADSET, transform: ahead(1.0) };
        let state = OverlayState { visible: true, width_m: 0.4, anchor, ..Default::default() };
        let _panel = dashboard.panel("the.dashboard", OverlayPurpose::Dashboard, [32, 32], (GREEN, &[]), &state);
        let world = |color: [u8; 3]| move |image: &Image| close(image.at(20, 20), color) && close(image.at(100, 100), [0, 255, 0]);
        room.see("a closed dashboard", world([255, 0, 0]));
        room.test.manager.show_dashboard(true).expect("it opens");
        // 35 percent darker, in light.
        room.see("a darker world", world([211, 0, 0])).save("dashboard");
        room.test.manager.show_dashboard(false).expect("it closes");
        room.see("the world as it was", world([255, 0, 0]));
    });
}

#[test]
fn the_edge_of_the_play_area_appears_when_the_user_comes_close() {
    let room_setup = RoomSetup { floor_height: Some(0.0), play_area_size: Vec2::new(2.0, 2.0), ..RoomSetup::default() };
    let room = Room::with(Setup { room: room_setup, ..Setup::default() });
    with_scene([(BLACK, &[]); 2], |_| {
        let lit = |image: &Image| (0..200 * 200).filter(|i| image.at(i % 200, i / 200).iter().any(|c| *c > 60)).count();
        room.see("a black world", |image| lit(image) == 0);
        room.test.set_pose(HEADSET, at(0.0, 1.5, -0.7));
        let image = room.see("the wall", |image| lit(image) > 500);
        image.save("wall");
        room.test.set_pose(HEADSET, at(0.0, 1.5, 0.0));
        room.see("nothing from afar", |image| lit(image) == 0);
        // A hand that reaches out is enough.
        room.test.set_pose(LEFT, at(0.0, 1.5, -0.95));
        room.see("the wall at the hand", |image| lit(image) > 100).save("wall-at-the-hand");
    });
}

#[test]
fn controllers_are_seen_where_no_program_draws_them() {
    // Controllers look as SteamVR draws them; OpenVRX has no models of its own.
    let install = openvrx_assets::SteamVrInstall::discover(None);
    if install.runtime.is_none() {
        eprintln!("skipped: SteamVR, whose models are drawn, isn't installed");
        return;
    }
    let assets = Some(std::sync::Arc::new(openvrx_assets::library::AssetLibrary::new(install)));
    let room = Room::with(Setup { assets, ..Setup::default() });
    let place = room.see("the place", is_the_place);
    let changed = |image: &Image| {
        let middle = (80..120).flat_map(|y| (80..120).map(move |x| (x, y)));
        middle.filter(|(x, y)| !close(image.at(*x, *y), place.at(*x, *y))).count()
    };
    room.test.set_pose(LEFT, at(0.0, 1.7, -0.4));
    room.see("a controller in front of the eyes", |image| changed(image) > 100).save("controller");
    with_scene([(BLACK, &[]); 2], |_| {
        let middle = |image: &Image| (80..120).filter(|x| !close(image.at(*x, 100), [0, 0, 0])).count();
        room.see("only what the program draws", |image| close(image.at(20, 20), [0, 0, 0]) && middle(image) == 0);
        let dashboard = Program::on(connect("dashboard", ClientKind::ControlPanel), AppKind::Overlay);
        let _hidden = dashboard.panel("the.dashboard", OverlayPurpose::Dashboard, [32, 32], (GREEN, &[]), &OverlayState::default());
        room.test.manager.show_dashboard(true).expect("it opens");
        room.see("the controller, to point with", |image| middle(image) > 3);
    });
}

#[test]
fn each_eye_gets_its_half_of_a_stereo_overlay_that_follows_the_head() {
    let room = Room::start();
    let helper = Program::start("stereo", AppKind::Overlay);
    let anchor = OverlayAnchor::Device { index: HEADSET, transform: ahead(1.0) };
    let state = OverlayState { visible: true, width_m: 0.5, anchor, stereo: OverlayStereo::SideBySide, ..Default::default() };
    let _panel = helper.panel("stereo", OverlayPurpose::World, [64, 32], (RED, &[([32, 0, 64, 32], GREEN)]), &state);
    let there = |image: &Image| {
        // Square halves, 50 pixels wide.
        let spots = [(100, 100), (80, 80), (120, 120)];
        spots.iter().all(|(x, y)| close(image.at(*x, *y), [255, 0, 0]) && close(image.at(*x + 200, *y), [0, 255, 0]))
            && !close(image.at(60, 100), [255, 0, 0])
    };
    room.see("a half for each eye", there);
    let turned = Pose { orientation: glam::Quat::from_rotation_y(1.0), ..at(2.0, 1.2, 3.0) };
    room.test.set_pose(HEADSET, turned);
    room.see("the same from elsewhere", there);
}
