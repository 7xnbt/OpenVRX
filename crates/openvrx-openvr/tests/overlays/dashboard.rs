//! What the dashboard does for programs: pages, the pointer, the keyboard,
//! and messages.  The test plays the dashboard.

use std::sync::Arc;

use openvrx_client::runtime::{ConnectOptions, RuntimeLink};
use openvrx_client::{AppIdentity, Overlay, Session};
use openvrx_ipc::events;
use openvrx_ipc::protocol::ClientKind;
use openvrx_ipc::session::{AppApi, AppKind, AppRequest, AppResponse, OverlayPurpose, OverlayState};
use openvrx_openvr::types::{Matrix34, Rect2};
use openvrx_sessions::testing::{LEFT, RIGHT};

use super::*;
use crate::places::at;

/// The dashboard, as the runtime sees it.
struct Dashboard {
    _panel: Overlay,
    session: Arc<Session>,
}

impl Dashboard {
    fn start() -> Self {
        let identity = AppIdentity { app_key: "dashboard".into(), name: "dashboard".into(), ..AppIdentity::current() };
        let mut options = ConnectOptions::application(identity, false);
        options.client = ClientKind::ControlPanel;
        let link = RuntimeLink::connect(&options).expect("the test's runtime");
        let session = link.open_session(AppApi::OpenVr, AppKind::Overlay, None).expect("a session");
        let panel = session.create_overlay("openvrx.dashboard", "Dashboard", OverlayPurpose::Dashboard).expect("the dashboard's panel");
        Self { _panel: panel, session }
    }

    fn ask(&self, request: AppRequest) -> AppResponse {
        self.session.link().app(request).expect("an answer")
    }

    /// The pointer does something on an overlay.
    fn point(&self, overlay: u64, kind: u32, x: f32, y: f32) {
        let data = [x.to_bits(), y.to_bits(), u32::from(kind != events::MOUSE_MOVE), 0, 0, 0, 0, 0];
        self.ask(AppRequest::SendOverlayEvent { overlay: overlay as u32, kind, data });
    }
}

