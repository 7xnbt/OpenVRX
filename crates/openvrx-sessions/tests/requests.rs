//! What programs can ask for besides drawing: the keyboard, the pointer,
//! fades and skies, the room, settings, applications and notices.
//!
//! The requests go to the manager without the pipe between, as made by
//! programs that don't exist.

#![cfg(any(windows, target_os = "linux"))]

use std::sync::atomic::Ordering;

use glam::{Quat, Vec3};
use openvrx_config::RuntimeConfig;
use openvrx_core::events::RuntimeEvent;
use openvrx_core::pose::Pose;
use openvrx_ipc::events;
use openvrx_ipc::protocol::ClientKind;
use openvrx_ipc::server::ClientIdentity;
use openvrx_ipc::session::{
    AppApi, AppErrorCode, AppKind, AppRequest, AppResponse, KeyboardRequest, OverlayDetail, OverlayInput, OverlayPurpose, OverlayScroll,
    OverlayState, PageOptions, RegisteredApplication, SceneState, SessionRequest, SettingValue, Sky, SkyImage, SkyLayout, SwapchainGrant,
    SwapchainRequest,
};
use openvrx_ipc::shared::{AppEvent, SessionState};
use openvrx_room_setup::RoomSetup;
use openvrx_sessions::testing::{wait_until, TestOptions, TestRuntime, HEADSET, LEFT, RIGHT};

/// A program that only makes requests.
struct Caller<'a> {
    test: &'a TestRuntime,
    identity: ClientIdentity,
    session: u32,
    /// The last event it has seen.
    seen: u64,
}

impl<'a> Caller<'a> {
    fn new(test: &'a TestRuntime, connection: u64, kind: AppKind) -> Self {
        Self::of(test, connection, kind, ClientKind::Application)
    }

    /// The program that shows the dashboard.
    fn dashboard(test: &'a TestRuntime) -> Self {
        let dashboard = Self::of(test, 900, AppKind::Overlay, ClientKind::ControlPanel);
        dashboard.overlay("openvrx.dashboard", OverlayPurpose::Dashboard);
        dashboard
    }

    fn of(test: &'a TestRuntime, connection: u64, kind: AppKind, client: ClientKind) -> Self {
        // Nothing can be put into processes that don't exist, but nothing is
        // done to them either.
        let pid = 4_000_000_001 + 4 * connection as u32;
        let app_key = format!("app.{connection}");
        let identity = ClientIdentity { connection, kind: client, app_key: app_key.clone(), pid: Some(pid) };
        let request = SessionRequest { api: AppApi::OpenVr, kind, name: format!("App {connection}"), executable: String::new(), app_key };
        let session = match test.manager.handle(&identity, AppRequest::OpenSession(request)) {
            AppResponse::Session(grant) => grant.session,
            other => panic!("{other:?}"),
        };
        let seen = test.manager.publisher().block().events.newest.load(Ordering::Acquire);
        Self { test, identity, session, seen }
    }

    fn ask(&self, request: AppRequest) -> AppResponse {
        self.test.manager.handle(&self.identity, request)
    }

    #[track_caller]
    fn tell(&self, request: AppRequest) {
        assert_eq!(self.ask(request), AppResponse::Done);
    }

    #[track_caller]
    fn refused(&self, request: AppRequest) -> AppErrorCode {
        match self.ask(request) {
            AppResponse::Failed { code, .. } => code,
            other => panic!("this should have been refused: {other:?}"),
        }
    }

    #[track_caller]
    fn overlay(&self, key: &str, purpose: OverlayPurpose) -> u32 {
        match self.ask(AppRequest::CreateOverlay { key: key.into(), name: format!("{key}, named"), purpose }) {
            AppResponse::Overlay { overlay } => overlay,
            other => panic!("{other:?}"),
        }
    }

    /// Three images of this size.  `None` on Linux, where the runtime has to say
    /// that it has no textures yet: what is about pictures is only tested on
    /// Windows.
    #[track_caller]
    fn textures(&self, width: u32, height: u32, slices: u32) -> Option<SwapchainGrant> {
        match self.ask(AppRequest::CreateSwapchain(SwapchainRequest::new(width, height, slices, 28))) {
            AppResponse::Swapchain(chain) if cfg!(windows) => Some(chain),
            AppResponse::Failed { code: AppErrorCode::NotImplemented, message } if cfg!(target_os = "linux") => {
                assert!(message.contains("on Linux yet"), "{message}");
                None
            }
            other => panic!("{other:?}"),
        }
    }

