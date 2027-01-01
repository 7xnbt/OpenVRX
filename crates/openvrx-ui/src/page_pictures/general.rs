//! The General page with a runtime and without one, light and dark, in a
//! wide window and in one as it opens.

use openvrx_core::device::{DeviceClass, DisplayMode};
use openvrx_ipc::status::CompositorStatus;
use openvrx_room_setup::{largest_rectangle, RoomSetup, Walls};

use super::*;

pub(super) fn room() -> RoomSetup {
    let corners: Vec<glam::Vec2> = [(-1.5, -1.25), (1.5, -1.25), (1.5, 1.25), (-1.5, 1.25)].map(glam::Vec2::from).to_vec();
    let play_area = largest_rectangle(&corners).unwrap();
    let mut room = RoomSetup { floor_height: Some(0.0), ..RoomSetup::default() };
    room.set_walls(Walls { play_area, corners }, 0.0);
    room
}

#[test]
#[ignore = "only makes pictures"]
fn general_pictures() {
    let folder = PathBuf::from(std::env::var_os("OVX_PAGE_PICTURES").expect("OVX_PAGE_PICTURES names a folder"));
    let gpu = Gpu::new(Adapter::Software).unwrap();
    let mut headset = crate::model::test_device(0, DeviceClass::HeadMountedDisplay);
    headset.descriptor.model = "Headset".into();
    headset.display_modes = [80, 90, 120, 144].map(|hz| DisplayMode::new(1440, 1600, hz)).into();
    let mut running = Model::default();
    (running.conn, running.config, running.room, running.devices) = (Conn::Connected, Some(Default::default()), Some(room()), vec![headset]);
    running.live.compositor = Some(CompositorStatus { presenting: true, refresh_hz: 120.0, render_size: [2016, 2240], ..CompositorStatus::default() });
    let mut stopped = Model::default();
    stopped.conn = Conn::Down("nobody is there".into());
    for theme in built_in(&Skin::default()).into_iter().filter(|theme| ["Coastal", "Night tide"].contains(&theme.name.as_str())) {
        let mut prefs = Prefs::default();
        theme.apply(&mut prefs);
        let name = if theme.name == "Coastal" { "light" } else { "dark" };
        for (state, model) in [("running", &running), ("stopped", &stopped)] {
            let mut save = |of, place: &str| picture(&gpu, &mut prefs, model, of, &folder.join(format!("pc-general-{state}-{name}-{place}.png")));
            save(Of::Wide(Page::General), "wide");
            save(Of::Page(Page::General, 0.0), "narrow");
            if state == "running" {
                save(Of::Page(Page::General, 2000.0), "narrow-lower");
            }
        }
    }
}
