//! What only the VR View shows in another way than the headset.

use glam::{Quat, Vec2, Vec3};
use openvrx_core::pose::Pose;
use openvrx_ipc::overlay::{OverlayAnchor, OverlayPurpose, OverlayState};
use openvrx_ipc::protocol::ClientKind;
use openvrx_ipc::session::AppKind;
use openvrx_ipc::shared::{MirrorRequest, MIRROR_BOTH, MIRROR_LEFT, MIRROR_STEADY, MIRROR_WITHOUT_BOUNDARY, MIRROR_WITHOUT_DASHBOARD};
use openvrx_room_setup::RoomSetup;
use openvrx_sessions::testing::HEADSET;

use crate::common::{close, connect, with_scene, Image, Program, Room, Setup};

const RED: [f32; 4] = [1.0, 0.0, 0.0, 1.0];
const GREEN: [f32; 4] = [0.0, 1.0, 0.0, 1.0];

fn ask(view: u32, flags: u32) -> MirrorRequest {
    let width = if view == MIRROR_BOTH { 400 } else { 200 };
    MirrorRequest { view, width, height: 200, fps: 240, flags, ..MirrorRequest::default() }
}

fn at(x: f32, y: f32, z: f32) -> Pose {
    Pose { position: Vec3::new(x, y, z), ..Pose::identity_valid() }
}

/// Pixels that aren't the program's red.
fn others(image: &Image) -> usize {
    let [width, height] = image.size;
    (0..width * height).filter(|i| !close(image.at(i % width, i / width), [255, 0, 0])).count()
}

#[test]
fn the_boundary_can_be_left_out_while_the_headset_shows_it() {
    let room_setup = RoomSetup { floor_height: Some(0.0), play_area_size: Vec2::new(2.0, 2.0), ..RoomSetup::default() };
    let room = Room::with(Setup { room: room_setup, ..Setup::default() });
    with_scene([(RED, &[]); 2], |_| {
        room.see("the world", |image| others(image) == 0);
        room.test.set_pose(HEADSET, at(0.0, 1.5, -0.7));
        room.see("the wall", |image| others(image) > 500).save("view-with-boundary");
        for view in [MIRROR_BOTH, MIRROR_LEFT] {
            let without = room.look_as(ask(view, MIRROR_WITHOUT_BOUNDARY));
            without.save("view-without-boundary");
            assert_eq!(others(&without), 0, "only the program is left");
            assert!(others(&room.look_as(ask(view, 0))) > 250, "it is still in what the headset shows");
        }
    });
}

#[test]
fn the_dashboard_can_be_left_out_and_the_world_is_as_bright_as_without_it() {
    let room = Room::start();
    with_scene([(RED, &[]); 2], |_| {
        let dashboard = Program::on(connect("dashboard", ClientKind::ControlPanel), AppKind::Overlay);
        let transform = [[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, -1.0]];
        let state = OverlayState { visible: true, width_m: 0.4, anchor: OverlayAnchor::Device { index: HEADSET, transform }, ..Default::default() };
        let _panel = dashboard.panel("the.dashboard", OverlayPurpose::Dashboard, [32, 32], (GREEN, &[]), &state);
        room.test.manager.show_dashboard(true).expect("it opens");
        room.see("a darker world", |image| close(image.at(20, 20), [211, 0, 0]) && close(image.at(100, 100), [0, 255, 0]));
        assert_eq!(others(&room.look_as(ask(MIRROR_BOTH, MIRROR_WITHOUT_DASHBOARD))), 0);
        assert!(close(room.look_as(ask(MIRROR_BOTH, 0)).at(100, 100), [0, 255, 0]), "the headset shows it");
    });
}

#[test]
fn a_steadied_picture_follows_a_headset_and_has_no_border() {
    let room = Room::start();
    with_scene([(RED, &[]); 2], |_| {
        room.see("the world", |image| others(image) == 0);
        let request =
            MirrorRequest { margin: 0.1, dead_zone: 1.0, speed_inside: 1.5, speed_outside: 8.0, zoom: 1.0, ..ask(MIRROR_BOTH, MIRROR_STEADY) };
        for n in 0..40 {
            let orientation = Quat::from_rotation_y(n as f32 * 0.03) * Quat::from_rotation_x((n as f32 * 0.4).sin() * 0.05);
            room.test.set_pose(HEADSET, Pose { orientation, ..at(0.0, 1.6, 0.0) });
            let image = room.look_as(request);
            // The program's own frames are a little behind, but wide enough
            // only where the compositor turns them; the middle has no border.
            let middle = (60..140).all(|x| close(image.at(x, 100), [255, 0, 0]) && close(image.at(x + 200, 100), [255, 0, 0]));
            assert!(middle, "picture {n}");
        }
    });
}