    /// Events for this program since the last call, of one kind.
    fn events(&mut self, kind: u32) -> Vec<AppEvent> {
        self.test.manager.tick();
        let ring = &self.test.manager.publisher().block().events;
        let mut found = Vec::new();
        while let Some(event) = ring.after(self.seen) {
            self.seen = event.number;
            if event.kind == kind && [0, self.session].contains(&event.session) {
                found.push(event);
            }
        }
        found
    }

    fn state(&self) -> SessionState {
        self.test.manager.tick();
        let sessions = self.test.manager.sessions();
        sessions.iter().find(|s| s.session == self.session).map_or(SessionState::Stopping, |s| s.state)
    }

    fn leave(self) {
        self.test.manager.client_gone(self.identity.connection);
    }
}

/// The text and the number in an event of the keyboard.
fn typed(event: &AppEvent) -> (String, u64) {
    let bytes: Vec<u8> = event.data[..2].iter().flat_map(|word| word.to_le_bytes()).take_while(|b| *b != 0).collect();
    (String::from_utf8(bytes).unwrap(), u64::from(event.data[2]) | u64::from(event.data[3]) << 32)
}

#[test]
fn the_keyboard_belongs_to_one_program_at_a_time() {
    let test = TestRuntime::start();
    let mut music = Caller::new(&test, 2, AppKind::Overlay);
    let panel = music.overlay("music.panel", OverlayPurpose::World);
    let request = KeyboardRequest { text: "Grüße".into(), max_chars: 8, user_value: 0x1_0000_0007, overlay: Some(panel), ..Default::default() };
    assert_eq!(music.refused(AppRequest::ShowKeyboard(request.clone())), AppErrorCode::NotFound, "nobody would show it");

    let mut dashboard = Caller::dashboard(&test);
    let place = [[1.0, 0.0, 0.0, 0.5], [0.0, 1.0, 0.0, 1.0], [0.0, 0.0, 1.0, -0.7]];
    music.tell(AppRequest::PlaceKeyboard { transform: place });
    music.tell(AppRequest::ShowKeyboard(request.clone()));
    assert_eq!(dashboard.events(events::KEYBOARD_REQUESTED).len(), 1);
    let AppResponse::Keyboard { keyboard: Some(open) } = dashboard.ask(AppRequest::GetKeyboard) else { panic!("there is none") };
    assert_eq!((open.session, open.request.transform, open.request.user_value), (music.session, Some(place), 0x1_0000_0007));
    assert_eq!(music.refused(AppRequest::GetKeyboard), AppErrorCode::NotAllowed);

    let other = Caller::new(&test, 3, AppKind::Overlay);
    assert_eq!(other.refused(AppRequest::ShowKeyboard(KeyboardRequest::default())), AppErrorCode::AlreadyExists);
    assert_eq!(other.refused(AppRequest::ShowKeyboard(request)), AppErrorCode::NotFound, "that isn't its overlay");
    other.tell(AppRequest::HideKeyboard);

    // What is typed arrives in whole characters, and the text is kept to
    // the length the program asked for.
    dashboard.tell(AppRequest::TypeOnKeyboard { typed: "1234567ß".into(), text: "Grüße 1234567ß".into() });
    let heard: Vec<_> = music.events(events::KEYBOARD_INPUT).iter().map(|e| (e.overlay, typed(e))).collect();
    assert_eq!(heard, [(panel, ("1234567".into(), 0x1_0000_0007)), (panel, ("ß".into(), 0x1_0000_0007))]);
    assert_eq!(music.ask(AppRequest::GetKeyboardText), AppResponse::Text { text: "Grüße 12".into() });
    assert_eq!(music.refused(AppRequest::TypeOnKeyboard { typed: "x".into(), text: "x".into() }), AppErrorCode::NotAllowed);

    let mut listener = Caller::new(&test, 4, AppKind::Background);
    music.events(events::KEYBOARD_DONE);
    dashboard.tell(AppRequest::CloseKeyboard { done: true });
    let closed = listener.events(events::KEYBOARD_CLOSED_ANYWHERE);
    assert_eq!((closed.len(), closed[0].data[4]), (1, panel), "everybody hears that it closed");
    assert_eq!(music.events(events::KEYBOARD_CLOSED).len(), 1);
    assert_eq!(dashboard.ask(AppRequest::GetKeyboard), AppResponse::Keyboard { keyboard: None });
    assert_eq!(music.ask(AppRequest::GetKeyboardText), AppResponse::Text { text: "Grüße 12".into() }, "the text is still there");

    // Keys of a keyboard that only has keys are no text.
    let direct = KeyboardRequest { direct: true, ..Default::default() };
    other.tell(AppRequest::ShowKeyboard(direct));
    dashboard.tell(AppRequest::TypeOnKeyboard { typed: "\u{8}".into(), text: String::new() });
    assert_eq!(other.ask(AppRequest::GetKeyboardText), AppResponse::Text { text: String::new() });

    // It goes with the program, and with the dashboard.
    dashboard.events(events::KEYBOARD_WITHDRAWN);
    other.leave();
    assert_eq!(dashboard.events(events::KEYBOARD_WITHDRAWN).len(), 1);
    music.tell(AppRequest::ShowKeyboard(KeyboardRequest::default()));
    dashboard.leave();
    assert_eq!(music.events(events::KEYBOARD_CLOSED).len(), 1);
}

