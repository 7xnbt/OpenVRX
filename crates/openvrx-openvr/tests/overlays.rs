//! `IVROverlay` and what belongs to it, used as programs use it.

#[macro_use]
mod common;

#[path = "overlays/dashboard.rs"]
mod dashboard;
#[path = "overlays/graphics.rs"]
mod graphics;
#[path = "overlays/old.rs"]
mod old;
#[path = "overlays/pictures.rs"]
mod pictures;
#[path = "overlays/places.rs"]
mod places;
#[path = "overlays/screenshots.rs"]
mod screenshots;

use std::ffi::{c_char, CString};
use std::time::Duration;

use common::{text, written, Form, Game, Interface, Library, BACKGROUND, OVERLAY, SCENE};
use openvrx_compositor::headless::OverlayRecord;
use openvrx_ipc::session::{OverlayScroll, OverlayStereo};
use openvrx_openvr::types::{Event, Matrix34, TextureBounds, Vector2};
use openvrx_sessions::testing::{wait_until, TestRuntime};

pub const CURRENT: &str = "IVROverlay_028";

/// The interface with a few words less.
pub struct Overlays(pub Interface);

impl Overlays {
    pub fn of(game: &Game<'_>) -> Self {
        Self(game.object(CURRENT))
    }

    pub fn create(&self, key: &str) -> u64 {
        let (code, handle) = self.try_create(key, "A name");
        assert_eq!(code, 0, "{key}");
        assert_ne!(handle, 0);
        handle
    }

    pub fn try_create(&self, key: &str, name: &str) -> (i32, u64) {
        let (key, name) = (CString::new(key).unwrap(), CString::new(name).unwrap());
        let mut handle = 77u64;
        (call!(self.0, CreateOverlay(key.as_ptr(), name.as_ptr(), &mut handle) -> i32), handle)
    }

    pub fn find(&self, key: &str) -> (i32, u64) {
        let key = CString::new(key).unwrap();
        let mut handle = 77u64;
        (call!(self.0, FindOverlay(key.as_ptr(), &mut handle) -> i32), handle)
    }

    pub fn show(&self, overlay: u64) {
        assert_eq!(call!(self.0, ShowOverlay(overlay) -> i32), 0);
    }

    pub fn next_event(&self, overlay: u64) -> Option<Event> {
        let mut event = Event::default();
        call!(self.0, PollNextOverlayEvent(overlay, &mut event, size_of::<Event>() as u32) -> bool).then_some(event)
    }

    /// Its events until there is one of this kind.
    #[track_caller]
    pub fn wait_for(&self, overlay: u64, kind: u32) -> Event {
        let mut found = None;
        wait_until("the event comes", || {
            while let Some(event) = self.next_event(overlay) {
                if event.kind == kind {
                    found = Some(event);
                    return true;
                }
            }
            false
        });
        found.unwrap()
    }
}

/// What the compositor knows about the overlay with this key.
#[track_caller]
pub fn record(test: &TestRuntime, key: &str) -> OverlayRecord {
    let found = test.compositor.overlays().into_iter().find(|overlay| overlay.setup.key == key);
    found.unwrap_or_else(|| panic!("the compositor has no overlay {key}"))
}

/// One value that a getter writes.
macro_rules! get {
    ($overlays:expr, $method:ident($overlay:expr) -> $type:ty) => {{
        let mut value = <$type>::default();
        assert_eq!(call!($overlays.0, $method($overlay, &mut value) -> i32), 0, stringify!($method));
        value
    }};
}
pub(crate) use get;

