//! The camera of a headset whose driver has one.
#![cfg(windows)]

mod common;

use std::sync::{Arc, Mutex, PoisonError};

use common::{wait_until, Place, Started};
use openvrx_core::camera::{CameraFeed, CameraState, FrameLayout, StreamRequest};
use openvrx_core::registry::DeviceEntry;

/// Block queues belong to the whole process: a camera takes the pictures of
/// another test's queue if its own driver has none.  So those tests take turns.
static QUEUES: Mutex<()> = Mutex::new(());

/// A driver whose headset has the test camera, or none.
fn with_camera(place: &Place, camera: &str) -> (Started, Arc<DeviceEntry>, Arc<CameraFeed>) {
    place.install("mine", "");
    let started = place.start();
    started.set("mine", "devices", "headset");
    started.set("mine", "display", "panel");
    started.set("mine", "camera", camera);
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
    let fov = info.fov[0].expect("the lens is known");
    assert_eq!((fov.left, fov.right, fov.up, fov.down), (-1.0, 3.0, 0.5, -0.5), "the whole 4 × 2 picture is one camera");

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