#[test]
fn the_dashboard_takes_single_inputs_from_the_game_and_gives_them_back() {
    let test = TestRuntime::start();
    let dashboard = Caller::dashboard(&test);
    let game = Caller::new(&test, 2, AppKind::Scene);
    let taken = || {
        test.manager.tick();
        [LEFT, RIGHT].map(|device| test.manager.publisher().block().devices[device as usize].taken.load(Ordering::Acquire))
    };
    let take = |inputs: &[(u32, u64)]| AppRequest::TakeInputs { taken: inputs.to_vec() };
    assert_eq!(game.refused(take(&[(LEFT, 1)])), AppErrorCode::NotAllowed);
    assert_eq!(taken(), [0, 0]);

    dashboard.tell(take(&[(LEFT, 0b101), (RIGHT, 1 << 63)]));
    assert_eq!(taken(), [0b101, 1 << 63]);
    assert_eq!(game.refused(take(&[])), AppErrorCode::NotAllowed, "nor may it take them back");
    dashboard.tell(take(&[(RIGHT, 0b10)]));
    assert_eq!(taken(), [0, 0b10], "what isn't named is given back");
    // Of what isn't there nothing can be taken; the rest counts all the same.
    for nowhere in [9, 64, u32::MAX] {
        assert_eq!(dashboard.refused(take(&[(nowhere, 1), (LEFT, nowhere.into())])), AppErrorCode::NotFound);
        assert_eq!(taken(), [nowhere.into(), 0]);
    }
    dashboard.tell(take(&[]));
    assert_eq!(taken(), [0, 0]);

    // Once the dashboard is open, no input is for the game anyway, and
    // afterwards all of it.
    dashboard.tell(take(&[(LEFT, 1)]));
    dashboard.tell(AppRequest::ShowDashboard { visible: true, page: None });
    assert_eq!(taken(), [0, 0]);
    assert_eq!(dashboard.refused(take(&[(LEFT, 1)])), AppErrorCode::NotAllowed);
    dashboard.tell(take(&[(LEFT, 0)]));
    dashboard.tell(AppRequest::ShowDashboard { visible: false, page: None });
    assert_eq!(taken(), [0, 0]);

    // A controller is switched off and on again.
    dashboard.tell(take(&[(LEFT, 1), (RIGHT, 2)]));
    test.set_connected(LEFT, false);
    assert_eq!(taken(), [0, 2]);
    assert_eq!(dashboard.refused(take(&[(LEFT, 1), (RIGHT, 2)])), AppErrorCode::NotFound);
    test.set_connected(LEFT, true);
    assert_eq!(taken(), [0, 2], "it doesn't come back taken");

    // Another program goes, then the one that has asked.
    game.leave();
    assert_eq!(taken(), [0, 2]);
    dashboard.leave();
    assert_eq!(taken(), [0, 0]);
}

#[test]
fn everybody_can_ask_what_is_running() {
    let test = TestRuntime::start();
    let mut tool = Caller::new(&test, 2, AppKind::Background);
    let scene = |tool: &Caller| {
        let AppResponse::SceneApplication(scene) = tool.ask(AppRequest::GetSceneApplication) else { panic!() };
        (scene.state, scene.key, scene.pid)
    };
    assert_eq!(scene(&tool), (SceneState::None, String::new(), 0));
    let game = Caller::new(&test, 1, AppKind::Scene);
    let pid = game.identity.pid.unwrap();
    assert_eq!(scene(&tool), (SceneState::Starting, "app.1".into(), pid), "it hasn't begun to draw");
    assert_eq!(tool.events(events::SCENE_APPLICATION_STATE_CHANGED).len(), 1);
    test.manager.quit_session(game.session).unwrap();
    wait_until("the game is asked to quit", || game.state() == SessionState::Stopping);
    game.leave();
    assert_eq!(scene(&tool), (SceneState::None, String::new(), 0));
    assert_eq!(tool.events(events::PROCESS_DISCONNECTED)[0].data[0], pid);
}