#[test]
fn pages_are_shown_by_the_dashboard() {
    let test = TestRuntime::start();
    let library = Library::load();
    let game = library.start(OVERLAY).expect("VR starts");
    let overlays = Overlays::of(&game);
    let (mut page, mut icon) = (0u64, 0u64);
    let create = |page: &mut u64, icon: &mut u64| {
        call!(overlays.0, CreateDashboardOverlay(c"my.page".as_ptr(), c"My page".as_ptr(), page, icon) -> i32)
    };
    assert_eq!(create(&mut page, &mut icon), 0);
    assert!(page != 0 && icon != 0 && page != icon);
    assert_eq!([page, icon].map(|overlay| get!(overlays, GetOverlayTransformType(overlay) -> i32)), [5, 6]);
    let (mut other, mut other_icon) = (0u64, 5u64);
    assert_eq!(create(&mut other, &mut other_icon), 17);
    assert_eq!((other, other_icon), (page, 0));
    assert_eq!(call!(overlays.0, ShowOverlay(page) -> i32), 14, "the user shows it");
    assert_eq!(call!(overlays.0, SetOverlayTransformAbsolute(page, 1i32, &Matrix34::IDENTITY) -> i32), 18);
    assert_eq!(call!(overlays.0, DestroyOverlay(icon) -> i32), 21);
    assert_eq!(call!(overlays.0, SetOverlayWidthInMeters(page, 2.5f32) -> i32), 0);
    assert!(!call!(overlays.0, IsDashboardVisible() -> bool));

    let dashboard = Dashboard::start();
    let pages = || match dashboard.ask(AppRequest::GetDashboardPages) {
        AppResponse::DashboardPages { pages } => pages,
        other => panic!("{other:?}"),
    };
    assert_eq!(pages().len(), 1);
    assert_eq!((pages()[0].overlay, pages()[0].name.as_str(), pages()[0].options.unlisted), (page as u32, "My page", false));
    assert_eq!(call!(overlays.0, SetOverlayName(page, c"Better name".as_ptr()) -> i32), 0);
    assert_eq!(pages()[0].name, "Better name");
    // Only with a certain game, which isn't running.
    assert_eq!(call!(overlays.0, SetDashboardOverlaySceneProcess(page, 4u32) -> i32), 0);
    assert_eq!(get!(overlays, GetDashboardOverlaySceneProcess(page) -> u32), 4);
    assert!(pages()[0].options.unlisted);
    assert_eq!(call!(overlays.0, SetDashboardOverlaySceneProcess(page, 0u32) -> i32), 0);
    assert_eq!(call!(overlays.0, SetOverlayFlag(page, 3u32 << 24, true) -> i32), 0);
    let options = pages()[0].options;
    assert!(options.keyboard_button && options.close_button && !options.unlisted);

    // The program opens the dashboard at its page.
    call!(overlays.0, ShowDashboard(c"my.page".as_ptr()));
    wait_until("the dashboard is open", || test.manager.dashboard_open());
    assert!(call!(overlays.0, IsDashboardVisible() -> bool));
    assert!(!call!(overlays.0, IsActiveDashboardOverlay(page) -> bool), "the dashboard hasn't placed it yet");
    let place = openvrx_ipc::session::OverlayAnchor::Room { transform: at(0.0, 1.0, -1.0).0, seated: false };
    let placed = OverlayState { visible: true, width_m: 1.0, anchor: place, ..OverlayState::default() };
    dashboard.ask(AppRequest::SetOverlay { overlay: page as u32, state: placed });
    assert!(call!(overlays.0, IsActiveDashboardOverlay(page) -> bool));
    assert!(call!(overlays.0, IsOverlayVisible(page) -> bool));
    assert_eq!(get!(overlays, GetOverlayWidthInMeters(page) -> f32), 2.5, "the program's own number");
    let mut there = Matrix34::IDENTITY;
    assert_eq!(call!(overlays.0, GetTransformForOverlayCoordinates(page, 1i32, Vector2([0.5, 0.5]), &mut there) -> i32), 0);
    assert!(there.position().distance(glam::Vec3::new(0.0, 1.0, -1.0)) < 1e-4, "where the dashboard has it: {there:?}");

    assert_eq!(call!(overlays.0, DestroyOverlay(page) -> i32), 0);
    assert!(pages().is_empty());
    assert_eq!(get_code(&overlays, icon), 11, "the icon goes with it");
}

fn get_code(overlays: &Overlays, overlay: u64) -> i32 {
    let mut alpha = 0f32;
    call!(overlays.0, GetOverlayAlpha(overlay, &mut alpha) -> i32)
}

