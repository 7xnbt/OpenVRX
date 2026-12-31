//! The camera of a headset whose driver has one.
#![cfg(any(windows, target_os = "linux"))]

mod common;

use std::sync::{Arc, Mutex, PoisonError};

use common::{wait_until, Place, Started};
use glam::Vec3;
use openvrx_core::camera::{CameraFeed, CameraFrame, CameraState, FrameLayout, StreamRequest};
use openvrx_core::registry::DeviceEntry;

/// Block queues belong to the whole process: a camera takes the pictures of
/// another test's queue if its own driver has none.  So those tests take turns.
static QUEUES: Mutex<()> = Mutex::new(());

/// A driver whose headset has the test camera, or none.
fn with_camera(place: &Place, camera: &str) -> (Started, Arc<DeviceEntry>, Arc<CameraFeed>) {
    // For a look with `--nocapture`; the first test sets it for all.
    let _ = tracing_subscriber::fmt().with_test_writer().with_ansi(false).try_init();
    place.install("mine", "");
    let started = place.start();
    started.set("mine", "devices", "headset");
    started.set("mine", "display", "panel");
    started.set("mine", "camera", camera);
    // How long pictures are on their way, as `lighthouse` has it: 60 ms.
    started.set("mine", "cameraFrameCaptureOffsetTime", -0.06f32);
    started.run("mine");
    let headset = started.device("mine-headset");
    let feed = Arc::clone(started.runtime.registry().camera());
    (started, headset, feed)
}

#[test]
fn pictures_come_only_while_somebody_wants_them() {
    let place = Place::new("pictures_come_only_while_somebody_wants_them");
    let (started, headset, feed) = with_camera(&place, "rgb24");
    wait_until("the camera is known", || feed.state() == CameraState::Idle);
    assert!(headset.descriptor().interfaces.contains(&"IVRCameraComponent_003".to_owned()));
    assert_eq!(started.ask(&headset, "camera"), "", "nothing is started before it is wanted");

    feed.set_allowed(true, StreamRequest { frame_rate: 30, auto_exposure: false });
    assert!(feed.toggle());
    wait_until("pictures come", || feed.latest().is_some_and(|frame| frame.sequence >= 3));
    assert!(matches!(feed.state(), CameraState::Streaming { ref format, .. } if format == "RGB24"), "{:?}", feed.state());
    let frame = feed.latest().unwrap();
    assert_eq!(frame.size, [4, 2]);
    // Left red, right blue, and the first pixel counts.
    assert_eq!(&frame.rgba[4..8], &[200, 0, 0, 255]);
    assert_eq!(&frame.rgba[8..12], &[0, 0, 200, 255]);
    assert_eq!(frame.rgba[1] as u32, frame.sequence.min(255));

    let info = feed.info().unwrap();
    assert_eq!(info.layout, FrameLayout::Mono, "the driver doesn't say that there are two");
    let lens = info.lens[0].expect("the lens is known");
    assert_eq!((lens.focal, lens.center), ([0.25, 0.5], [0.25, 0.5]), "the whole 4 × 2 picture is one camera");

    let calls = started.ask(&headset, "camera");
    assert!(calls.contains("buffers 2 of 24, all there"), "{calls}");
    assert!(calls.contains("frame rate 30 30") && calls.contains("auto exposure false") && calls.contains("start"), "{calls}");
    assert!(!calls.contains("release of nothing"), "{calls}");

    assert!(!feed.toggle());
    wait_until("the camera stops", || feed.state() == CameraState::Idle);
    assert!(feed.latest().is_none(), "an old picture is forgotten");
    assert!(started.ask(&headset, "camera").contains("stop"));
}

#[test]
fn pictures_may_come_through_a_block_queue_that_is_read_only_while_they_are_wanted() {
    let _turn = QUEUES.lock().unwrap_or_else(PoisonError::into_inner);
    let place = Place::new("pictures_may_come_through_a_block_queue");
    let (started, headset, feed) = with_camera(&place, "queue");
    wait_until("the camera is known", || feed.state() == CameraState::Idle);
    assert!(started.ask(&headset, "camera").contains("queue made, error 0"));

    // The driver's own automatic exposure is left alone.
    feed.set_allowed(true, StreamRequest { frame_rate: 0, auto_exposure: true });
    assert!(feed.toggle());
    wait_until("pictures come", || feed.latest().is_some_and(|frame| frame.sequence >= 3));
    assert!(matches!(feed.state(), CameraState::Streaming { ref format, .. } if format == "RGB24"), "{:?}", feed.state());
    let frame = feed.latest().unwrap();
    assert_eq!(frame.size, [4, 2]);
    assert_eq!(&frame.rgba[4..8], &[200, 0, 0, 255]);
    assert_eq!(&frame.rgba[8..12], &[0, 0, 200, 255]);
    let calls = started.ask(&headset, "camera");
    assert!(!calls.contains("nobody reads") && !calls.contains("auto exposure") && !calls.contains("frame rate"), "{calls}");

    assert!(!feed.toggle());
    wait_until("the camera stops", || feed.state() == CameraState::Idle);
}