#[test]
fn a_game_is_being_started_until_it_draws_and_a_tool_is_not() {
    let test = TestRuntime::start();
    assert!(!test.manager.is_launching());
    test.manager.launch_asked("app.1", "App 1");
    assert!(test.manager.is_launching(), "from the click on");
    test.manager.launch_started("app.1", 4_000_000_005);
    // It turns out to be a tool.
    let _tool = Caller::new(&test, 1, AppKind::Overlay);
    assert!(!test.manager.is_launching());

    test.manager.launch_started("app.2", 4_000_000_009);
    let game = Caller::new(&test, 2, AppKind::Scene);
    game.leave();
    assert!(test.manager.is_launching(), "games leave VR and come back while they load");
    let _game = Caller::new(&test, 2, AppKind::Scene);
    assert!(test.manager.is_launching(), "it hasn't drawn yet");
}

#[test]
fn the_dashboard_knows_what_can_be_pointed_at() {
    let test = TestRuntime::start();
    let mut dashboard = Caller::dashboard(&test);
    let tool = Caller::new(&test, 2, AppKind::Overlay);
    let panel = tool.overlay("tool.panel", OverlayPurpose::World);
    let targets = |dashboard: &Caller| -> Vec<OverlayDetail> {
        let AppResponse::PointerTargets { overlays } = dashboard.ask(AppRequest::GetPointerTargets) else { panic!() };
        overlays
    };
    assert_eq!(tool.refused(AppRequest::GetPointerTargets), AppErrorCode::NotAllowed);
    let input = OverlayInput { mouse: true, always: true, scroll: OverlayScroll::Smooth, own_cursor: false };
    tool.tell(AppRequest::SetOverlayInput { overlay: panel, input });
    assert!(targets(&dashboard).is_empty(), "it can't be seen yet");
    dashboard.events(events::POINTER_TARGETS_CHANGED);

    let mut state = OverlayState { visible: true, width_m: 0.5, ..Default::default() };
    tool.tell(AppRequest::SetOverlay { overlay: panel, state: state.clone() });
    tool.tell(AppRequest::SetOverlayMouseScale { overlay: panel, scale: [800.0, 400.0] });
    assert_eq!(dashboard.events(events::POINTER_TARGETS_CHANGED).len(), 1, "once, however much changed");
    let target = targets(&dashboard).remove(0);
    assert_eq!((target.overlay, target.input, target.mouse_scale, target.height_m()), (panel, input, [800.0, 400.0], None));

    // A picture gives it a height.
    let chain = tool.textures(64, 32, 1);
    if let Some(chain) = &chain {
        let picture = AppRequest::SetOverlayImage { overlay: panel, swapchain: chain.swapchain, image: 0, slice: 0, fence_value: 0, update: 1 };
        tool.tell(picture);
        assert_eq!(targets(&dashboard)[0].height_m(), Some(0.25));
    }

    // The same again is no change.
    dashboard.events(events::POINTER_TARGETS_CHANGED);
    tool.tell(AppRequest::SetOverlay { overlay: panel, state: state.clone() });
    assert!(dashboard.events(events::POINTER_TARGETS_CHANGED).is_empty());

    // Some overlays make room for the dashboard.
    state.hidden_by_dashboard = true;
    tool.tell(AppRequest::SetOverlay { overlay: panel, state });
    let visible = || test.compositor.overlays().into_iter().find(|o| o.setup.id == panel).unwrap().state.visible;
    assert!(visible());
    test.manager.show_dashboard(true).unwrap();
    assert!(!visible() && targets(&dashboard).is_empty());
    test.manager.show_dashboard(false).unwrap();
    assert!(visible());

    // Anybody can look for it.
    let stranger = ClientIdentity { connection: 77, kind: ClientKind::Application, app_key: "x".into(), pid: Some(4) };
    let found = test.manager.handle(&stranger, AppRequest::FindOverlay { key: "tool.panel".into() });
    assert_eq!(found, AppResponse::Overlay { overlay: panel });
    let AppResponse::OverlayDetail(detail) = test.manager.handle(&stranger, AppRequest::GetOverlay { overlay: panel }) else { panic!() };
    let size = if chain.is_some() { [64, 32] } else { [0, 0] };
    assert_eq!((detail.name.as_str(), detail.image_size, detail.session), ("tool.panel, named", size, tool.session));
    let missing = test.manager.handle(&stranger, AppRequest::FindOverlay { key: "nobody".into() });
    assert!(matches!(missing, AppResponse::Failed { code: AppErrorCode::NotFound, .. }));
    tool.tell(AppRequest::DestroyOverlay { overlay: panel });
    assert!(targets(&dashboard).is_empty());
}