#[test]
fn the_pointer_reaches_overlays() {
    let test = TestRuntime::start();
    let library = Library::load();
    let game = library.start(OVERLAY).expect("VR starts");
    let overlays = Overlays::of(&game);
    let dashboard = Dashboard::start();
    let (overlay, other) = (overlays.create("clicked"), overlays.create("other"));
    assert_eq!(call!(overlays.0, SetOverlayInputMethod(overlay, 1i32) -> i32), 0);
    assert_eq!(call!(overlays.0, SetOverlayMouseScale(overlay, &Vector2([640.0, 480.0])) -> i32), 0);
    while overlays.next_event(overlay).is_some() {}
    dashboard.point(overlay, events::FOCUS_ENTER, 0.0, 0.0);
    dashboard.point(overlay, events::MOUSE_MOVE, 320.0, 100.0);
    dashboard.point(overlay, events::MOUSE_BUTTON_DOWN, 321.0, 101.0);
    let place = |event: &Event| [event.data[0] as u32, (event.data[0] >> 32) as u32].map(f32::from_bits);
    assert_eq!(overlays.wait_for(overlay, 303).kind, 303);
    assert_eq!(place(&overlays.wait_for(overlay, 300)), [320.0, 100.0]);
    let down = overlays.wait_for(overlay, 301);
    assert_eq!((place(&down), down.data[1] as u32), ([321.0, 101.0], 1));
    assert!(call!(overlays.0, IsHoverTargetOverlay(overlay) -> bool));
    assert!(!call!(overlays.0, IsHoverTargetOverlay(other) -> bool));
    assert_eq!(call!(overlays.0, GetPrimaryDashboardDevice() -> u32), RIGHT);

    // How far it scrolls.
    let scrolled = |kind: u32| {
        dashboard.point(overlay, kind, 0.25, -1.5);
        place(&overlays.wait_for(overlay, kind))
    };
    assert_eq!(call!(overlays.0, SetOverlayFlag(overlay, 1u32 << 6, true) -> i32), 0);
    assert_eq!(scrolled(305), [0.25, -1.5]);
    assert_eq!(call!(overlays.0, SetOverlayFlag(overlay, 1u32 << 17, true) -> i32), 0);
    assert_eq!(scrolled(309), [0.25, -1.5]);

    // No controller points there, so none vibrates.
    let vibrate = || call!(overlays.0, TriggerLaserMouseHapticVibration(overlay, 0.1f32, 100.0f32, 0.5f32) -> i32);
    let pixels = [255u8; 4];
    assert_eq!(call!(overlays.0, SetOverlayRaw(overlay, pixels.as_ptr(), 1u32, 1u32, 4u32) -> i32), 0);
    assert_eq!(vibrate(), 23);
    // Now the left one does.
    let mut held = Matrix34::IDENTITY;
    held.0[2][3] = -0.5;
    assert_eq!(call!(overlays.0, SetOverlayTransformTrackedDeviceRelative(overlay, LEFT, &held) -> i32), 0);
    overlays.show(overlay);
    assert_eq!(vibrate(), 0);
    assert_eq!(test.vibrations().iter().map(|vibration| vibration.device).collect::<Vec<_>>(), [LEFT]);
    dashboard.point(overlay, events::MOUSE_BUTTON_UP, 1.0, 1.0);
    assert_eq!(overlays.wait_for(overlay, 302).device, LEFT);

    // Outside of the mask nothing happens.
    let mask = [openvrx_openvr::types::overlay::MaskPrimitive { kind: 0, data: [0.0, 0.0, 640.0, 240.0] }];
    assert_eq!(call!(overlays.0, SetOverlayIntersectionMask(overlay, mask.as_ptr(), 1u32, 20u32) -> i32), 0);
    dashboard.point(overlay, events::MOUSE_MOVE, 5.0, 5.0);
    dashboard.point(overlay, events::MOUSE_MOVE, 5.0, 475.0);
    assert_eq!(place(&overlays.wait_for(overlay, 300)), [5.0, 475.0], "the mask counts from the top");

    dashboard.point(overlay, events::FOCUS_LEAVE, 0.0, 0.0);
    assert!(!call!(overlays.0, IsHoverTargetOverlay(overlay) -> bool));
    assert_eq!(vibrate(), 23);
}

#[test]
fn programs_have_cursors_of_their_own() {
    let test = TestRuntime::start();
    let library = Library::load();
    let game = library.start(OVERLAY).expect("VR starts");
    let overlays = Overlays::of(&game);
    let dashboard = Dashboard::start();
    let (overlay, cursor) = (overlays.create("board"), overlays.create("cursor"));
    let pixels = [255u8; 4 * 4 * 2];
    assert_eq!(call!(overlays.0, SetOverlayRaw(overlay, pixels.as_ptr(), 4u32, 2u32, 4u32) -> i32), 0);
    assert_eq!(call!(overlays.0, SetOverlayRaw(cursor, pixels.as_ptr(), 2u32, 2u32, 4u32) -> i32), 0);
    assert_eq!(call!(overlays.0, SetOverlayWidthInMeters(overlay, 2.0f32) -> i32), 0);
    assert_eq!(call!(overlays.0, SetOverlayWidthInMeters(cursor, 0.1f32) -> i32), 0);
    assert_eq!(call!(overlays.0, SetOverlayMouseScale(overlay, &Vector2([100.0, 50.0])) -> i32), 0);
    assert_eq!(call!(overlays.0, SetOverlayCursor(overlay, cursor) -> i32), 18, "it is no cursor yet");
    assert_eq!(call!(overlays.0, SetOverlayTransformCursor(cursor, &Vector2([0.0, 0.0])) -> i32), 0);
    assert_eq!(get!(overlays, GetOverlayTransformCursor(cursor) -> Vector2), Vector2([0.0, 0.0]));
    assert_eq!(call!(overlays.0, SetOverlayCursor(overlay, cursor) -> i32), 0);
    overlays.show(overlay);
    let state = || record(&test, "cursor").state;
    let place = || match state().anchor {
        openvrx_ipc::session::OverlayAnchor::Room { transform, .. } => Matrix34(transform).position(),
        other => panic!("{other:?}"),
    };
    assert!(!state().visible, "nobody points at the overlay");
    dashboard.point(overlay, events::FOCUS_ENTER, 0.0, 0.0);
    dashboard.point(overlay, events::MOUSE_MOVE, 75.0, 25.0);
    overlays.wait_for(overlay, 300);
    assert!(state().visible);
    // Its upper left corner points, so its middle is to the right and down.
    assert!(place().distance(glam::Vec3::new(0.55, -0.05, 0.0)) < 1e-4, "{}", place());
    assert!(state().sort_order > record(&test, "board").state.sort_order);
    // The program knows better where it is.
    assert_eq!(call!(overlays.0, SetOverlayCursorPositionOverride(overlay, &Vector2([0.0, 25.0])) -> i32), 0);
    assert!(place().distance(glam::Vec3::new(-0.95, -0.05, 0.0)) < 1e-4, "{}", place());
    assert_eq!(call!(overlays.0, ClearOverlayCursorPositionOverride(overlay) -> i32), 0);
    assert!(place().distance(glam::Vec3::new(0.55, -0.05, 0.0)) < 1e-4, "{}", place());
    dashboard.point(overlay, events::FOCUS_LEAVE, 0.0, 0.0);
    overlays.wait_for(overlay, 304);
    assert!(!state().visible);
}

