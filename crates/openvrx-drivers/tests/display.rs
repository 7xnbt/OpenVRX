//! A headset's display, and the three ways pictures get to it.
#![cfg(any(windows, target_os = "linux"))]
// Two of the three ways exist only on Windows yet, and so do their tests.
#![cfg_attr(not(windows), allow(dead_code, unused_imports))]

mod common;

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;

use common::{assert_near, wait_until, Place, Started};
use openvrx_core::device::DisplayMode;
use openvrx_core::display::{
    DisplayGeometry, DriverFrameTiming, DriverLayerEye, EdidId, HeadsetDisplay, HeadsetOutput, PixelRect, StreamCompression, SwapTextureDesc,
    SwapTextureSet,
};
use openvrx_core::registry::DeviceEntry;
use openvrx_core::RuntimeEvent;
use openvrx_drivers::DriverState;

/// A driver with a headset that shows pictures this way, and its display.
fn with_headset(place: &Place, devices: &str, way: &str) -> (Started, Arc<DeviceEntry>, Arc<dyn HeadsetDisplay>) {
    place.install("mine", "");
    let started = place.start();
    started.set("mine", "devices", devices);
    started.set("mine", "display", way);
    started.run("mine");
    let headset = started.device("mine-headset");
    wait_until("the headset has a display", || headset.display().is_some());
    let display = headset.display().unwrap();
    (started, headset, display)
}

/// The places of the eyes.
fn eyes(geometry: &DisplayGeometry) -> [[f32; 3]; 2] {
    [0, 1].map(|eye| geometry.eyes[eye].eye_to_head.map(|row| row[3]))
}

#[test]
fn the_geometry_is_what_the_driver_says() {
    let place = Place::new("the_geometry_is_what_the_driver_says");
    let (started, headset, display) = with_headset(&place, "headset", "panel");
    started.assert_checked("mine", 80);
    let geometry = display.geometry();
    assert_eq!(geometry.window, PixelRect { x: -2000, y: 50, width: 2000, height: 1000 });
    assert_eq!((geometry.on_desktop, geometry.real), (false, true));
    assert_eq!(geometry.recommended_size, [1200, 1300]);
    assert_eq!((geometry.refresh_hz, geometry.vsync_to_photons_secs), (90.0, 0.011));
    assert_eq!(geometry.edid, Some(EdidId { vendor: 0x1234, product: 0x5678 }));
    let [left, right] = &geometry.eyes;
    assert_eq!(left.viewport, PixelRect { x: 0, y: 2, width: 999, height: 998 });
    assert_eq!(right.viewport, PixelRect { x: 1001, y: 2, width: 999, height: 998 });
    assert_near(left.fov.to_openvr_raw(), [-1.2, 0.9, -1.1, 1.0]);
    assert_near(right.fov.to_openvr_raw(), [-0.9, 1.2, -1.1, 1.0]);
    assert_eq!(eyes(&geometry), [[-0.032, 0.0, 0.015], [0.032, 0.0, 0.015]]);

    let point = left.distortion.at([0.5, 0.25]);
    assert_near(point.red, [0.5, 0.25]);
    assert_near(point.green, [0.475, 0.2375]);
    assert_near(point.blue, [0.45, 0.225]);
    assert_near(right.distortion.at([0.5, 0.25]).red, [0.625, 0.25]);

    // The driver's triangles are at the bottom left.
    assert_eq!(left.hidden_area, [[0.0, 1.0], [0.25, 1.0], [0.0, 0.75]]);
    assert_eq!(right.hidden_area, [[0.0, 1.0], [0.5, 1.0], [0.0, 0.5]]);

    assert!(matches!(display.output(), HeadsetOutput::Display));
    assert_eq!(headset.display_modes(), [DisplayMode { width: 999, height: 998, refresh_mhz: 90_000 }]);
    assert_eq!(headset.descriptor().interfaces, ["IVRDisplayComponent_003"]);
    let has = |property| headset.property(property).and_then(|value| value.as_bool());
    // `Prop_HasDisplayComponent_Bool` and its neighbours.
    assert_eq!([6002, 6005, 6006].map(has), [Some(true), Some(false), Some(false)]);
}