#[test]
fn a_page_says_what_belongs_around_it() {
    let test = TestRuntime::start();
    let mut dashboard = Caller::dashboard(&test);
    let tool = Caller::new(&test, 2, AppKind::Overlay);
    let page = tool.overlay("tool.page", OverlayPurpose::DashboardPage);
    dashboard.events(events::DASHBOARD_PAGES_CHANGED);
    let options = PageOptions { unlisted: true, keyboard_button: true, close_button: false };
    tool.tell(AppRequest::SetPageOptions { overlay: page, options });
    tool.tell(AppRequest::RenameOverlay { overlay: page, name: "Better name".into() });
    assert_eq!(dashboard.events(events::DASHBOARD_PAGES_CHANGED).len(), 2);
    let AppResponse::DashboardPages { pages } = dashboard.ask(AppRequest::GetDashboardPages) else { panic!() };
    assert_eq!((pages[0].name.as_str(), pages[0].options, pages[0].aspect), ("Better name", options, None));
    let too_long = AppRequest::RenameOverlay { overlay: page, name: "x".repeat(128) };
    assert_eq!(tool.refused(too_long), AppErrorCode::Invalid);

    let Some(chain) = tool.textures(64, 48, 1) else { return };
    let picture = |update| AppRequest::SetOverlayImage { overlay: page, swapchain: chain.swapchain, image: 0, slice: 0, fence_value: 0, update };
    tool.tell(picture(1));
    tool.tell(picture(2));
    assert_eq!(dashboard.events(events::DASHBOARD_PAGES_CHANGED).len(), 1, "another picture of the same size changes nothing");
    let state = OverlayState { visible: true, bounds: [0.0, 0.0, 1.0, 0.5], ..Default::default() };
    tool.tell(AppRequest::SetOverlay { overlay: page, state });
    assert_eq!(dashboard.events(events::DASHBOARD_PAGES_CHANGED).len(), 1, "the page has another shape");
    let AppResponse::DashboardPages { pages } = dashboard.ask(AppRequest::GetDashboardPages) else { panic!() };
    assert_eq!(pages[0].aspect, Some(0.375));
}

/// Counts the warnings of this thread.
#[derive(Default, Clone)]
struct Warnings(std::sync::Arc<std::sync::atomic::AtomicUsize>);

impl tracing::Subscriber for Warnings {
    fn enabled(&self, metadata: &tracing::Metadata<'_>) -> bool {
        *metadata.level() <= tracing::Level::WARN
    }
    fn new_span(&self, _: &tracing::span::Attributes<'_>) -> tracing::span::Id {
        tracing::span::Id::from_u64(1)
    }
    fn record(&self, _: &tracing::span::Id, _: &tracing::span::Record<'_>) {}
    fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}
    fn event(&self, _: &tracing::Event<'_>) {
        self.0.fetch_add(1, Ordering::Relaxed);
    }
    fn enter(&self, _: &tracing::span::Id) {}
    fn exit(&self, _: &tracing::span::Id) {}
}

#[test]
fn placing_a_page_that_was_just_taken_away_is_no_reason_for_a_warning() {
    let test = TestRuntime::start();
    let dashboard = Caller::dashboard(&test);
    let game = Caller::new(&test, 2, AppKind::Scene);
    let page = game.overlay("game.page", OverlayPurpose::DashboardPage);
    let icon = game.overlay("game.icon", OverlayPurpose::DashboardIcon { page });
    let place = |overlay| AppRequest::SetOverlay { overlay, state: OverlayState { visible: true, ..Default::default() } };
    dashboard.tell(place(icon));
    // The game takes it away before the dashboard has heard of it.
    game.tell(AppRequest::DestroyOverlay { overlay: page });
    let counted = Warnings::default();
    let warnings = |request: AppRequest, by: &Caller| {
        let before = counted.0.load(Ordering::Relaxed);
        let code = tracing::subscriber::with_default(counted.clone(), || by.refused(request));
        assert_eq!(code, AppErrorCode::NotFound, "it is still told");
        counted.0.load(Ordering::Relaxed) - before
    };
    assert_eq!(warnings(place(icon), &dashboard), 0);
    assert_eq!(warnings(AppRequest::SendOverlayEvent { overlay: page, kind: events::FOCUS_LEAVE, data: [0; 8] }, &dashboard), 0);
    // There never was such an overlay, and programs have to know their own.
    assert_eq!(warnings(place(4000), &dashboard), 1);
    assert_eq!(warnings(place(page), &game), 1);
}