#[test]
fn a_camera_whose_pictures_cannot_be_shown_says_why() {
    let _turn = QUEUES.lock().unwrap_or_else(PoisonError::into_inner);
    let place = Place::new("a_camera_whose_pictures_cannot_be_shown_says_why");
    let (started, headset, feed) = with_camera(&place, "empty");
    feed.set_allowed(true, StreamRequest::default());
    assert!(feed.toggle());
    wait_until("the user is told", || matches!(feed.state(), CameraState::Failed(_)));
    let CameraState::Failed(why) = feed.state() else { panic!("{:?}", feed.state()) };
    assert_eq!(why, "the camera's picture can't be shown: it has no pixels");
    assert!(feed.latest().is_none());

    // They would be the same after another start, so it goes on running.
    std::thread::sleep(std::time::Duration::from_secs(7));
    let calls = started.ask(&headset, "camera");
    assert!(calls.matches("start").count() == 1 && !calls.contains("stop"), "{calls}");

    // A picture that can be shown after all is shown.
    started.ask(&headset, "camera-pixels");
    wait_until("pictures come", || matches!(feed.state(), CameraState::Streaming { .. }) && feed.latest().is_some());
}

#[test]
fn a_camera_whose_pictures_come_late_and_unusable_says_so() {
    let _turn = QUEUES.lock().unwrap_or_else(PoisonError::into_inner);
    let place = Place::new("a_camera_whose_pictures_come_late_and_unusable_says_so");
    let (started, headset, feed) = with_camera(&place, "silent");
    feed.set_allowed(true, StreamRequest::default());
    assert!(feed.toggle());
    let told = |text: &str| matches!(feed.state(), CameraState::Failed(why) if why.contains(text));
    wait_until("the user is told that none come", || told("sends no pictures"));
    started.ask(&headset, "camera-empty");
    wait_until("the user is told what is wrong with them", || told("has no pixels"));
    started.ask(&headset, "camera-pixels");
    wait_until("pictures come", || feed.latest().is_some());
}

#[test]
fn a_camera_that_runs_without_pictures_is_started_again() {
    let _turn = QUEUES.lock().unwrap_or_else(PoisonError::into_inner);
    let place = Place::new("a_camera_that_runs_without_pictures");
    let (started, headset, feed) = with_camera(&place, "stuck");
    feed.set_allowed(true, StreamRequest::default());
    assert!(feed.toggle());
    let told = |state: &CameraState| matches!(state, CameraState::Failed(why) if why.contains("sends no pictures"));
    wait_until("the user is told", || told(&feed.state()));
    // Nobody touches anything in OpenVRX.
    wait_until("pictures come", || {
        let state = feed.state();
        assert!(told(&state) || matches!(state, CameraState::Streaming { .. }), "the reason stays until it works: {state:?}");
        feed.latest().is_some()
    });
    let calls = started.ask(&headset, "camera");
    let calls: Vec<_> = calls.lines().filter(|call| ["start", "stop"].contains(call)).collect();
    assert_eq!(calls, ["start", "stop", "start"]);
}

#[test]
fn a_headset_without_a_camera_has_none() {
    let place = Place::new("a_headset_without_a_camera_has_none");
    let (_started, headset, feed) = with_camera(&place, "");
    feed.set_allowed(true, StreamRequest::default());
    feed.toggle();
    std::thread::sleep(std::time::Duration::from_millis(300));
    assert_eq!(feed.state(), CameraState::Missing);
    assert!(feed.latest().is_none());
    assert!(!headset.descriptor().interfaces.iter().any(|name| name.contains("Camera")));
    let reason = feed.absent_reason().expect("the user is told why");
    assert!(reason.contains("(mine) offers no camera"), "{reason}");
}