#[test]
fn a_refresh_rate_is_chosen_for_a_driver_that_offers_several() {
    let place = Place::new("a_refresh_rate_is_chosen_for_a_driver_that_offers_several");
    place.install("mine", "");
    let started = place.start();
    started.set("mine", "devices", "headset");
    started.set("mine", "display", "panel");
    started.set("mine", "rates", "60 72 90");
    started.host.set_setting("steamvr", "preferredRefreshRate", 70.0f32.into()).unwrap();
    started.run("mine");
    let headset = started.device("mine-headset");
    wait_until("the headset has a display", || headset.display().is_some());
    assert_eq!(headset.display().unwrap().geometry().refresh_hz, 72.0, "the nearest one");
    assert_eq!(headset.display_modes().iter().map(|mode| mode.refresh_mhz).collect::<Vec<_>>(), [60_000, 72_000, 90_000]);
    // `Prop_DisplayFrequency_Float` of device 0.
    let is_it = |event: &str| event.starts_with("property 0 ") && event.ends_with(" 2002");
    wait_until("the driver hears of it", || started.ask(&headset, "events").lines().any(is_it));
}

/// The driver for the Valve Index always names the same rate; which one the
/// panel gets is up to the compositor.
#[test]
fn the_panel_gets_the_users_rate_and_everybody_hears_what_became_of_it() {
    let place = Place::new("the_panel_gets_the_users_rate_and_everybody_hears_what_became_of_it");
    let (started, headset, display) = with_headset(&place, "headset", "panel");
    let geometry = display.geometry();
    assert_eq!((geometry.refresh_hz, geometry.wanted_hz, geometry.mode_hz()), (90.0, None, 90.0));
    started.host.set_setting("steamvr", "preferredRefreshRate", 144.into()).unwrap();
    wait_until("the user's choice arrives", || display.geometry().mode_hz() == 144.0);
    assert_eq!(display.geometry().refresh_hz, 90.0, "nobody knows yet whether the panel can do that");

    display.runs_at(120.0, &[80.0, 90.0, 120.0]);
    wait_until("the geometry has the real rate", || display.geometry().refresh_hz == 120.0);
    assert_eq!(display.geometry().mode_hz(), 144.0, "what the user wants stays");
    let rates = || headset.display_modes().iter().map(|mode| mode.refresh_mhz).collect::<Vec<_>>();
    wait_until("the settings can offer every rate", || rates() == [80_000, 90_000, 120_000]);
    // `Prop_DisplayFrequency_Float`, as programs read it.
    assert_eq!(headset.property(2002).and_then(|value| value.as_float()), Some(120.0));
    started.host.remove_setting("steamvr", "preferredRefreshRate").unwrap();
    wait_until("without a choice it is the driver's own again", || display.geometry().mode_hz() == 90.0);
}

/// Such a driver starts at the user's rate, but that isn't its own.
#[test]
fn without_a_choice_a_driver_that_names_no_rate_gets_the_usual_one_again() {
    let place = Place::new("without_a_choice_a_driver_that_names_no_rate_gets_the_usual_one_again");
    place.install("mine", "");
    let started = place.start();
    started.set("mine", "devices", "headset");
    started.set("mine", "display", "panel");
    started.set("mine", "rates", "60 90 120");
    started.host.set_setting("steamvr", "preferredRefreshRate", 60.into()).unwrap();
    started.run("mine");
    let headset = started.device("mine-headset");
    wait_until("the headset has a display", || headset.display().is_some());
    let display = headset.display().unwrap();
    assert_eq!(display.geometry().mode_hz(), 60.0);
    display.runs_at(60.0, &[60.0, 90.0, 120.0]);
    started.host.remove_setting("steamvr", "preferredRefreshRate").unwrap();
    wait_until("it is the usual rate again", || display.geometry().mode_hz() == 90.0);
    // The panel follows, and then nothing changes any more.
    display.runs_at(90.0, &[60.0, 90.0, 120.0]);
    wait_until("the real rate is known", || display.geometry().refresh_hz == 90.0);
    assert_eq!(display.geometry().mode_hz(), 90.0);
}