#[test]
fn programs_can_change_what_is_around_their_world() {
    let test = TestRuntime::start();
    let game = Caller::new(&test, 1, AppKind::Scene);
    let tool = Caller::new(&test, 2, AppKind::Overlay);
    game.tell(AppRequest::SetFade { color: [0.0, 0.5, 2.0, 1.0], seconds: 0.5 });
    tool.tell(AppRequest::SetFade { color: [0.0, 0.0, 0.0, 0.3], seconds: 0.0 });
    game.tell(AppRequest::ShowSurroundings { visible: true, seconds: 0.25 });
    assert_eq!(tool.refused(AppRequest::ShowSurroundings { visible: true, seconds: 0.0 }), AppErrorCode::NotAllowed);
    assert_eq!(game.refused(AppRequest::SetFade { color: [f32::NAN; 4], seconds: 0.0 }), AppErrorCode::Invalid);
    assert_eq!(game.refused(AppRequest::SetFade { color: [0.0; 4], seconds: -1.0 }), AppErrorCode::Invalid);
    let effects = test.compositor.effects(game.session).unwrap();
    assert_eq!((effects.fade, effects.surroundings), (([0.0, 0.5, 1.0, 1.0], 0.5), (true, 0.25)));
    assert_eq!(test.compositor.effects(tool.session).unwrap().fade, ([0.0, 0.0, 0.0, 0.3], 0.0));

    let viewer = ClientIdentity { connection: 55, kind: ClientKind::Application, app_key: "viewer".into(), pid: Some(std::process::id()) };
    let Some(chain) = game.textures(32, 32, 6) else {
        // Nor is there a finished picture to look at.
        let mirror = test.manager.handle(&viewer, AppRequest::OpenMirror { eye: 1 });
        assert!(matches!(mirror, AppResponse::Failed { code: AppErrorCode::NotImplemented, .. }), "{mirror:?}");
        assert_eq!(test.compositor.has_mirrors(), [false, false]);
        return;
    };
    let images = |n| (0..n).map(|slice| SkyImage { swapchain: chain.swapchain, image: 0, slice }).collect::<Vec<_>>();
    let sky = Sky { layout: SkyLayout::Cube, images: images(6), fence_value: 0 };
    game.tell(AppRequest::SetSky { sky: Some(sky.clone()) });
    assert_eq!(test.compositor.effects(game.session).unwrap().sky, Some(sky.clone()));
    let short = Sky { images: images(5), ..sky.clone() };
    assert_eq!(game.refused(AppRequest::SetSky { sky: Some(short) }), AppErrorCode::Invalid);
    assert_eq!(tool.refused(AppRequest::SetSky { sky: Some(sky) }), AppErrorCode::NotAllowed);
    game.tell(AppRequest::SetSky { sky: None });
    assert_eq!(test.compositor.effects(game.session).unwrap().sky, None);

    // The finished picture, for as long as somebody looks.
    let AppResponse::Mirror { size, .. } = test.manager.handle(&viewer, AppRequest::OpenMirror { eye: 1 }) else { panic!() };
    assert!(size[0] > 0 && size[1] > 0);
    assert_eq!(test.compositor.has_mirrors(), [false, true]);
    let third = test.manager.handle(&viewer, AppRequest::OpenMirror { eye: 2 });
    assert!(matches!(third, AppResponse::Failed { code: AppErrorCode::Invalid, .. }));
    test.manager.client_gone(55);
    assert_eq!(test.compositor.has_mirrors(), [false, false]);
}

#[test]
fn a_tool_can_calibrate_the_room() {
    let room = RoomSetup { floor_height: Some(0.0), play_area_size: glam::Vec2::new(3.0, 2.0), ..Default::default() };
    let test = TestRuntime::with(TestOptions { room, ..Default::default() });
    let mut tool = Caller::new(&test, 1, AppKind::Background);
    let AppResponse::Room { room: mut detail } = tool.ask(AppRequest::GetRoom) else { panic!() };
    assert_eq!((detail.calibrated, detail.play_area, detail.boundary.len()), (true, [3.0, 2.0], 4));
    detail.standing.position[1] = -0.05;
    detail.boundary = vec![[-1.0, -1.0], [1.0, -1.0], [0.0, 2.0]];
    tool.tell(AppRequest::SetRoom { room: detail.clone(), keep: true });
    assert_eq!(tool.events(events::CHAPERONE_UNIVERSE_CHANGED).len(), 1);
    let AppResponse::Boundary { corners } = tool.ask(AppRequest::GetBoundary) else { panic!() };
    assert_eq!(corners.len(), 3);
    assert_eq!(test.compositor.boundary().floor, -0.05);
    let mut broken = detail;
    broken.seated.yaw = f32::INFINITY;
    assert_eq!(tool.refused(AppRequest::SetRoom { room: broken, keep: true }), AppErrorCode::Invalid);

    // The user turns around to the window and makes that the front.
    let left = std::f32::consts::FRAC_PI_2;
    test.set_pose(HEADSET, Pose { position: Vec3::new(0.2, 1.6, 0.3), orientation: Quat::from_rotation_y(left), ..Pose::identity_valid() });
    let seated = test.room().seated_origin_pose().0;
    tool.tell(AppRequest::ResetStandingOrigin);
    assert_eq!(tool.events(events::STANDING_ORIGIN_RESET).len(), 1);
    let room = test.room();
    assert!((room.standing_origin().0 - Vec3::new(0.2, -0.05, 0.3)).length() < 1e-5, "{room:?}");
    assert!((room.play_area_yaw - left).abs() < 1e-5);
    assert_eq!(room.seated_origin_pose().0, seated, "the seated origin stays");
    assert_eq!(room.chaperone.len(), 3, "and so do the walls");
    tool.tell(AppRequest::ResetSeatedOrigin);
    assert!((test.room().seated_origin_pose().0 - Vec3::new(0.2, 1.6, 0.3)).length() < 1e-5);

    test.set_connected(HEADSET, false);
    assert_eq!(tool.refused(AppRequest::ResetSeatedOrigin), AppErrorCode::NoHeadset);
}