#[test]
fn a_camera_like_the_vives_is_offered_with_the_settings_steamvr_has_built_in() {
    let place = Place::new("a_camera_like_the_vives_is_offered");
    let (started, headset, feed) = with_camera(&place, "lighthouse");
    wait_until("the camera is known", || feed.state() == CameraState::Idle);
    assert_eq!(feed.absent_reason(), None);
    let calls = started.ask(&headset, "camera");
    assert!(calls.contains("trackedCamera true (error 0)"), "{calls}");

    feed.set_allowed(true, StreamRequest::default());
    assert!(feed.toggle());
    wait_until("pictures come", || feed.latest().is_some_and(|frame| frame.sequence >= 2));
    let calls = started.ask(&headset, "camera");
    assert!(!calls.contains("format set to"), "the driver's own format is kept when it can be shown: {calls}");
    assert!(!feed.toggle());
    wait_until("the camera stops", || feed.state() == CameraState::Idle);
}

#[test]
fn the_stream_ends_before_the_driver_stops() {
    let place = Place::new("the_stream_ends_before_the_driver_stops");
    let (started, headset, feed) = with_camera(&place, "rgb24");
    feed.set_allowed(true, StreamRequest::default());
    feed.toggle();
    wait_until("pictures come", || feed.latest().is_some());
    let calls = started.ask(&headset, "camera");
    drop(started);
    assert!(calls.contains("start"), "{calls}");
    assert_eq!(feed.state(), CameraState::Missing, "the camera is gone with its driver");
    assert!(feed.latest().is_none());
}

/// Turn the camera on and wait for a picture.  That is there a moment before
/// the camera says that it runs.
#[track_caller]
fn picture(started: &Started, headset: &DeviceEntry, feed: &CameraFeed) -> Arc<CameraFrame> {
    feed.set_allowed(true, StreamRequest::default());
    assert!(feed.toggle());
    wait_until("a picture comes", || {
        assert!(!matches!(feed.state(), CameraState::Failed(_)), "{:?}: {}", feed.state(), started.ask(headset, "camera"));
        feed.latest().is_some() && matches!(feed.state(), CameraState::Streaming { .. })
    });
    feed.latest().unwrap()
}

/// Save a picture to look at, if `OVX_CAMERA_PICTURES` names a folder.
fn save(name: &str, frame: &CameraFrame) {
    let Some(folder) = std::env::var_os("OVX_CAMERA_PICTURES") else { return };
    let picture = image::RgbaImage::from_raw(frame.size[0], frame.size[1], frame.rgba.clone()).unwrap();
    picture.save(std::path::Path::new(&folder).join(format!("{name}.png"))).unwrap();
}

/// What a camera sees in a direction from the head, `None` outside of its
/// picture.
fn seen(feed: &CameraFeed, frame: &CameraFrame, camera: usize, direction: Vec3) -> Option<[u8; 3]> {
    let info = feed.info().unwrap();
    let to_head = info.to_head[camera].expect("the camera's place is known");
    let at = info.lens[camera].expect("the lens is known").project(to_head.inverse().transform_vector3(direction))?;
    if at.iter().any(|v| !(0.0..1.0).contains(v)) {
        return None;
    }
    let [u0, v0, u1, v1] = info.layout.part(camera);
    let pixel = |low: f32, high: f32, at: f32, size: u32| ((low + (high - low) * at) * size as f32) as usize;
    let (x, y) = (pixel(u0, u1, at[0], frame.size[0]), pixel(v0, v1, at[1], frame.size[1]));
    let start = (y * frame.size[0] as usize + x) * 4;
    Some([frame.rgba[start], frame.rgba[start + 1], frame.rgba[start + 2]])
}

/// The driver's camera sees white lines at every quarter to the sides and up,
/// blue on the left, red on the right and more green above: check them all
/// where the lens says they are.
#[track_caller]
fn check_scene(feed: &CameraFeed, frame: &CameraFrame, camera: usize, at_least: usize) {
    let mut checked = 0;
    for step_x in -10..=10 {
        for step_y in -10..=10 {
            let (x, y) = (step_x as f32 * 0.125, step_y as f32 * 0.125);
            let Some([r, g, b]) = seen(feed, frame, camera, Vec3::new(x, y, -1.0)) else { continue };
            let told = format!("camera {camera} sees {:?} at {x}, {y}", [r, g, b]);
            if step_x % 2 == 0 || step_y % 2 == 0 {
                // Colours are half as fine as brightness.
                assert!(r > 180 && g > 180 && b > 180, "{told}, not a line");
            } else {
                assert!(if x > 0.0 { r > b + 60 } else { b > r + 60 }, "{told}, the wrong side");
                assert!((g > 80) == (y > 0.0), "{told}, upside down");
            }
            checked += 1;
        }
    }
    assert!(checked >= at_least, "only {checked} directions are in the picture");
}