/// `Prop_...` 2094, which the driver sets for the Valve Index: programs draw
/// with eyes that look straight ahead, the panels stay turned.
#[test]
fn programs_draw_straight_ahead_when_the_driver_wants_it() {
    let place = Place::new("programs_draw_straight_ahead_when_the_driver_wants_it");
    let (started, headset, display) = with_headset(&place, "headset", "panel");
    assert!(!display.geometry().straight_cameras);
    assert_eq!(started.ask(&headset, "straight 1"), "error 0");
    wait_until("the cameras are straight", || display.geometry().straight_cameras);
}

#[test]
fn what_changes_about_the_display_arrives() {
    let place = Place::new("what_changes_about_the_display_arrives");
    let (started, headset, display) = with_headset(&place, "headset", "panel");
    let mut events = started.runtime.events().subscribe();
    let until = |what: &str, is_so: &dyn Fn(&DisplayGeometry) -> bool| wait_until(what, || is_so(&display.geometry()));

    started.ask(&headset, "ipd 0.07");
    until("the eyes are further apart", &|geometry| eyes(geometry) == [[-0.035, 0.0, 0.015], [0.035, 0.0, 0.015]]);
    wait_until("everybody is told", || matches!(events.try_recv(), Ok(RuntimeEvent::DisplayChanged { device }) if device == headset.id()));
    started.host.set_setting("steamvr", "ipdOffset", 0.002f32.into()).unwrap();
    until("the user's correction counts", &|geometry| common::near(geometry.ipd(), 0.072));

    // From here on the places the driver lays down count instead.
    started.ask(&headset, "eyes");
    until("the eyes are turned", &|geometry| {
        geometry.eyes[0].eye_to_head == [[0.0, 0.0, 1.0, -0.03], [0.0, 1.0, 0.0, 0.01], [-1.0, 0.0, 0.0, 0.02]]
            && geometry.eyes[1].eye_to_head == [[0.0, 0.0, -1.0, 0.03], [0.0, 1.0, 0.0, 0.01], [1.0, 0.0, 0.0, 0.02]]
    });
    started.ask(&headset, "projection");
    until("the view is another one", &|geometry| {
        [0, 1].map(|eye| geometry.eyes[eye].fov.to_openvr_raw()) == [[-1.5, 0.5, -1.0, 1.25], [-0.5, 1.5, -1.0, 1.25]]
    });
    started.ask(&headset, "size 800 900");
    until("the pictures are smaller", &|geometry| geometry.recommended_size == [800, 900]);
    started.ask(&headset, "lens 0.5");
    until("the lens is another one", &|geometry| common::near(geometry.eyes[0].distortion.at([0.5, 0.5]).blue[0], 0.25));
    assert!(Arc::ptr_eq(&display, &headset.display().unwrap()), "it's still the same display");

    assert_eq!(display.last_vsync(), None, "the driver hasn't said anything yet");
    started.ask(&headset, "refresh 0");
    let age = started.runtime.now().diff_secs(display.last_vsync().unwrap());
    assert!((0.0..1.0).contains(&age), "{age}");
}

/// ALVR's driver says 0 and the first Vive's nothing at all.  Poses have to
/// be predicted for the moment the panel lights up all the same.
#[test]
fn a_delay_the_driver_does_not_know_is_one_refresh() {
    let place = Place::new("a_delay_the_driver_does_not_know_is_one_refresh");
    let (started, headset, display) = with_headset(&place, "headset", "panel");
    let delay = |what: &str, secs: f32| wait_until(what, || display.geometry().vsync_to_photons_secs == secs);
    delay("what the driver says counts", 0.011);
    assert_eq!(started.ask(&headset, "photons 0"), "error 0");
    delay("0 is a refresh", 1.0 / 90.0);
    assert_eq!(started.ask(&headset, "hz 120"), "error 0");
    delay("it follows the refresh rate", 1.0 / 120.0);
    assert_eq!(started.ask(&headset, "photons 0.005"), "error 0");
    delay("what the driver says counts again", 0.005);
}

