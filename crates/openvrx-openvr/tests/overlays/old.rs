//! Versions that programs of the past use, and methods that only they have.

use openvrx_openvr::abi::slots;

use super::*;

fn versions() -> impl Iterator<Item = String> {
    (7..=29).map(|number| format!("IVROverlay_{number:03}")).filter(|name| slots::methods(name).is_some())
}

/// What every program does, with the tables of every version.
#[test]
fn every_version_shows_an_overlay() {
    let test = TestRuntime::start();
    let library = Library::load();
    let game = library.start(OVERLAY).expect("VR starts");
    let mut count = 0;
    for name in versions() {
        let overlays = Overlays(if count % 2 == 0 { game.table(&name) } else { game.object(&name) });
        let key = format!("by {name}");
        let overlay = overlays.create(&key);
        assert_eq!(overlays.find(&key), (0, overlay), "{name}");
        let pixels = [255u8; 4 * 2];
        assert_eq!(call!(overlays.0, SetOverlayRaw(overlay, pixels.as_ptr(), 2u32, 1u32, 4u32) -> i32), 0, "{name}");
        assert_eq!(call!(overlays.0, SetOverlayWidthInMeters(overlay, 1.5f32) -> i32), 0, "{name}");
        assert_eq!(call!(overlays.0, SetOverlayTransformAbsolute(overlay, 1i32, &crate::places::at(0.0, 1.0, -2.0)) -> i32), 0, "{name}");
        overlays.show(overlay);
        let state = record(&test, &key).state;
        assert!(state.visible && state.width_m == 1.5, "{name}: {state:?}");
        wait_until("it is drawn", || record(&test, &key).image.is_some());
        assert_eq!(call!(overlays.0, HideOverlay(overlay) -> i32), 0, "{name}");
        assert!(!record(&test, &key).state.visible, "{name}");
        assert_eq!(call!(overlays.0, DestroyOverlay(overlay) -> i32), 0, "{name}");
        count += 1;
    }
    assert!(count >= 20, "only {count} versions were tried");
}

/// The first versions have no size in `PollNextOverlayEvent`.
#[test]
fn events_have_the_size_of_their_version() {
    let _test = TestRuntime::start();
    let library = Library::load();
    let game = library.start(OVERLAY).expect("VR starts");
    let overlay = Overlays::of(&game).create("shown");
    let next = |old: &Interface, show: bool| {
        if show {
            assert_eq!(call!(old, ShowOverlay(overlay) -> i32), 0);
        } else {
            assert_eq!(call!(old, HideOverlay(overlay) -> i32), 0);
        }
        let mut memory = [0xEEu8; 80];
        wait_until("the event comes", || {
            memory = [0xEE; 80];
            let there = call!(old, PollNextOverlayEvent(overlay, memory.as_mut_ptr()) -> bool);
            there && u32::from_le_bytes(memory[..4].try_into().unwrap()) == if show { 500 } else { 501 }
        });
        memory.iter().rposition(|byte| *byte != 0xEE).unwrap() + 1
    };
    assert_eq!(next(&game.table("IVROverlay_007"), true), 40);
    assert_eq!(next(&game.object("IVROverlay_007"), false), 40);
}

#[test]
fn what_openvrx_cannot_do_is_refused() {
    let _test = TestRuntime::start();
    let library = Library::load();
    let game = library.start(OVERLAY).expect("VR starts");
    let overlay = Overlays::of(&game).create("old");
    let mut place = Matrix34::IDENTITY;
    let spot = Vector2([0.5, 0.5]);
    let mut tried = std::collections::BTreeSet::new();
    for name in versions() {
        let old = game.table(&name);
        let mut check = |method: &'static str, expected: i32, code: &dyn Fn() -> i32| {
            if old.has(method) {
                assert_eq!(code(), expected, "{name}: {method}");
                tried.insert(method);
            }
        };
        check("SetOverlayTransformOverlayRelative", 23, &|| {
            call!(old, SetOverlayTransformOverlayRelative(overlay, overlay, &Matrix34::IDENTITY) -> i32)
        });
        check("SetGamepadFocusOverlay", 23, &|| call!(old, SetGamepadFocusOverlay(overlay) -> i32));
        check("SetOverlayNeighbor", 23, &|| call!(old, SetOverlayNeighbor(0i32, overlay, overlay) -> i32));
        check("MoveGamepadFocusToNeighbor", 23, &|| call!(old, MoveGamepadFocusToNeighbor(0i32, overlay) -> i32));
        check("SetOverlayDualAnalogTransform", 12, &|| call!(old, SetOverlayDualAnalogTransform(overlay, 0i32, &spot, 0.1f32) -> i32));
        check("SetOverlayAutoCurveDistanceRangeInMeters", 23, &|| {
            call!(old, SetOverlayAutoCurveDistanceRangeInMeters(overlay, 1.0f32, 2.0f32) -> i32)
        });
        // Nobody but the program itself may draw.
        check("SetOverlayRenderingPid", 23, &|| call!(old, SetOverlayRenderingPid(overlay, 4u32) -> i32));
        if old.has("GetGamepadFocusOverlay") {
            assert_eq!(call!(old, GetGamepadFocusOverlay() -> u64), 0);
        }
        if old.has("HandleControllerOverlayInteractionAsMouse") {
            assert!(!call!(old, HandleControllerOverlayInteractionAsMouse(overlay, 1u32) -> bool));
        }
        if old.has("SetHighQualityOverlay") {
            assert_eq!(call!(old, SetHighQualityOverlay(99u64) -> i32), 11);
            assert_eq!(call!(old, SetHighQualityOverlay(overlay) -> i32), 0);
            assert_eq!(call!(old, GetHighQualityOverlay() -> u64), overlay);
            tried.insert("SetHighQualityOverlay");
        }
        if old.has("GetOverlayTransformTrackedDeviceComponent") {
            let (mut device, mut part) = (9u32, [1u8; 8]);
            let code = call!(old, GetOverlayTransformTrackedDeviceComponent(overlay, &mut device, part.as_mut_ptr(), 8u32) -> i32);
            assert_eq!((code, device, part), (18, 9, [1; 8]));
        }
        if old.has("GetOverlayTransformOverlayRelative") {
            let mut parent = 9u64;
            assert_eq!(call!(old, GetOverlayTransformOverlayRelative(overlay, &mut parent, &mut place) -> i32), 18);
            assert_eq!(parent, 9);
        }
        assert_eq!(call!(old, SetOverlayTextureColorSpace(overlay, 2i32) -> i32), 0);
        let mut space = 9i32;
        assert_eq!((call!(old, GetOverlayTextureColorSpace(overlay, &mut space) -> i32), space), (0, 2));
        if old.has("SetOverlayRenderingPid") {
            assert_eq!(call!(old, SetOverlayRenderingPid(overlay, std::process::id()) -> i32), 0);
            assert_eq!(call!(old, GetOverlayRenderingPid(overlay) -> u32), std::process::id());
        }
    }
    assert_eq!(tried.len(), 8, "{tried:?}");
}