#[test]
fn settings_are_shared_by_all_programs() {
    let test = TestRuntime::start();
    let mut tool = Caller::new(&test, 1, AppKind::Background);
    let get = |tool: &Caller| {
        let AppResponse::Setting { value } = tool.ask(AppRequest::GetSetting { section: "driver_x".into(), key: "Gain".into() }) else { panic!() };
        value
    };
    let set = |value| AppRequest::SetSetting { section: "driver_x".into(), key: "gain".into(), value };
    assert_eq!(get(&tool), None);
    tool.tell(set(SettingValue::Float(2.0)));
    tool.tell(set(SettingValue::Float(2.0)));
    assert_eq!(get(&tool), Some(SettingValue::Float(2.0)));
    assert_eq!(tool.events(events::DRIVER_SETTING_CHANGED).len(), 1, "the same value again is no change");
    tool.tell(AppRequest::RemoveSetting { section: "driver_x".into(), key: None });
    assert_eq!(tool.events(events::DRIVER_SETTING_CHANGED).len(), 1);
    assert_eq!(get(&tool), None);
}

#[test]
fn applications_are_known_by_their_key() {
    let test = TestRuntime::start();
    let mut config = RuntimeConfig::default();
    config.applications.entry("steam.app.42".into()).or_default().world_scale = Some(1.5);
    test.manager.set_config(&config);
    let mut launcher = Caller::new(&test, 1, AppKind::Background);
    let game = Caller::new(&test, 2, AppKind::Scene);
    launcher.tell(AppRequest::AddManifest { path: "C:/games/steam.app.42.vrmanifest".into(), temporary: true });
    assert_eq!(launcher.events(events::APPLICATION_LIST_UPDATED).len(), 1);
    let list = |launcher: &Caller| -> Vec<RegisteredApplication> {
        let AppResponse::RegisteredApplications { applications } = launcher.ask(AppRequest::GetRegisteredApplications) else { panic!() };
        applications
    };
    let registered = |launcher: &Caller| list(launcher).into_iter().filter(|a| !a.manifest.is_empty()).collect::<Vec<_>>();
    assert_eq!((registered(&launcher).len(), registered(&launcher)[0].pid), (1, None));
    let running: Vec<(String, Option<u32>)> = list(&launcher)[1..].iter().map(|a| (a.name.clone(), a.pid)).collect();
    assert!(running.contains(&("App 2".into(), game.identity.pid)), "a game that isn't registered: {running:?}");

    // Its profile counts as soon as somebody says what it is.
    let pid = game.identity.pid.unwrap();
    launcher.tell(AppRequest::IdentifyApplication { pid, key: "steam.app.42".into() });
    assert_eq!(list(&launcher)[0].pid, Some(pid));
    assert_eq!(test.manager.sessions().iter().find(|s| s.session == game.session).unwrap().app_key, "steam.app.42");
    let AppResponse::Limits(limits) = game.ask(AppRequest::GetLimits) else { panic!() };
    assert_eq!(limits.world_scale, 1.5);
    launcher.tell(AppRequest::SetAutoLaunch { key: "steam.app.42".into(), enabled: true });
    assert!(list(&launcher)[0].auto_launch);
    let launch = |key: &str| AppRequest::LaunchRegistered {
        key: key.into(),
        instance: Some("made.from.it".into()),
        overrides: vec![("arguments".into(), "-a".into())],
        arguments: "-b".into(),
    };
    assert_eq!(launcher.ask(launch("steam.app.42")), AppResponse::Launched { pid: None });
    assert_eq!(launcher.refused(launch("nobody")), AppErrorCode::NotFound);
    let launches = test.launches();
    assert_eq!((launches.len(), launches[0].instance.as_deref(), launches[0].arguments.as_str()), (1, Some("made.from.it"), "-b"));
    launcher.tell(AppRequest::RemoveManifest { path: "C:/games/steam.app.42.vrmanifest".into() });
    assert!(registered(&launcher).is_empty());
}