/// The PS VR2's driver asks for Display Stream Compression on the cable, with
/// `Prop_DSCVersion_Int32` and two more; without it its panel stays dark.
#[test]
fn the_compression_on_the_cable_is_what_the_driver_says() {
    let place = Place::new("the_compression_on_the_cable_is_what_the_driver_says");
    let (started, headset, display) = with_headset(&place, "headset", "panel");
    assert_eq!(display.geometry().dsc, None, "none unless the driver asks");
    assert_eq!(started.ask(&headset, "dsc 17 4 160"), "error 0");
    let wanted = StreamCompression { version: 0x11, slices: 4, bits_per_pixel_x16: 160 };
    wait_until("the display has it", || display.geometry().dsc == Some(wanted));
    assert_eq!(started.ask(&headset, "dsc 0 4 160"), "error 0");
    wait_until("version 0 is none", || display.geometry().dsc.is_none());
}

#[test]
fn a_panel_its_driver_doesnt_name_is_the_one_hardware_detection_found() {
    use openvrx_core::hardware::{DriverMatch, HardwareItem, HardwareKind, PanelState};
    let place = Place::new("a_panel_its_driver_doesnt_name_is_the_one_hardware_detection_found");
    let (started, headset, display) = with_headset(&place, "headset", "panel");
    started.ask(&headset, "edid 0");
    wait_until("the driver names no panel", || display.geometry().edid.is_none());
    let vive = EdidId { vendor: 0xd222, product: 0xaa01 };
    let item = |serial: &str| HardwareItem {
        key: format!("htc_vive/{serial}"),
        name: "HTC Vive".into(),
        vendor: "HTC".into(),
        kind: HardwareKind::Headset,
        serial: Some(serial.into()),
        usb: Vec::new(),
        panel: PanelState::DirectMode { vendor: "NVIDIA".into() },
        display: Some(vive),
        driver: DriverMatch::Unknown,
        blocked: None,
    };
    started.host.note_panels(&[item("mine-headset")]);
    wait_until("the panel found is the headset's", || display.geometry().edid == Some(vive));
    started.host.note_panels(&[]);
    wait_until("and no more once it is gone", || display.geometry().edid.is_none());
    started.ask(&headset, "edid 4660");
    wait_until("what the driver says counts", || display.geometry().edid == Some(EdidId { vendor: 4660, product: 4660 }));
}

#[test]
fn the_users_ipd_stands_in_for_the_headsets_until_it_is_turned_off() {
    let place = Place::new("the_users_ipd_stands_in_for_the_headsets_until_it_is_turned_off");
    let (started, headset, display) = with_headset(&place, "headset", "panel");
    let ipd = || headset.property(2003).and_then(|value| value.as_float());
    let until = |what: &str, is_so: &dyn Fn(&DisplayGeometry) -> bool| wait_until(what, || is_so(&display.geometry()));
    assert_eq!(ipd(), Some(0.064));

    started.host.set_ipd_override(Some(0.08));
    assert_eq!(ipd(), Some(0.08), "programs read the user's IPD");
    until("the eyes are drawn that far apart", &|geometry| common::near(geometry.ipd(), 0.08));
    // The headset's driver changes its own while the override stands.
    started.ask(&headset, "ipd 0.07");
    assert_eq!(ipd(), Some(0.08), "the override still stands");
    // And with eyes that it lays down itself, turned.
    started.ask(&headset, "eyes");
    until("the turned eyes are moved apart", &|geometry| {
        common::near(geometry.ipd(), 0.08) && geometry.eyes[0].eye_to_head[0][..3] == [0.0, 0.0, 1.0]
    });

    started.host.set_ipd_override(None);
    assert_eq!(ipd(), Some(0.07), "the headset's latest value is back");
    until("the eyes are where the driver put them", &|geometry| common::near(geometry.ipd(), 0.06));
}