#[test]
fn overlays_are_found_by_their_key() {
    let test = TestRuntime::start();
    let library = Library::load();
    let game = library.start(OVERLAY).expect("VR starts");
    let overlays = Overlays::of(&game);
    assert_eq!(overlays.find("my.overlay"), (10, 0));
    let overlay = overlays.create("my.overlay");
    assert_eq!(overlays.find("My.OVERLAY"), (0, overlay), "upper and lower case are the same");
    assert_eq!(overlays.try_create("MY.overlay", "Another"), (17, overlay), "the error comes with the overlay that has the key");
    assert_eq!(record(&test, "my.overlay").setup.name, "A name");

    // Text, and buffers that are too small for it.
    let mut buffer = [1u8; 64];
    let mut code = -1;
    let key = |buffer: &mut [u8], room: u32, code: &mut i32| call!(overlays.0, GetOverlayKey(overlay, buffer.as_mut_ptr(), room, code) -> u32);
    assert_eq!((key(&mut buffer, 64, &mut code), code, written(&buffer)), (11, 0, "my.overlay".into()));
    buffer = [1; 64];
    assert_eq!((key(&mut buffer, 5, &mut code), code, buffer[0], buffer[1]), (11, 0, 0, 1));
    assert_eq!(call!(overlays.0, GetOverlayName(overlay, buffer.as_mut_ptr(), 64u32, std::ptr::null_mut::<i32>()) -> u32), 7);
    assert_eq!(written(&buffer), "A name");
    assert_eq!(call!(overlays.0, GetOverlayName(5u64, buffer.as_mut_ptr(), 64u32, &mut code) -> u32), 0);
    assert_eq!(code, 11);

    // What can't be a key or a name.
    let long = "k".repeat(128);
    assert_eq!(overlays.try_create(&long, "A name").0, 15);
    assert_eq!(overlays.try_create("other", &long).0, 16);
    assert_eq!(overlays.try_create(&long[1..], &long[1..]).0, 0);
    let mut handle = 0u64;
    let nothing = std::ptr::null::<c_char>();
    assert_eq!(call!(overlays.0, CreateOverlay(nothing, nothing, &mut handle) -> i32), 20);
    assert_eq!(call!(overlays.0, FindOverlay(nothing, &mut handle) -> i32), 20);
    assert_eq!(call!(overlays.0, FindOverlay(c"my.overlay".as_ptr(), std::ptr::null_mut::<u64>()) -> i32), 20);
    assert_eq!(call!(overlays.0, SetOverlayName(overlay, nothing) -> i32), 20);
    assert_eq!(call!(overlays.0, SetOverlayName(overlay, CString::new(long).unwrap().as_ptr()) -> i32), 16);

    // One without a key, as SteamVR allows it.
    let nameless = overlays.create("");
    assert_eq!(overlays.find(""), (0, nameless));
    assert_eq!(overlays.try_create("", "Another"), (17, nameless));

    assert_eq!(call!(overlays.0, SetOverlayName(overlay, c"New".as_ptr()) -> i32), 0);
    call!(overlays.0, GetOverlayName(overlay, buffer.as_mut_ptr(), 64u32, &mut code) -> u32);
    assert_eq!((code, written(&buffer)), (0, "New".into()));
    assert_eq!(call!(overlays.0, DestroyOverlay(overlay) -> i32), 0);
    assert_eq!(call!(overlays.0, DestroyOverlay(overlay) -> i32), 11);
    assert_eq!(overlays.find("my.overlay"), (10, 0));
    assert!(!test.compositor.overlays().iter().any(|o| o.setup.key == "my.overlay"));
    drop(game);
    assert!(test.compositor.overlays().is_empty(), "they go away with the program");
}