#[test]
fn the_keyboard_types_for_programs() {
    let test = TestRuntime::start();
    let library = Library::load();
    let game = library.start(OVERLAY).expect("VR starts");
    let overlays = Overlays::of(&game);
    let overlay = overlays.create("typed");
    let (description, existing) = (c"Name".as_ptr(), c"Ab".as_ptr());
    let show = || call!(overlays.0, ShowKeyboardForOverlay(overlay, 1i32, 0i32, 2u32 | 8, description, 20u32, existing, 77u64) -> i32);
    assert_eq!(show(), 23, "there is no dashboard");
    let mut buffer = [1u8; 16];
    let text = |buffer: &mut [u8]| call!(overlays.0, GetKeyboardText(buffer.as_mut_ptr(), buffer.len() as u32) -> u32);
    assert_eq!((text(&mut buffer), buffer[0]), (0, 0));

    let dashboard = Dashboard::start();
    let opened = || match dashboard.ask(AppRequest::GetKeyboard) {
        AppResponse::Keyboard { keyboard } => keyboard.map(|keyboard| keyboard.request),
        other => panic!("{other:?}"),
    };
    assert_eq!(show(), 0);
    let request = opened().expect("the keyboard is open");
    assert_eq!((request.overlay, request.description.as_str(), request.text.as_str()), (Some(overlay as u32), "Name", "Ab"));
    assert_eq!((request.max_chars, request.user_value), (20, 77));
    assert!(request.password && request.modal && request.no_done_key && !request.direct && !request.multiline && !request.arrow_keys);
    call!(overlays.0, SetKeyboardTransformAbsolute(1i32, &at(0.0, 1.0, -1.0)));
    assert_eq!(opened().unwrap().transform, Some(at(0.0, 1.0, -1.0).0));

    dashboard.ask(AppRequest::TypeOnKeyboard { typed: "c".into(), text: "Abc".into() });
    let typed = overlays.wait_for(overlay, 1201);
    assert_eq!((typed.data[0].to_le_bytes()[0], typed.data[1], typed.data[2]), (b'c', 77, overlay));
    assert_eq!((text(&mut buffer), written(&buffer)), (3, "Abc".into()));
    assert_eq!((text(&mut buffer[..3]), written(&buffer)), (3, "Ab".into()), "cut off");
    dashboard.ask(AppRequest::CloseKeyboard { done: true });
    overlays.wait_for(overlay, 1202);
    overlays.wait_for(overlay, 1200);

    // The old method, for the program as a whole.
    let old = game.table("IVROverlay_018");
    assert_eq!(call!(old, ShowKeyboard(0i32, 1i32, description, 0u32, std::ptr::null::<c_char>(), true, 5u64) -> i32), 0);
    let request = opened().expect("it is open again");
    assert!(request.direct && request.modal && request.multiline && request.overlay.is_none() && request.text.is_empty());

    // Below a part of an overlay.
    let pixels = [255u8; 4 * 2];
    assert_eq!(call!(overlays.0, SetOverlayRaw(overlay, pixels.as_ptr(), 2u32, 1u32, 4u32) -> i32), 0);
    let avoid = Rect2([Vector2([0.0, 1.0]), Vector2([1.0, 0.0])]);
    call!(overlays.0, SetKeyboardPositionForOverlay(overlay, &avoid));
    let place = Matrix34(opened().unwrap().transform.unwrap()).position();
    // Its lower edge is a quarter of a metre below its middle.
    assert!(place.distance(glam::Vec3::new(0.0, -0.5, 0.05)) < 1e-5, "{place}");
    call!(overlays.0, HideKeyboard());
    assert_eq!(opened(), None);
    drop(test);
}