/// The Index measures the distance of its lenses all the time, and its driver
/// writes down each hundredth of a millimetre, with new places for the eyes.
#[test]
fn a_flickering_ipd_changes_nothing_and_a_turned_one_only_the_eyes() {
    let place = Place::new("a_flickering_ipd_changes_nothing_and_a_turned_one_only_the_eyes");
    let (started, headset, display) = with_headset(&place, "headset", "panel");
    let report = |millimetres: f32| {
        assert_eq!(started.ask(&headset, &format!("ipd {}", millimetres / 1000.0)), "error 0");
        started.ask(&headset, &format!("eyes {}", (millimetres - 60.0) / 2000.0));
    };
    report(61.42);
    wait_until("the eyes are where the driver put them", || common::near(display.geometry().ipd(), 0.06142));
    // Let what was still on its way arrive.
    started.ask(&headset, "events");
    std::thread::sleep(std::time::Duration::from_millis(50));
    let (before, mut events) = (display.geometry(), started.runtime.events().subscribe());
    let mut changes = || {
        let mut changes = [0; 2];
        while let Ok(event) = events.try_recv() {
            match event {
                RuntimeEvent::PropertyChanged { property: 2003, .. } => changes[0] += 1,
                RuntimeEvent::DisplayChanged { .. } => changes[1] += 1,
                _ => {}
            }
        }
        changes
    };
    for n in 0..60 {
        report([61.41, 61.44, 61.42, 61.43][n % 4]);
    }
    std::thread::sleep(std::time::Duration::from_millis(50));
    assert_eq!(changes(), [0, 0], "neither the property nor the display");
    assert!(Arc::ptr_eq(&display.geometry(), &before), "the compositor has nothing to do");

    report(61.94);
    wait_until("the eyes follow", || common::near(display.geometry().ipd(), 0.06194));
    std::thread::sleep(std::time::Duration::from_millis(50));
    let [properties, displays] = changes();
    assert!(properties == 1 && displays <= 2, "{properties} and {displays} changes");
    assert!(display.geometry().is_same_but_for_places(&before) && *display.geometry() != *before);
}

const DESC: SwapTextureDesc = SwapTextureDesc { width: 100, height: 200, format: 28, sample_count: 1 };

/// One eye with another number in every field.
fn layer(texture: u64) -> DriverLayerEye {
    DriverLayerEye {
        texture,
        depth: 0x20,
        bounds: [0.0, 0.25, 0.5, 1.0],
        projection: std::array::from_fn(|row| std::array::from_fn(|column| (row * 4 + column) as f32)),
        head_pose: std::array::from_fn(|row| std::array::from_fn(|column| (row * 4 + column + 100) as f32)),
        prediction_secs: 0.125,
    }
}

/// No textures can be handed to a driver on Linux yet, and the user is told.
/// Its display is there for the programs and the VR View.
#[cfg(target_os = "linux")]
#[test]
fn a_driver_that_shows_the_pictures_itself_gets_none_on_linux_and_that_is_said() {
    let place = Place::new("a_driver_that_shows_the_pictures_itself_gets_none_on_linux_and_that_is_said");
    for way in ["direct", "virtual"] {
        place.install(way, "");
        let started = place.start();
        started.set(way, "devices", "headset left");
        started.set(way, "display", way);
        started.run(way);
        let headset = started.device(&format!("{way}-headset"));
        wait_until("it's reported", || started.status(way).message.contains("the driver wants to show the pictures itself, which isn't available on Linux yet"));
        let display = headset.display().expect("programs need to know the display");
        assert!(!matches!(display.output(), HeadsetOutput::Display), "nobody may look for a panel of it");
        assert_eq!(started.status(way).state, DriverState::Running);
        let left = started.device(&format!("{way}-left"));
        wait_until("poses come", || left.pose_updates() > 0);
    }

    // The same when another device takes the headset's picture over.
    place.install("mine", "");
    let started = place.start();
    started.set("mine", "devices", "headset redirect");
    started.set("mine", "display", "panel");
    started.run("mine");
    started.device("mine-redirect");
    wait_until("it's reported", || started.status("mine").message.contains("isn't available on Linux yet"));
    let headset = started.device("mine-headset");
    wait_until("the other device has it", || headset.display().is_some_and(|display| matches!(display.output(), HeadsetOutput::Virtual(_))));
}