#[test]
fn notices_reach_the_dashboard() {
    let test = TestRuntime::start();
    let mut tool = Caller::new(&test, 2, AppKind::Overlay);
    let notice = |text: &str, overlay| AppRequest::Notify { text: text.into(), overlay, lasting: true, user_value: 9 << 32 | 5 };
    assert_eq!(tool.refused(notice("Hello", None)), AppErrorCode::NotFound, "nobody would show it");
    let mut dashboard = Caller::dashboard(&test);
    let panel = tool.overlay("tool.panel", OverlayPurpose::World);
    assert_eq!(tool.refused(notice("  ", None)), AppErrorCode::Invalid);
    let AppResponse::Notice { notice: first } = tool.ask(notice("Hello", None)) else { panic!() };
    let AppResponse::Notice { notice: second } = tool.ask(notice("About the panel", Some(panel))) else { panic!() };
    let added = dashboard.events(events::NOTICES_CHANGED);
    assert_eq!(added.iter().map(|e| e.data[0]).collect::<Vec<_>>(), [first, second]);
    let AppResponse::Notices { notices } = dashboard.ask(AppRequest::GetNotices) else { panic!() };
    assert_eq!(notices.iter().map(|n| (n.from.as_str(), n.text.as_str())).collect::<Vec<_>>(), [("App 2", "Hello"), ("tool.panel, named", "About the panel")]);

    let other = Caller::new(&test, 3, AppKind::Overlay);
    assert_eq!(other.refused(AppRequest::RemoveNotice { notice: first }), AppErrorCode::NotFound);
    dashboard.tell(AppRequest::RemoveNotice { notice: first });
    let gone = tool.events(events::NOTICE_DESTROYED);
    assert_eq!((gone.len(), gone[0].data[..3].to_vec()), (1, vec![5, 9, first]));
    dashboard.events(events::NOTICES_CHANGED);
    tool.leave();
    assert_eq!(dashboard.events(events::NOTICES_CHANGED).len(), 1);
    assert_eq!(dashboard.ask(AppRequest::GetNotices), AppResponse::Notices { notices: Vec::new() });
}

#[test]
fn the_runtime_has_notices_of_its_own_while_a_dashboard_runs() {
    let test = TestRuntime::start();
    assert_eq!(test.manager.runtime_notice("OpenVRX", "SteamVR runs"), None, "nobody would show it");
    let mut dashboard = Caller::dashboard(&test);
    let notice = test.manager.runtime_notice("OpenVRX", "SteamVR runs").unwrap();
    assert_eq!(dashboard.events(events::NOTICES_CHANGED).iter().map(|e| e.data[0]).collect::<Vec<_>>(), [notice]);
    let AppResponse::Notices { notices } = dashboard.ask(AppRequest::GetNotices) else { panic!() };
    assert_eq!(notices.iter().map(|n| (n.session, n.from.as_str(), n.text.as_str())).collect::<Vec<_>>(), [(0, "OpenVRX", "SteamVR runs")]);
    test.manager.remove_runtime_notice(notice);
    test.manager.remove_runtime_notice(notice);
    assert_eq!(dashboard.events(events::NOTICES_CHANGED).len(), 1);
    assert_eq!(dashboard.ask(AppRequest::GetNotices), AppResponse::Notices { notices: Vec::new() });
}

#[test]
fn openvrxs_own_dashboard_is_no_application() {
    let test = TestRuntime::start();
    let mut news = test.runtime.events().subscribe();
    let dashboard = Caller::dashboard(&test);
    let game = Caller::new(&test, 3, AppKind::Scene);
    // Everything that lists applications asks for these.
    let shown: Vec<u32> = test.manager.application_sessions().iter().map(|s| s.session).collect();
    assert_eq!(shown, vec![game.session]);
    assert_eq!(test.manager.sessions().len(), 2, "the runtime itself still knows both");
    let session = dashboard.session;
    dashboard.leave();
    game.leave();
    let mut told = Vec::new();
    while let Ok(event) = news.try_recv() {
        match event {
            RuntimeEvent::ApplicationLaunched { app_key, .. } => told.push(format!("{app_key} started")),
            RuntimeEvent::ApplicationExited { app_key } => told.push(format!("{app_key} ended")),
            _ => {}
        }
    }
    assert_eq!(told, ["app.3 started", "app.3 ended"], "nothing is said about session {session}");
}
