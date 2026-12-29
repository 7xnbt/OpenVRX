//! Made-up headset trackers, for the tests and the pictures of the app and of
//! the dashboard.  No program asks for them.

use openvrx_core::device::DeviceClass;

use super::{
    HeadMovement, HeadsetTrackerCalibration, HeadsetTrackerDevice, HeadsetTrackerDisagreement, HeadsetTrackerState, HeadsetTrackerStatus, TrackedPart,
};

/// A headset tracker by the name of its state.
pub fn headset_tracker(name: &str) -> HeadsetTrackerStatus {
    let found = headset_trackers().into_iter().find(|(state, _)| *state == name);
    found.unwrap_or_else(|| panic!("there is no headset tracker {name}")).1
}

/// The headset tracker in every state it can be in, each with a name.
pub fn headset_trackers() -> Vec<(&'static str, HeadsetTrackerStatus)> {
    let device = |serial: &str, name: &str, class, connected| HeadsetTrackerDevice { serial: serial.into(), name: name.into(), class, connected };
    let devices = vec![
        device("LHR-00000001", "VIVE Tracker 3.0", DeviceClass::GenericTracker, true),
        device("LHR-00000002", "Sample Controller", DeviceClass::Controller, true),
        device("LHR-00000003", "A tracker with a remarkably long model name, third edition", DeviceClass::GenericTracker, false),
    ];
    let fresh = HeadsetTrackerStatus { devices, ..HeadsetTrackerStatus::default() };
    let calibration = HeadsetTrackerCalibration { headset_system: "sample".into(), error_mm: 1.7, error_degrees: 0.21, made_at: 1_800_000_000 };
    let calibrated = HeadsetTrackerStatus { device: Some("LHR-00000001".into()), calibration: Some(calibration), ..fresh.clone() };
    let on = |state| HeadsetTrackerStatus { state, enabled: true, ..calibrated.clone() };
    let apart = |mm, degrees| Some(HeadsetTrackerDisagreement { mm, degrees });
    let calibrating = |progress, missing: &[HeadMovement], waiting_for| HeadsetTrackerStatus {
        state: HeadsetTrackerState::Calibrating { progress, missing: missing.into(), waiting_for },
        enabled: true,
        device: Some("LHR-00000001".into()),
        ..fresh.clone()
    };
    let refusal = "The driver other_bridge already lines up the base stations with the headset. Turn that driver off first.";
    let problem = "The two don't move together: they are off by 48 mm and 6.2°. Fix the device to the headset so that it can't move.";
    vec![
        ("new", fresh.clone()),
        ("no-device", HeadsetTrackerStatus::default()),
        ("off", calibrated.clone()),
        ("needs-device", HeadsetTrackerStatus { state: HeadsetTrackerState::NeedsDevice, enabled: true, ..fresh.clone() }),
        ("calibrating", calibrating(0.6, &[HeadMovement::LookUpAndDown, HeadMovement::Tilt], None)),
        ("calibrating-enough", calibrating(1.0, &[], None)),
        ("calibrating-headset", calibrating(0.0, &HeadMovement::ALL, Some(TrackedPart::Headset))),
        ("calibrating-device", calibrating(0.3, &HeadMovement::ALL, Some(TrackedPart::Device))),
        ("failed", HeadsetTrackerStatus { problem: Some(problem.into()), ..calibrating(1.0, &[], None) }),
        ("lining-up", on(HeadsetTrackerState::LiningUp { waiting_for: None })),
        ("lining-up-headset", on(HeadsetTrackerState::LiningUp { waiting_for: Some(TrackedPart::Headset) })),
        ("lining-up-device", on(HeadsetTrackerState::LiningUp { waiting_for: Some(TrackedPart::Device) })),
        ("working", HeadsetTrackerStatus { disagreement: apart(2.4, 0.3), ..on(HeadsetTrackerState::Working) }),
        (
            "rough",
            HeadsetTrackerStatus {
                calibration: calibrated.calibration.clone().map(|made| HeadsetTrackerCalibration { error_mm: 27.4, error_degrees: 1.3, ..made }),
                disagreement: apart(19.0, 0.9),
                ..on(HeadsetTrackerState::Working)
            },
        ),
        ("loose", HeadsetTrackerStatus { problem: Some(problem.into()), disagreement: apart(63.0, 5.1), ..on(HeadsetTrackerState::Working) }),
        ("holding-headset", on(HeadsetTrackerState::Holding { lost: TrackedPart::Headset })),
        ("holding-device", on(HeadsetTrackerState::Holding { lost: TrackedPart::Device })),
        ("not-needed", HeadsetTrackerStatus { state: HeadsetTrackerState::NotNeeded, ..HeadsetTrackerStatus::default() }),
        (
            "other-driver",
            HeadsetTrackerStatus {
                refusal: Some(refusal.into()),
                enabled: false,
                ..on(HeadsetTrackerState::OtherDriver { driver: "other_bridge".into() })
            },
        ),
    ]
}