#[cfg(windows)]
#[test]
fn a_driver_can_show_both_eyes_itself() {
    let place = Place::new("a_driver_can_show_both_eyes_itself");
    let (started, headset, display) = with_headset(&place, "headset", "direct");
    assert_eq!(headset.descriptor().interfaces, ["IVRDisplayComponent_003", "IVRDriverDirectModeComponent_009"]);
    let HeadsetOutput::DriverDirect(direct) = display.output() else { panic!("the driver's component wasn't found") };
    let textures = direct.create_textures(77, DESC);
    assert_eq!(textures, Some(SwapTextureSet { handles: [0x1001, 0x1002, 0x1003], flags: 1 }));
    assert_eq!(direct.next_texture([0x1001, 0x2001]), [1, 2]);
    direct.submit_layer([layer(0x1002), layer(0x2003)]);
    direct.present(0x99);
    direct.post_present(1, 2);
    direct.destroy_textures(0x1001);
    direct.destroy_all_textures(77);
    let eye = |texture: u32| {
        format!(
            "layer LayerEye {{ texture: {texture}, depth: 32, bounds: [0.0, 0.25, 0.5, 1.0], projection: \
             [[0.0, 1.0, 2.0, 3.0], [4.0, 5.0, 6.0, 7.0], [8.0, 9.0, 10.0, 11.0], [12.0, 13.0, 14.0, 15.0]], head: \
             [[100.0, 101.0, 102.0, 103.0], [104.0, 105.0, 106.0, 107.0], [108.0, 109.0, 110.0, 111.0]], seconds_ahead: 0.125 }}"
        )
    };
    let expected = [
        "create 77 [100, 200, 28, 1]".to_owned(),
        "next [1001, 2001]".to_owned(),
        eye(0x1002),
        eye(0x2003),
        "present 0x99".to_owned(),
        "after [1, 2]".to_owned(),
        "destroy 0x1001".to_owned(),
        "destroy all 77".to_owned(),
    ];
    assert_eq!(started.ask(&headset, "calls").lines().collect::<Vec<_>>(), expected);
    // The driver gets the size of the structure, and answers with it.
    assert_eq!(direct.frame_timing(), DriverFrameTiming { presents: 3, mispresented: 2, dropped: 1, reprojection_flags: 20 });

    // A driver that threw its textures away wants to be asked for new ones.
    started.ask(&headset, "textures");
    wait_until("there is another output", || matches!(display.output(), HeadsetOutput::DriverDirect(new) if !Arc::ptr_eq(&new, &direct)));
}

#[cfg(windows)]
#[test]
fn a_driver_can_show_the_finished_picture() {
    let place = Place::new("a_driver_can_show_the_finished_picture");
    let (started, headset, display) = with_headset(&place, "headset", "virtual");
    let HeadsetOutput::Virtual(screen) = display.output() else { panic!("the driver's component wasn't found") };
    screen.present(0x55, 0x1_0000_0001, 12.5);
    screen.wait_for_present();
    let calls = started.ask(&headset, "calls");
    let expected = "32 bytes Picture { texture: 85, vsync: 1, frame: 4294967297, time: 12.5 }\nwait";
    assert_eq!(calls, expected);
    assert_eq!(screen.time_since_last_vsync(), Some((0.004, 0x1_0000_0007)));

    // It may ask for a graphics card, and change its mind.
    assert_eq!(display.graphics_card(), None);
    let mut events = started.runtime.events().subscribe();
    assert_eq!(started.ask(&headset, "graphics-card 4294967298"), "error 0");
    wait_until("the compositor can ask for the card", || display.graphics_card() == Some(4_294_967_298));
    wait_until("everybody is told", || matches!(events.try_recv(), Ok(RuntimeEvent::DisplayChanged { device }) if device == headset.id()));
}

#[cfg(windows)]
#[test]
fn another_device_can_take_over_the_picture() {
    let place = Place::new("another_device_can_take_over_the_picture");
    let (started, headset, display) = with_headset(&place, "headset redirect", "panel");
    started.device("mine-redirect");
    wait_until("the picture goes to the other device", || matches!(display.output(), HeadsetOutput::Virtual(_)));
    let HeadsetOutput::Virtual(screen) = display.output() else { unreachable!() };
    screen.wait_for_present();
    assert_eq!(started.ask(&headset, "calls"), "wait");
}

