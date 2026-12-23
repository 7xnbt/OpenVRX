//! Tests of the module above.

use std::time::Duration;

use super::*;

#[test]
fn series_are_even_in_time_however_often_devices_are_polled() {
    // One sample per second for 5 s, then 30 per second for 2 s; the
    // speed is the time itself.
    let start = Instant::now();
    let times = (0..5).map(|i| i as f32).chain((0..=60).map(|i| 5.0 + i as f32 / 30.0));
    let samples =
        times.map(|t| Sample { at: start + Duration::from_secs_f32(t), pos: [0.0; 3], speed: t, confidence: 1.0, jitter_mm: None }).collect();
    let history = History { samples, ..Default::default() };
    let series = history.series(10.0, |s| s.speed);
    assert_eq!(series.len(), SERIES_LEN);
    for (i, v) in series.iter().enumerate() {
        // The chart covers the 10 s up to the last sample, at 7 s.
        let t = -3.0 + 10.0 * i as f32 / (SERIES_LEN - 1) as f32;
        if t < -0.01 {
            assert!(v.is_nan(), "{v} at {t} s, before the first sample");
        } else if t > 0.01 {
            assert!((v - t).abs() < 1e-3, "{v} at {t} s");
        }
    }
    assert_eq!(series.last(), Some(&7.0));
}

#[test]
fn console_answers_go_below_their_command() {
    let mut model = Model::default();
    let ask = |model: &mut Model, line: &str| {
        model.console_line(ConsoleKind::Input, line);
        model.console_pending += 1;
    };
    let shown = |model: &Model| model.console.iter().map(|l| l.text.clone()).collect::<Vec<_>>();
    ask(&mut model, "status");
    ask(&mut model, "devices");
    model.apply(Update::Console(Ok("running".into())));
    assert_eq!(shown(&model), ["status", "running", "devices"]);
    ask(&mut model, "nonsense");
    model.apply(Update::Console(Ok("six".into())));
    model.apply(Update::Console(Err("unknown command".into())));
    assert_eq!(shown(&model), ["status", "running", "devices", "six", "nonsense", "unknown command"]);
    assert_eq!(model.console_pending, 0);

    // The answer to a command that was cleared away still shows up.
    ask(&mut model, "bench");
    model.console.clear();
    model.apply(Update::Console(Ok("done".into())));
    assert_eq!(shown(&model), ["done"]);
}

#[test]
fn a_device_that_stays_on_after_turning_off_is_mentioned() {
    let mut model = Model::default();
    let mut controller = test_device(3, DeviceClass::Controller);
    controller.can_power_off = true;
    model.apply(Update::Devices(vec![controller.clone()], Instant::now()));
    let notices = model.apply(Update::Done(Task::TurnOff { device: 3, name: "Left controller".into() }, Ok(())));
    assert!(notices.iter().any(|n| n.title.contains("Turning off the left controller")), "{notices:?}");
    assert!(model.turning_off.is_turning(3));
    // Still on, but there is time.
    assert!(model.apply(Update::Devices(vec![controller.clone()], Instant::now())).is_empty());
    let later = Instant::now() + openvrx_ipc::turn_off::PATIENCE;
    let notices = model.apply(Update::Devices(vec![controller.clone()], later));
    assert!(notices.iter().any(|n| n.title.ends_with("is still on")), "{notices:?}");
    assert!(!model.turning_off.is_turning(3));

    // One that goes off is just off.
    model.apply(Update::Done(Task::TurnOff { device: 3, name: "Left controller".into() }, Ok(())));
    controller.connected = false;
    assert!(model.apply(Update::Devices(vec![controller], later)).is_empty());
    assert!(!model.turning_off.is_turning(3));
}

#[test]
fn the_line_of_this_app_is_not_taken_for_the_headsets() {
    let mut model = Model::default();
    let line = |by| Update::Event(RuntimeEvent::RoomDrawing { line: vec![[0.0, 0.0], [1.0, 0.0]], wrong: false, by });
    model.apply(line(Some(SetupPlace::Headset)));
    assert!(model.room_line.is_some());
    model.apply(line(Some(SetupPlace::Pc)));
    assert!(model.room_line.is_none());
    model.apply(line(None));
    assert!(model.room_line.is_some(), "somebody who doesn't say who they are");
    let status = RoomStatus { set_up_by: Some(SetupPlace::Headset), space: Some("lighthouse:7".into()), dashboard: true };
    model.apply(Update::Room(toml::to_string(&RoomSetup::default()).unwrap(), status.clone()));
    assert!(model.live.dashboard && model.room_status == status && model.room.is_some());
}