#[test]
fn the_camera_of_a_vive_shows_what_is_there() {
    let _turn = QUEUES.lock().unwrap_or_else(PoisonError::into_inner);
    let place = Place::new("the_camera_of_a_vive_shows_what_is_there");
    let before = std::env::current_dir().unwrap();
    let (started, headset, feed) = with_camera(&place, "vive");
    assert_eq!(std::env::current_dir().unwrap(), before, "OpenVRX is back in its own folder");
    let frame = picture(&started, &headset, &feed);
    save("vive-raw", &frame);
    assert_eq!(frame.size, [612, 460]);
    assert!(matches!(feed.state(), CameraState::Streaming { ref format, .. } if format == "NV12"), "{:?}", feed.state());
    assert_eq!(feed.info().unwrap().layout, FrameLayout::Mono);
    check_scene(&feed, &frame, 0, 300);
    // The driver files no moment, but its settings say how long a picture is
    // on its way.  The arrivals may be evened out by a few milliseconds.
    wait_until("the head is known for a picture", || feed.latest().is_some_and(|frame| frame.heads.is_some()));
    let frame = feed.latest().unwrap();
    let ago_ms = (frame.received_ns - frame.taken_ns) as f64 / 1e6;
    assert!((45.0..75.0).contains(&ago_ms), "{ago_ms}");
    let calls = started.ask(&headset, "camera");
    assert!(calls.contains("queue of 422496 made, error 0") && !calls.contains("isn't found"), "{calls}");
    assert!(!feed.toggle());
    wait_until("the camera stops", || feed.state() == CameraState::Idle);
    assert!(started.ask(&headset, "camera").contains("stop"));
}

#[test]
fn what_was_learned_about_a_camera_counts_more_than_its_drivers_settings() {
    let _turn = QUEUES.lock().unwrap_or_else(PoisonError::into_inner);
    let place = Place::new("what_was_learned_about_a_camera_counts");
    place.install("mine", "");
    let started = place.start();
    for (key, value) in [("devices", "headset"), ("display", "panel"), ("camera", "vive")] {
        started.set("mine", key, value);
    }
    started.set("mine", "cameraFrameCaptureOffsetTime", -0.06f32);
    // As the last run left it.
    started.host.set_setting("openvrx_camera", "mine Test Headset delay_ms 2", 90.0f32.into()).unwrap();
    started.run("mine");
    let headset = started.device("mine-headset");
    assert_eq!(headset.descriptor().model, "Test Headset");
    let feed = Arc::clone(started.runtime.registry().camera());
    let frame = picture(&started, &headset, &feed);
    let ago_ms = (frame.received_ns - frame.taken_ns) as f64 / 1e6;
    assert!((75.0..105.0).contains(&ago_ms), "{ago_ms}");
}

#[test]
fn both_cameras_of_an_index_show_what_is_there_without_distortion() {
    let _turn = QUEUES.lock().unwrap_or_else(PoisonError::into_inner);
    let place = Place::new("both_cameras_of_an_index_show_what_is_there");
    let (started, headset, feed) = with_camera(&place, "index");
    let frame = picture(&started, &headset, &feed);
    save("index-raw", &frame);
    assert_eq!(frame.size, [1920, 960], "everything the camera sends");
    let info = feed.info().unwrap();
    assert_eq!(info.layout, FrameLayout::LeftRight);
    assert!(info.lens[0] != info.lens[1], "each camera has its own");
    for camera in [0, 1] {
        check_scene(&feed, &frame, camera, 300);
    }
    // The driver says that each was taken 25 ms before it wrote it down.
    wait_until("what the driver says counts", || {
        let frame = feed.latest().unwrap();
        (25.0..35.0).contains(&((frame.received_ns - frame.taken_ns) as f64 / 1e6))
    });
    wait_until("the head is known for a picture", || feed.latest().is_some_and(|frame| frame.heads.is_some()));
    let [first, last] = feed.latest().unwrap().heads.unwrap();
    assert_eq!((first.position, first.orientation), (last.position, last.orientation), "it says nothing about the rows");
    assert!((first.position - Vec3::new(0.0, 1.7, 0.0)).length() < 1e-4, "{:?}", first.position);
}