/// Wireless adapters say on their own device which graphics card the picture
/// has to be on.
#[cfg(windows)]
#[test]
fn the_device_that_takes_over_the_picture_names_the_graphics_card() {
    let place = Place::new("the_device_that_takes_over_the_picture_names_the_graphics_card");
    let (started, headset, display) = with_headset(&place, "headset redirect", "panel");
    let redirect = started.device("mine-redirect");
    wait_until("the picture goes to the other device", || matches!(display.output(), HeadsetOutput::Virtual(_)));
    assert_eq!(display.graphics_card(), None);
    assert_eq!(started.ask(&headset, "graphics-card 7"), "error 0");
    wait_until("the headset's card counts while the other device names none", || display.graphics_card() == Some(7));
    let mut events = started.runtime.events().subscribe();
    assert_eq!(started.ask(&redirect, "graphics-card 4294967298"), "error 0");
    wait_until("its own card counts", || display.graphics_card() == Some(4_294_967_298));
    wait_until("everybody is told", || matches!(events.try_recv(), Ok(RuntimeEvent::DisplayChanged { device }) if device == headset.id()));
    // What else changes about the headset leaves the card as it is.
    started.ask(&headset, "edid 4660");
    wait_until("the headset was looked at again", || display.geometry().edid == Some(EdidId { vendor: 4660, product: 4660 }));
    assert_eq!(display.graphics_card(), Some(4_294_967_298));
}

/// Drivers of smaller makers leave things out that others say, or get them wrong.
#[test]
fn a_headset_whose_driver_says_little_works_all_the_same() {
    let place = Place::new("a_headset_whose_driver_says_little_works_all_the_same");
    place.install("mine", "");
    let started = place.start();
    started.set("mine", "devices", "headset");
    started.set("mine", "display", "panel");
    started.set("mine", "rates", "wrong");
    started.run("mine");
    let headset = started.device("mine-headset");
    wait_until("the headset has a display", || headset.display().is_some());
    let display = headset.display().unwrap();
    assert_eq!(display.geometry().refresh_hz, 90.0);
    // What the panel does counts, as soon as somebody knows.
    display.runs_at(72.0, &[72.0]);
    wait_until("the real rate is known", || display.geometry().refresh_hz == 72.0);

    // A lens correction that was never written returns nothing but zeros.
    started.ask(&headset, "lens 0");
    let point = |at| display.geometry().eyes[1].distortion.at(at);
    wait_until("the picture is shown as it is", || {
        let point = point([0.5, 0.25]);
        [point.red, point.green, point.blue] == [[0.5, 0.25]; 3]
    });
    assert_eq!(started.status("mine").state, DriverState::Running);
}

#[test]
fn a_headset_without_a_display_is_reported() {
    let place = Place::new("a_headset_without_a_display_is_reported");
    place.install("mine", "");
    let started = place.start();
    started.set("mine", "devices", "headset");
    started.set("mine", "display", "none");
    started.run("mine");
    let headset = started.device("mine-headset");
    wait_until("it's reported", || started.status("mine").message.contains("has no display that OpenVRX can use"));
    assert!(headset.display().is_none());
    assert_eq!(started.status("mine").state, DriverState::Running);
}

#[cfg(windows)]
#[test]
fn a_display_is_taken_away_before_its_driver_ends() {
    let place = Place::new("a_display_is_taken_away_before_its_driver_ends");
    let (started, headset, display) = with_headset(&place, "headset", "direct");
    let HeadsetOutput::DriverDirect(direct) = display.output() else { panic!("the driver's component wasn't found") };
    let id = headset.id();
    let frames = Arc::new(AtomicU32::new(0));
    let compositor = {
        // It shows pictures without a break until the display is gone.
        let (direct, frames) = (Arc::clone(&direct), Arc::clone(&frames));
        std::thread::spawn(move || {
            while headset.display().is_some() {
                direct.submit_layer([layer(1), layer(2)]);
                direct.present(0);
                frames.fetch_add(1, Ordering::SeqCst);
            }
            // It may go on for a moment with what it had.
            for _ in 0..1000 {
                direct.present(0);
            }
        })
    };
    wait_until("pictures are shown", || frames.load(Ordering::SeqCst) > 100);
    let mut events = started.runtime.events().subscribe();
    assert!(started.runtime.remove_provider("mine"));
    compositor.join().unwrap();
    wait_until("everybody is told", || matches!(events.try_recv(), Ok(RuntimeEvent::DisplayChanged { device }) if device == id));
    assert_eq!(started.status("mine").message, "it isn't running");
    // The library is gone, and whoever still has the objects can use them.
    assert_eq!(direct.create_textures(77, DESC), None);
    assert_eq!(direct.frame_timing(), DriverFrameTiming::default());
    assert_eq!(display.geometry().recommended_size, [1200, 1300]);
}