#[test]
fn a_new_overlay_is_like_one_of_steamvr() {
    let _test = TestRuntime::start();
    let library = Library::load();
    let game = library.start(OVERLAY).expect("VR starts");
    let overlays = Overlays::of(&game);
    let overlay = overlays.create("fresh");
    assert_eq!(get!(overlays, GetOverlayFlags(overlay) -> u32), 0x2000_0000);
    assert_eq!(get!(overlays, GetOverlayAlpha(overlay) -> f32), 1.0);
    assert_eq!(get!(overlays, GetOverlayTexelAspect(overlay) -> f32), 1.0);
    assert_eq!(get!(overlays, GetOverlayWidthInMeters(overlay) -> f32), 1.0);
    assert_eq!(get!(overlays, GetOverlayCurvature(overlay) -> f32), 0.0);
    assert_eq!(get!(overlays, GetOverlayPreCurvePitch(overlay) -> f32), 0.0);
    assert_eq!(get!(overlays, GetOverlaySortOrder(overlay) -> u32), 0);
    assert_eq!(get!(overlays, GetOverlayTextureColorSpace(overlay) -> i32), 0);
    assert_eq!(get!(overlays, GetOverlayTransformType(overlay) -> i32), 0);
    assert_eq!(get!(overlays, GetOverlayInputMethod(overlay) -> i32), 0);
    assert_eq!(get!(overlays, GetOverlayMouseScale(overlay) -> Vector2), Vector2([1.0, 1.0]));
    assert_eq!(get!(overlays, GetOverlayTextureBounds(overlay) -> TextureBounds), TextureBounds::default());
    assert!(!call!(overlays.0, IsOverlayVisible(overlay) -> bool));
    assert_eq!(call!(overlays.0, GetOverlayRenderingPid(overlay) -> u32), std::process::id());
    let (mut red, mut green, mut blue) = (0f32, 0f32, 0f32);
    assert_eq!(call!(overlays.0, GetOverlayColor(overlay, &mut red, &mut green, &mut blue) -> i32), 0);
    assert_eq!([red, green, blue], [1.0; 3]);
    let (mut origin, mut place) = (7i32, Matrix34([[0.0; 4]; 3]));
    assert_eq!(call!(overlays.0, GetOverlayTransformAbsolute(overlay, &mut origin, &mut place) -> i32), 0);
    assert_eq!((origin, place), (1, Matrix34::IDENTITY));
    let (mut width, mut height) = (7u32, 7u32);
    assert_eq!(call!(overlays.0, GetOverlayTextureSize(overlay, &mut width, &mut height) -> i32), 11);
    assert_eq!(call!(overlays.0, GetOverlayImageData(overlay, std::ptr::null_mut::<u8>(), 0u32, &mut width, &mut height) -> i32), 24);
    assert_eq!((width, height), (7, 7));
}

#[test]
fn what_is_set_is_drawn_and_given_back() {
    let test = TestRuntime::start();
    let library = Library::load();
    let game = library.start(OVERLAY).expect("VR starts");
    let overlays = Overlays::of(&game);
    let overlay = overlays.create("looks");
    let state = || record(&test, "looks").state;
    let set = |code: i32| assert_eq!(code, 0);
    set(call!(overlays.0, SetOverlayColor(overlay, 0.5f32, 0.25f32, 2.0f32) -> i32));
    set(call!(overlays.0, SetOverlayAlpha(overlay, 0.75f32) -> i32));
    set(call!(overlays.0, SetOverlayTexelAspect(overlay, 2.0f32) -> i32));
    set(call!(overlays.0, SetOverlayWidthInMeters(overlay, 3.0f32) -> i32));
    set(call!(overlays.0, SetOverlayCurvature(overlay, 0.25f32) -> i32));
    set(call!(overlays.0, SetOverlayPreCurvePitch(overlay, 0.5f32) -> i32));
    let bounds = TextureBounds { u_min: 0.0, v_min: 1.0, u_max: 0.5, v_max: 0.0 };
    set(call!(overlays.0, SetOverlayTextureBounds(overlay, &bounds) -> i32));
    overlays.show(overlay);
    let drawn = state();
    assert!(drawn.visible && drawn.hidden_by_dashboard);
    assert_eq!((drawn.color, drawn.texel_aspect, drawn.width_m), ([0.5, 0.25, 2.0, 0.75], 2.0, 3.0));
    assert_eq!((drawn.curvature, drawn.pre_curve_pitch, drawn.bounds), (0.25, 0.5, [0.0, 1.0, 0.5, 0.0]));
    assert_eq!(get!(overlays, GetOverlayTextureBounds(overlay) -> TextureBounds), bounds);
    assert!(call!(overlays.0, IsOverlayVisible(overlay) -> bool));

    // SteamVR keeps any number.
    for value in [-1.0f32, 0.0, f32::NAN, 1.5] {
        set(call!(overlays.0, SetOverlayWidthInMeters(overlay, value) -> i32));
        set(call!(overlays.0, SetOverlayAlpha(overlay, value) -> i32));
        set(call!(overlays.0, SetOverlayCurvature(overlay, value) -> i32));
        let same = |got: f32| got.to_bits() == value.to_bits();
        assert!(same(get!(overlays, GetOverlayWidthInMeters(overlay) -> f32)), "{value}");
        assert!(same(get!(overlays, GetOverlayAlpha(overlay) -> f32)), "{value}");
        assert!(same(get!(overlays, GetOverlayCurvature(overlay) -> f32)), "{value}");
        assert_eq!(state().visible, value > 0.0, "what has no size isn't drawn");
    }
    let (shown, curvature) = (state().color[3], state().curvature);
    assert_eq!((shown, curvature), (1.0, 1.0));
    assert_eq!(call!(overlays.0, SetOverlayTexelAspect(overlay, 0.0f32) -> i32), 20);
    assert_eq!(call!(overlays.0, SetOverlayTexelAspect(overlay, -1.0f32) -> i32), 20);
    assert_eq!(get!(overlays, GetOverlayTexelAspect(overlay) -> f32), 2.0);

    set(call!(overlays.0, SetOverlaySortOrder(overlay, 5u32) -> i32));
    assert_eq!(get!(overlays, GetOverlaySortOrder(overlay) -> u32), 5);
    let next = overlays.create("above");
    set(call!(overlays.0, SetOverlaySortOrder(next, 6u32) -> i32));
    assert!(state().sort_order < record(&test, "above").state.sort_order);
    set(call!(overlays.0, HideOverlay(overlay) -> i32));
    assert!(!state().visible);

    // The wrong handle.
    assert_eq!(call!(overlays.0, SetOverlayAlpha(0u64, 1.0f32) -> i32), 11);
    assert_eq!(call!(overlays.0, SetOverlayAlpha(overlay + 100, 1.0f32) -> i32), 11);
    assert_eq!(call!(overlays.0, GetOverlayAlpha(overlay, std::ptr::null_mut::<f32>()) -> i32), 20);
}