#[test]
fn messages_are_shown_by_the_dashboard() {
    let _test = TestRuntime::start();
    let library = Library::load();
    let game = library.start(OVERLAY).expect("VR starts");
    let overlays = Overlays::of(&game);
    let overlay = overlays.create("sender");
    let messages = game.object("IVRNotifications_002");
    let no_picture = std::ptr::null::<openvrx_openvr::types::overlay::NotificationBitmap>();
    let send = |overlay: u64, value: u64, kind: i32, text: &str, id: &mut u32| {
        let text = CString::new(text).unwrap();
        call!(messages, CreateNotification(overlay, value, kind, text.as_ptr(), 0i32, no_picture, id) -> i32)
    };
    let mut id = 0;
    assert_eq!(send(overlay, 1, 0, "Nobody sees this", &mut id), 104);
    let dashboard = Dashboard::start();
    let notices = || match dashboard.ask(AppRequest::GetNotices) {
        AppResponse::Notices { notices } => notices,
        other => panic!("{other:?}"),
    };
    assert_eq!(send(5, 1, 0, "From nobody", &mut id), 102);
    assert_eq!(send(overlay, 9, 1, "Good morning", &mut id), 0);
    let shown = notices();
    assert_eq!((shown.len(), shown[0].notice, shown[0].text.as_str(), shown[0].lasting), (1, id, "Good morning", true));
    assert_eq!(shown[0].from, "A name");
    let remove = |id: u32| call!(messages, RemoveNotification(id) -> i32);
    assert_eq!([remove(id), remove(id), remove(0)], [0, 100, 100]);
    assert_eq!(send(overlay, 9, 2, "Only once", &mut id), 0);
    let mut second = 0;
    assert_eq!(send(overlay, 9, 2, "Only once", &mut second), 103);
    dashboard.ask(AppRequest::RemoveNotice { notice: id });
    let next = |code: i32| wait_until("there is room again", || send(overlay, 9, 2, "Only once", &mut 0) == code);
    next(0);
    let codes: Vec<i32> = (0..40).map(|_| send(overlay, 1, 0, &"x".repeat(400), &mut 0)).collect();
    assert_eq!((codes[0], codes[39]), (0, 101));
    assert_eq!(notices().last().unwrap().text.len(), 255);
}

#[test]
fn waiting_for_the_display() {
    let _test = TestRuntime::start();
    let library = Library::load();
    let game = library.start(OVERLAY).expect("VR starts");
    let overlays = Overlays::of(&game);
    let wait = |timeout: u32| call!(overlays.0, WaitFrameSync(timeout) -> i32);
    let begin = std::time::Instant::now();
    let codes: Vec<i32> = (0..5).map(|_| wait(1000)).collect();
    assert_eq!(codes, [0; 5]);
    assert!(begin.elapsed() < Duration::from_secs(1), "{:?}", begin.elapsed());
    let (text, title, yes, none) = (c"Really?".as_ptr(), c"Question".as_ptr(), c"Yes".as_ptr(), std::ptr::null::<c_char>());
    assert_eq!(call!(overlays.0, ShowMessageOverlay(text, title, yes, none, none, none) -> i32), 4);
    call!(overlays.0, CloseMessageOverlay());
}