#[test]
fn what_the_queue_says_about_its_pictures_counts_more_than_the_camera() {
    let _turn = QUEUES.lock().unwrap_or_else(PoisonError::into_inner);
    let place = Place::new("what_the_queue_says_about_its_pictures_counts");
    // The camera says JPEG; the driver has unpacked it.
    let (started, headset, feed) = with_camera(&place, "index-jpeg");
    let frame = picture(&started, &headset, &feed);
    assert!(matches!(feed.state(), CameraState::Streaming { ref format, .. } if format == "RGBX32"), "{:?}", feed.state());
    check_scene(&feed, &frame, 1, 300);
}

#[test]
fn an_old_picture_is_not_shown_when_the_camera_is_turned_on_again() {
    let _turn = QUEUES.lock().unwrap_or_else(PoisonError::into_inner);
    let place = Place::new("an_old_picture_is_not_shown");
    let (started, headset, feed) = with_camera(&place, "vive");
    picture(&started, &headset, &feed);
    assert!(!feed.toggle());
    wait_until("the camera stops", || feed.state() == CameraState::Idle);

    // Its queue still has the last pictures, and the camera takes a while.
    started.ask(&headset, "camera-delay 1500");
    assert!(feed.toggle());
    wait_until("it starts", || started.ask(&headset, "camera").matches("start").count() > 0);
    let start = std::time::Instant::now();
    while start.elapsed() < std::time::Duration::from_millis(700) {
        assert!(feed.latest().is_none() && !matches!(feed.state(), CameraState::Streaming { .. }), "{:?}", feed.state());
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    wait_until("a new picture comes", || feed.latest().is_some());
}

#[test]
fn a_camera_that_another_program_has_is_tried_again() {
    let _turn = QUEUES.lock().unwrap_or_else(PoisonError::into_inner);
    let place = Place::new("a_camera_that_another_program_has_is_tried_again");
    let (started, headset, feed) = with_camera(&place, "vive");
    started.ask(&headset, "camera-busy 1");
    feed.set_allowed(true, StreamRequest::default());
    assert!(feed.toggle());
    wait_until("the user is told", || matches!(feed.state(), CameraState::Failed(why) if why.contains("Another program")));
    // The other program ends.  Nobody touches anything in OpenVRX.
    started.ask(&headset, "camera-busy 0");
    wait_until("pictures come", || feed.latest().is_some());
}

#[test]
fn a_failure_is_forgotten_when_nobody_wants_the_camera() {
    let _turn = QUEUES.lock().unwrap_or_else(PoisonError::into_inner);
    let place = Place::new("a_failure_is_forgotten_when_nobody_wants_the_camera");
    let (started, headset, feed) = with_camera(&place, "vive");
    started.ask(&headset, "camera-busy 1");
    feed.set_allowed(true, StreamRequest::default());
    let failed = || matches!(feed.state(), CameraState::Failed(_));
    assert!(feed.toggle());
    wait_until("the user is told", failed);
    assert!(!feed.toggle());
    wait_until("the camera is only off", || feed.state() == CameraState::Idle);
    // The same when the settings forbid it.
    assert!(feed.toggle());
    wait_until("the user is told again", failed);
    feed.set_allowed(false, StreamRequest::default());
    wait_until("the camera is only off again", || feed.state() == CameraState::Idle);
}

#[test]
fn a_camera_its_driver_keeps_off_is_not_blamed_on_its_pictures() {
    let _turn = QUEUES.lock().unwrap_or_else(PoisonError::into_inner);
    let place = Place::new("a_camera_its_driver_keeps_off");
    place.install("mine", "");
    let started = place.start();
    started.host.set_setting("camera", "enableCamera", false.into()).unwrap();
    for (key, value) in [("devices", "headset"), ("display", "panel"), ("camera", "vive")] {
        started.set("mine", key, value);
    }
    started.run("mine");
    started.device("mine-headset");
    let feed = Arc::clone(started.runtime.registry().camera());
    feed.set_allowed(true, StreamRequest::default());
    assert!(feed.toggle());
    wait_until("the user is told", || matches!(feed.state(), CameraState::Failed(why) if why == "the headset's driver keeps the camera off"));
}