#[test]
fn flags_have_their_meaning_in_every_version() {
    let test = TestRuntime::start();
    let library = Library::load();
    let game = library.start(OVERLAY).expect("VR starts");
    let overlays = Overlays::of(&game);
    let overlay = overlays.create("flags");
    for (index, (version, flag)) in [("IVROverlay_020", 15u32), ("IVROverlay_021", 1 << 10), ("IVROverlay_028", 1 << 22)].into_iter().enumerate() {
        for form in Form::BOTH {
            let api = game.interface(version, form);
            assert_eq!(call!(api, SetOverlayFlag(overlay, flag, true) -> i32), 0, "{version}");
            let mut on = false;
            assert_eq!(call!(api, GetOverlayFlag(overlay, flag, &mut on) -> i32), 0);
            assert!(on, "{version}");
        }
        let state = record(&test, "flags").state;
        assert!(!state.hidden_by_dashboard);
        assert_eq!(state.stereo == OverlayStereo::SideBySide, index >= 1);
        assert_eq!(state.ignore_alpha, index >= 2);
    }
    assert_eq!(get!(overlays, GetOverlayFlags(overlay) -> u32), 0x2000_0000 | 1 << 15 | 1 << 10 | 1 << 22);
    assert_eq!(call!(overlays.0, SetOverlayFlag(overlay, 1u32 << 10, false) -> i32), 0);
    assert_eq!(record(&test, "flags").state.stereo, OverlayStereo::Mono);
    assert_eq!(call!(overlays.0, SetOverlayFlag(overlay, 0u32, true) -> i32), 0);

    // What the pointer does.
    let looks = || record_input(&game, overlay);
    assert_eq!(call!(overlays.0, SetOverlayInputMethod(overlay, 1i32) -> i32), 0);
    assert_eq!(call!(overlays.0, SetOverlayFlag(overlay, 1u32 << 16 | 1 << 19 | 1 << 6, true) -> i32), 0);
    let input = looks();
    assert!(input.mouse && input.always && input.own_cursor);
    assert_eq!(input.scroll, OverlayScroll::Steps);
    assert_eq!(call!(overlays.0, SetOverlayFlag(overlay, 1u32 << 17, true) -> i32), 0);
    assert_eq!(looks().scroll, OverlayScroll::Smooth);
    assert_eq!(call!(overlays.0, SetOverlayInputMethod(overlay, 5i32) -> i32), 0, "SteamVR takes any number");
    assert_eq!(get!(overlays, GetOverlayInputMethod(overlay) -> i32), 5);
    assert!(!looks().mouse);
}

/// What the runtime tells others about an overlay's input.
fn record_input(_: &Game<'_>, overlay: u64) -> openvrx_ipc::session::OverlayInput {
    use openvrx_client::runtime::{ConnectOptions, RuntimeLink};
    use openvrx_ipc::session::{AppRequest, AppResponse};
    let options = ConnectOptions::application(openvrx_client::AppIdentity::current(), false);
    let link = RuntimeLink::connect(&options).expect("the test's runtime");
    match link.app(AppRequest::GetOverlay { overlay: overlay as u32 }) {
        Ok(AppResponse::OverlayDetail(detail)) => detail.input,
        other => panic!("{other:?}"),
    }
}

#[test]
fn errors_have_names() {
    let _test = TestRuntime::start();
    let library = Library::load();
    let game = library.start(BACKGROUND).expect("VR starts");
    let api = game.table(CURRENT);
    let name = |code: i32| text(call!(api, GetOverlayErrorNameFromEnum(code) -> *const c_char));
    assert_eq!(name(0), "VROverlayError_None");
    assert_eq!(name(17), "VROverlayError_KeyInUse");
    assert_eq!(name(99), "Unknown EVROverlayError (99)");
    assert_eq!(name(-3), "Unknown EVROverlayError (-3)");
}

#[test]
fn programs_of_every_type_have_overlays() {
    let test = TestRuntime::start();
    let library = Library::load();
    for (kind, key) in [(SCENE, "scene"), (BACKGROUND, "background"), (OVERLAY, "overlay")] {
        let game = library.start(kind).expect("VR starts");
        let overlays = Overlays::of(&game);
        overlays.show(overlays.create(key));
        assert!(record(&test, key).state.visible, "{key}");
    }
}

#[test]
fn events_for_everybody_reach_each_overlay() {
    let test = TestRuntime::start();
    let library = Library::load();
    let game = library.start(OVERLAY).expect("VR starts");
    let overlays = Overlays::of(&game);
    let (one, other) = (overlays.create("one"), overlays.create("other"));
    let system = game.object("IVRSystem_022");
    let next = || {
        let mut event = Event::default();
        call!(system, PollNextEvent(&mut event, size_of::<Event>() as u32) -> bool).then_some(event)
    };
    while next().is_some() {}
    while overlays.next_event(one).is_some() || overlays.next_event(other).is_some() {}
    // A controller is switched off.
    test.set_connected(openvrx_sessions::testing::RIGHT, false);
    for overlay in [one, other] {
        assert_eq!(overlays.wait_for(overlay, 101).device, openvrx_sessions::testing::RIGHT);
    }
    let mut seen = 0;
    wait_until("the program hears of it as well", || {
        seen += std::iter::from_fn(&next).filter(|event| event.kind == 101).count();
        seen > 0
    });
    std::thread::sleep(Duration::from_millis(50));
    assert_eq!(std::iter::from_fn(&next).filter(|event| event.kind == 101).count(), 0, "only once");

    // The old method gives everything, but nothing twice.
    test.set_connected(openvrx_sessions::testing::RIGHT, true);
    let old = game.object("IVRSystem_026");
    let mut count = 0;
    let mut all = || {
        let (mut event, mut overlay) = (Event::default(), 0u64);
        let mut pose = openvrx_openvr::types::TrackedPose::NONE;
        let size = size_of::<Event>() as u32;
        call!(old, PollNextEventWithPoseAndOverlays(1i32, &mut event, size, &mut pose, &mut overlay) -> bool).then_some(event)
    };
    wait_until("it comes back", || {
        count += std::iter::from_fn(&mut all).filter(|event| event.kind == 100).count();
        count > 0
    });
    assert_eq!(count, 1);
}
