//! Programs against a whole runtime: real pipe, real shared memory, real
//! textures (of Microsoft's software renderer), and a compositor that shows
//! nothing but takes frames like the real one.

#![cfg(windows)]

use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::{Duration, Instant};

use glam::{Quat, Vec3};
use openvrx_client::graphics::d3d11::Direct3D11;
use openvrx_client::graphics::{GraphicsDevice, OpenSwapchain};
use openvrx_client::identity::AppIdentity;
use openvrx_client::runtime::{ConnectOptions, RuntimeLink};
use openvrx_client::session::Session;
use openvrx_client::space::{Space, TrackingSpace};
use openvrx_client::views::ViewSetup;
use openvrx_client::ClientError;
use openvrx_config::RuntimeConfig;
use openvrx_core::components::HapticEvent;
use openvrx_core::pose::Pose;
use openvrx_core::properties::{id as prop, PropertyValue};
use openvrx_core::time::shared_now_ns;
use openvrx_ipc::events;
use openvrx_ipc::protocol::ClientKind;
use openvrx_ipc::server::ClientIdentity;
use openvrx_ipc::session::{
    AppApi, AppErrorCode, AppKind, AppRequest, AppResponse, KeyboardRequest, OverlayAnchor, OverlayPurpose, OverlayState, SceneState, SessionRequest,
    SwapchainRequest,
};
use openvrx_ipc::shared::{FrameSubmission, SessionState, DEVICE_POSE_VALID, RUNTIME_DASHBOARD_OPEN};
use openvrx_sessions::testing::{wait_until, TestOptions, TestRuntime, HEADSET, LEFT, RIGHT};
use windows::Win32::Graphics::Direct3D::{D3D_DRIVER_TYPE_WARP, D3D_FEATURE_LEVEL_11_0, D3D_FEATURE_LEVEL_11_1};
use windows::Win32::Graphics::Direct3D11::{
    D3D11CreateDevice, ID3D11Device, ID3D11DeviceContext, ID3D11RenderTargetView, ID3D11Texture2D, D3D11_CREATE_DEVICE_BGRA_SUPPORT,
    D3D11_RENDER_TARGET_VIEW_DESC, D3D11_RTV_DIMENSION_TEXTURE2DARRAY, D3D11_SDK_VERSION, D3D11_TEX2D_ARRAY_RTV,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT;

const RGBA8: u32 = 28;
const SECOND: Duration = Duration::from_secs(1);

fn connect(key: &str, client: ClientKind) -> Arc<RuntimeLink> {
    let identity = AppIdentity { app_key: key.into(), name: key.into(), ..AppIdentity::current() };
    let mut options = ConnectOptions::application(identity, false);
    options.client = client;
    // The server may still be opening its pipe.
    let deadline = Instant::now() + 5 * SECOND;
    loop {
        match RuntimeLink::connect(&options) {
            Err(ClientError::NotRunning) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(5)),
            other => return other.expect("a connection"),
        }
    }
}

/// A program with a Direct3D 11 device.
struct Program {
    session: Arc<Session>,
    graphics: Direct3D11,
    device: ID3D11Device,
    context: ID3D11DeviceContext,
}

impl Program {
    fn start(key: &str, kind: AppKind) -> Self {
        Self::on(connect(key, ClientKind::Application), kind)
    }

    fn on(link: Arc<RuntimeLink>, kind: AppKind) -> Self {
        let session = link.open_session(AppApi::OpenXr, kind, None).expect("a session");
        let (mut device, mut context) = (None, None);
        unsafe {
            D3D11CreateDevice(
                None,
                D3D_DRIVER_TYPE_WARP,
                None,
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                Some(&[D3D_FEATURE_LEVEL_11_1, D3D_FEATURE_LEVEL_11_0]),
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                Some(&mut context),
            )
            .expect("the software renderer");
        }
        let device = device.unwrap();
        let graphics = Direct3D11::new(&device).expect("a usable device");
        graphics.import_fence(session.take_fence().expect("the fence")).expect("the fence opens");
        Self { session, graphics, device, context: context.unwrap() }
    }

    fn swapchain(&self, width: u32, height: u32, slices: u32) -> OpenSwapchain {
        self.session.open_swapchain(&self.graphics, SwapchainRequest::new(width, height, slices, RGBA8)).expect("a swapchain")
    }

    /// Fill one slice of an image.
    fn clear(&self, chain: &OpenSwapchain, image: u32, slice: u32, color: [f32; 4]) {
        unsafe {
            let raw = chain.images.native()[image as usize] as *mut std::ffi::c_void;
            let texture = <ID3D11Texture2D as windows::core::Interface>::from_raw_borrowed(&raw).expect("a texture");
            let desc = D3D11_RENDER_TARGET_VIEW_DESC {
                Format: DXGI_FORMAT(RGBA8 as i32),
                ViewDimension: D3D11_RTV_DIMENSION_TEXTURE2DARRAY,
                Anonymous: windows::Win32::Graphics::Direct3D11::D3D11_RENDER_TARGET_VIEW_DESC_0 {
                    Texture2DArray: D3D11_TEX2D_ARRAY_RTV { MipSlice: 0, FirstArraySlice: slice, ArraySize: 1 },
                },
            };
            let mut view: Option<ID3D11RenderTargetView> = None;
            self.device.CreateRenderTargetView(texture, Some(&desc), Some(&mut view)).expect("a view");
            self.context.ClearRenderTargetView(&view.unwrap(), &color);
        }
    }

    /// Draw one frame in two colours.  Returns its number, the index of the
    /// image and the ticket's display time.
    fn frame(&self, chain: &OpenSwapchain, left: [f32; 4], right: [f32; 4]) -> Result<(u64, u32, u64), ClientError> {
        let ticket = self.session.wait_frame(2 * SECOND)?;
        self.session.begin_frame(ticket.index);
        let link = self.session.link();
        let display = link.display().expect("a display");
        let views = ViewSetup::new(&display.geometry, &self.session.limits());
        let head = link.device_pose(HEADSET).predict(ticket.display_time_ns);
        let image = chain.swapchain.next_image(2 * SECOND)?;
        self.clear(chain, image, 0, left);
        self.clear(chain, image, 1, right);
        let fence_value = self.session.signal(&self.graphics)?;
        let images = [chain.swapchain.image_ref(image, 0), chain.swapchain.image_ref(image, 1)];
        let mut submission = FrameSubmission { frame: ticket.index, display_time_ns: ticket.display_time_ns, fence_value, ..Default::default() };
        assert!(submission.push(views.projection_layer(images, [[0.0, 0.0, 1.0, 1.0]; 2], &head, 0)));
        Ok((self.session.submit(submission), image, ticket.display_time_ns))
    }
}

/// Renderers may round a half up or down.
fn is_shade(byte: u8, shade: f32) -> bool {
    (f32::from(byte) - shade * 255.0).abs() < 0.51
}

#[test]
fn what_a_program_draws_arrives() {
    let test = TestRuntime::start();
    let program = Program::start("draws", AppKind::Scene);
    let session = &program.session;
    wait_until("the program may begin", || session.state() == SessionState::Ready);
    session.set_running(true);
    wait_until("the program has the user's attention", || session.state() == SessionState::Focused);
    assert_eq!(test.manager.publisher().block().focused_session.load(Ordering::Acquire), session.id());
    assert_eq!(test.compositor.scene(), Some(session.id()));

    let chain = program.swapchain(64, 48, 2);
    for n in 1..=20u64 {
        let shade = n as f32 / 20.0;
        let (number, image, _) = program.frame(&chain, [shade, 0.0, 0.0, 1.0], [0.0, shade, 0.0, 1.0]).expect("a frame");
        assert_eq!(number, n);
        wait_until("the frame is taken over", || test.compositor.last_frame(session.id()).is_some_and(|f| f.number == n));
        let left = test.compositor.read_pixel(session.id(), chain.swapchain.image_ref(image, 0), 5, 7).unwrap();
        let right = test.compositor.read_pixel(session.id(), chain.swapchain.image_ref(image, 1), 63, 47).unwrap();
        assert!(is_shade(left[0], shade) && is_shade(right[1], shade), "{left:?} and {right:?} instead of {shade}");
        assert_eq!([left[1], left[2], left[3], right[0], right[2], right[3]], [0, 0, 255, 0, 0, 255]);
    }
    let frame = test.compositor.last_frame(session.id()).unwrap();
    assert_eq!(frame.layer_count, 1);
    let eyes = frame.layers[0].views;
    let distance = eyes[0].pose.translation().distance(eyes[1].pose.translation());
    assert!((distance - 0.063).abs() < 1e-4, "{distance} m between the eyes");
    assert!((eyes[0].pose.position[1] - 1.7).abs() < 1e-3);
    assert_eq!(session.stats().shown, 20);

    let summary = test.manager.sessions();
    assert_eq!(summary.len(), 1);
    assert_eq!((summary[0].app_key.as_str(), summary[0].pid, summary[0].state), ("draws", std::process::id(), SessionState::Focused));
    let id = session.id();
    drop((chain, program));
    wait_until("the session is gone", || test.manager.sessions().is_empty());
    assert_eq!(test.compositor.scene(), None);
    assert!(test.compositor.stats(id).is_none());
}

#[test]
fn limits_reach_a_running_program() {
    let key = "limited";
    let test = TestRuntime::start();
    let program = Program::start(key, AppKind::Scene);
    program.session.set_running(true);
    wait_until("the program runs", || program.session.state() == SessionState::Focused);
    let before = program.session.limits();
    assert_eq!((before.generation, before.world_scale, before.field_of_view, before.frame_rate_cap), (1, 1.0, 1.0, 0.0));
    let display = program.session.link().display().unwrap();
    let full = ViewSetup::new(&display.geometry, &before).render_size;
    assert_eq!(full, display.geometry.recommended_size);

    let mut config = RuntimeConfig::default();
    let profile = config.applications.entry(key.into()).or_default();
    // A world half as large: the user is twice as large.
    profile.world_scale = Some(0.5);
    profile.field_of_view = Some(0.8);
    profile.render_scale = Some(0.5);
    profile.frame_rate_cap = Some(45.0);
    test.manager.set_config(&config);
    let limits = program.session.limits();
    assert_eq!((limits.generation, limits.world_scale, limits.field_of_view, limits.frame_rate_cap), (2, 0.5, 0.8, 45.0));
    let size = ViewSetup::new(&display.geometry, &limits).render_size;
    assert!(size[0] * 2 < full[0] && size[1] * 2 < full[1], "{size:?} of {full:?}");
    // A program can ask before it has a session, and hears of its own.
    let limits_of = |key| match connect(key, ClientKind::Application).app(AppRequest::GetLimits).unwrap() {
        AppResponse::Limits(limits) => (limits.render_scale, limits.world_scale),
        other => panic!("{other:?}"),
    };
    assert_eq!((limits_of(key), limits_of("another")), ((0.5, 0.5), (1.0, 1.0)));
    // The settings count whichever of its keys a program goes by.
    assert_eq!(limits_of("also.limited"), (0.5, 0.5));
    // The same settings again change nothing.
    test.manager.set_config(&config);
    assert_eq!(program.session.limits().generation, 2);

    // Half the rate of the display, so every frame is at least two
    // refreshes after the last.
    let chain = program.swapchain(32, 32, 2);
    program.frame(&chain, [0.0; 4], [0.0; 4]).unwrap();
    let (_, _, mut last) = program.frame(&chain, [0.0; 4], [0.0; 4]).unwrap();
    for _ in 0..10 {
        let (_, _, display_time) = program.frame(&chain, [0.0; 4], [0.0; 4]).unwrap();
        assert!(display_time - last > 21_000_000, "only {} ms between two frames", (display_time - last) / 1_000_000);
        last = display_time;
    }

    // Poses as the program sees them: the world is half as large because
    // its user is twice as large.
    let link = program.session.link();
    let tracking = TrackingSpace::new(&link.block().room.load(), limits.world_scale);
    let head = tracking.to_app(Space::Standing, &link.device_pose(HEADSET).placement);
    assert!((head.position[1] - 3.4).abs() < 1e-3, "{head:?}");
}

fn identity(connection: u64, pid: u32, kind: ClientKind) -> ClientIdentity {
    ClientIdentity { connection, kind, app_key: format!("app{connection}"), pid: Some(pid) }
}

fn open(test: &TestRuntime, who: &ClientIdentity, kind: AppKind) -> u32 {
    let request = SessionRequest { api: AppApi::OpenVr, kind, name: who.app_key.clone(), executable: String::new(), app_key: who.app_key.clone() };
    match test.manager.handle(who, AppRequest::OpenSession(request)) {
        AppResponse::Session(grant) => grant.session,
        other => panic!("{other:?}"),
    }
}

fn state_of(test: &TestRuntime, session: u32) -> SessionState {
    test.manager.sessions().into_iter().find(|s| s.session == session).expect("the session").state
}

fn refused(response: AppResponse) -> AppErrorCode {
    match response {
        AppResponse::Failed { code, .. } => code,
        other => panic!("this should have been refused: {other:?}"),
    }
}

#[test]
fn the_newest_program_replaces_the_one_before() {
    let test = TestRuntime::start();
    // Processes that don't exist: nothing can be put into them, but nothing
    // is done with them either.
    let (first, second) = (identity(901, 4_000_000_001, ClientKind::Application), identity(902, 4_000_000_005, ClientKind::Application));
    let overlay = identity(903, 4_000_000_009, ClientKind::Application);
    let a = open(&test, &first, AppKind::Scene);
    let o = open(&test, &overlay, AppKind::Overlay);
    wait_until("the first one is ready", || state_of(&test, a) == SessionState::Ready);
    let mut cursor = test.manager.publisher().block().events.newest.load(Ordering::Acquire);
    let b = open(&test, &second, AppKind::Scene);
    assert_eq!(state_of(&test, a), SessionState::Stopping);
    assert_eq!(state_of(&test, b), SessionState::Ready);
    wait_until("overlays run beside it", || state_of(&test, o) == SessionState::Focused);
    assert_eq!(test.compositor.scene(), Some(b));
    let event = std::iter::from_fn(|| {
        let event = test.manager.publisher().block().events.after(cursor)?;
        cursor = event.number;
        Some(event)
    })
    .find(|e| e.kind == events::SCENE_APPLICATION_CHANGED)
    .expect("everybody hears about it");
    assert_eq!(event.data[..2], [4_000_000_005, 4_000_000_001]);

    // One session for each connection, and none for strangers.
    let again = SessionRequest { api: AppApi::OpenVr, kind: AppKind::Scene, name: "x".into(), executable: "".into(), app_key: "x".into() };
    assert_eq!(refused(test.manager.handle(&second, AppRequest::OpenSession(again))), AppErrorCode::AlreadyExists);
    let stranger = identity(999, 1, ClientKind::Application);
    assert_eq!(refused(test.manager.handle(&stranger, AppRequest::CloseSession)), AppErrorCode::NoSession);

    test.manager.client_gone(902);
    assert_eq!(test.compositor.scene(), None, "a program that is quitting doesn't come back");
    test.manager.client_gone(901);
    test.manager.client_gone(903);
    assert!(test.manager.sessions().is_empty());
}

#[test]
fn programs_that_draw_nothing_have_sessions_too() {
    let test = TestRuntime::start();
    let quiet = identity(904, 904, ClientKind::Application);
    assert_eq!(test.manager.program_on(904), None);
    open(&test, &quiet, AppKind::Background);
    assert_eq!(test.manager.program_on(904), Some((AppKind::Background, "app904".into())));
    test.manager.client_gone(904);
    assert_eq!(test.manager.program_on(904), None);
    for (number, kind) in [AppKind::Utility, AppKind::Background].into_iter().enumerate() {
        let link = connect(&format!("quiet.{number}"), ClientKind::Application);
        let session = link.open_session(AppApi::OpenVr, kind, Some("Quiet")).unwrap();
        test.manager.tick();
        assert_eq!(session.state(), SessionState::Ready);
        // There is nothing to wait for, so it says so instead of hanging.
        assert!(session.wait_frame(Duration::from_millis(50)).is_err());
        let summaries = test.manager.sessions();
        assert!(summaries.iter().any(|s| s.session == session.id() && s.kind == kind), "{summaries:?}");
        drop(session);
        let deadline = Instant::now() + Duration::from_secs(5);
        while !test.manager.sessions().is_empty() {
            assert!(Instant::now() < deadline, "the session stays");
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}

#[test]
fn unplugging_the_headset_pauses_programs() {
    let test = TestRuntime::start();
    let program = Program::start("unplugged", AppKind::Scene);
    program.session.set_running(true);
    wait_until("the program runs", || program.session.state() == SessionState::Focused);
    test.set_connected(HEADSET, false);
    wait_until("the program pauses", || program.session.state() == SessionState::Idle);
    assert!(program.session.link().display().is_none() || !program.session.link().device_pose(HEADSET).has(DEVICE_POSE_VALID));
    test.set_connected(HEADSET, true);
    wait_until("the program goes on", || program.session.state() == SessionState::Focused);

    // Another refresh rate reaches the program and the tickets.
    test.display().change(|g| g.refresh_hz = 144.0);
    wait_until("the program learns the new rate", || program.session.link().display().is_some_and(|d| d.geometry.refresh_hz == 144.0));
    let chain = program.swapchain(32, 32, 2);
    wait_until("frames come at the new rate", || {
        program.frame(&chain, [0.0; 4], [0.0; 4]).unwrap();
        let refresh = program.session.link().block().display.load().refresh_ns;
        refresh.abs_diff(1_000_000_000 / 144) < 1000
    });
}

#[test]
fn a_changed_property_is_no_reason_to_read_the_display_again() {
    let test = TestRuntime::start();
    let program = Program::start("display", AppKind::Scene);
    let link = program.session.link();
    let before = link.display().expect("a display");
    test.set_property(HEADSET, prop::DISPLAY_FREQUENCY, PropertyValue::float(81.0));
    let told = |hz: f32| link.device(HEADSET).and_then(|d| d.properties.get(prop::DISPLAY_FREQUENCY)?.as_float()) == Some(hz);
    wait_until("the property arrives", || told(81.0));
    // Longer than a program waits before it asks again.
    std::thread::sleep(Duration::from_millis(150));
    assert!(Arc::ptr_eq(&before, &link.display().expect("a display")), "thousands of numbers were read for one property");
    test.display().change(|g| g.eyes[0].distortion.points[0].red[0] = 0.25);
    wait_until("another lens arrives", || link.display().is_some_and(|d| d.geometry.eyes[0].distortion.points[0].red[0] == 0.25));
}

#[test]
fn a_game_is_no_longer_being_started_once_it_draws_steadily() {
    let test = TestRuntime::start();
    let program = Program::start("steady", AppKind::Scene);
    program.session.set_running(true);
    let chain = program.swapchain(32, 32, 3);
    let start = Instant::now();
    while test.manager.is_launching() {
        assert!(start.elapsed() < 30 * SECOND, "it draws, and nobody notices");
        program.frame(&chain, [0.0; 4], [0.0; 4]).unwrap();
    }
    assert!(start.elapsed() > 2 * SECOND, "a few pictures aren't steady: {:?}", start.elapsed());
}

#[test]
fn overlays_show_their_images() {
    let test = TestRuntime::start();
    let program = Program::start("overlay", AppKind::Overlay);
    let overlay = program.session.create_overlay("test.overlay", "Test", OverlayPurpose::World).expect("an overlay");
    let taken = program.session.create_overlay("test.overlay", "Again", OverlayPurpose::World).expect_err("a key is used once");
    assert_eq!(taken.code(), Some(AppErrorCode::AlreadyExists));

    let mut state = OverlayState { visible: true, width_m: 1.5, ..OverlayState::default() };
    overlay.set_state(&state).unwrap();
    assert_eq!(test.compositor.overlays()[0].state, state);
    state.width_m = f32::NAN;
    assert_eq!(overlay.set_state(&state).unwrap_err().code(), Some(AppErrorCode::Invalid));
    state.width_m = 1.5;
    state.anchor = OverlayAnchor::Device { index: 64, transform: Default::default() };
    assert_eq!(overlay.set_state(&state).unwrap_err().code(), Some(AppErrorCode::Invalid));

    // Far more pictures than there are images.
    let chain = program.swapchain(16, 16, 1);
    for n in 0..30u32 {
        let image = chain.swapchain.next_image(SECOND).expect("an image is free again");
        let shade = n as f32 / 30.0;
        program.clear(&chain, image, 0, [0.0, 0.0, shade, 1.0]);
        let fence = program.session.signal(&program.graphics).unwrap();
        overlay.set_image(&chain.swapchain, image, 0, fence).unwrap();
        wait_until("the picture is taken over", || test.compositor.overlays()[0].image.is_some_and(|i| i.update == u64::from(n) + 1));
        let pixel = test.compositor.read_pixel(program.session.id(), chain.swapchain.image_ref(image, 0), 3, 3).unwrap();
        assert!(is_shade(pixel[2], shade), "{pixel:?} instead of {shade}");
    }
    drop(overlay);
    assert!(test.compositor.overlays().is_empty());
}

#[test]
fn the_dashboard_shows_the_pages_of_programs() {
    let test = TestRuntime::start();
    assert!(test.manager.show_dashboard(true).is_err(), "there is none yet");
    let game = Program::start("game", AppKind::Scene);
    game.session.set_running(true);
    wait_until("the game runs", || game.session.state() == SessionState::Focused);

    let other = Program::start("music", AppKind::Overlay);
    let refused = other.session.create_overlay("fake", "Fake dashboard", OverlayPurpose::Dashboard).expect_err("not for everybody");
    assert_eq!(refused.code(), Some(AppErrorCode::NotAllowed));
    let page = other.session.create_overlay("music.page", "Music", OverlayPurpose::DashboardPage).unwrap();
    let icon = other.session.create_overlay("music.icon", "Music", OverlayPurpose::DashboardIcon { page: page.id() }).unwrap();
    page.set_state(&OverlayState { visible: true, width_m: 9.0, color: [1.0, 1.0, 1.0, 0.5], ..OverlayState::default() }).unwrap();
    assert!(!test.compositor.overlays().iter().any(|o| o.state.visible), "nobody shows it yet");

    let dashboard = Program::on(connect("dashboard", ClientKind::ControlPanel), AppKind::Overlay);
    let panel = dashboard.session.create_overlay("openvrx.dashboard", "Dashboard", OverlayPurpose::Dashboard).unwrap();
    let AppResponse::DashboardPages { pages } = dashboard.session.link().app(AppRequest::GetDashboardPages).unwrap() else { panic!() };
    assert_eq!(pages.len(), 1);
    assert_eq!((pages[0].overlay, pages[0].name.as_str(), pages[0].icon), (page.id(), "Music", None), "its icon is still empty");
    let chain = other.swapchain(8, 8, 1);
    let image = chain.swapchain.next_image(SECOND).unwrap();
    other.clear(&chain, image, 0, [1.0; 4]);
    icon.set_image(&chain.swapchain, image, 0, other.session.signal(&other.graphics).unwrap()).unwrap();
    let AppResponse::DashboardPages { pages } = dashboard.session.link().app(AppRequest::GetDashboardPages).unwrap() else { panic!() };
    assert_eq!(pages[0].icon, Some(icon.id()));

    // The dashboard places the page; its program keeps its looks.
    let placed = OverlayState { visible: true, width_m: 1.2, color: [1.0, 1.0, 1.0, 0.8], ..OverlayState::default() };
    dashboard.session.link().tell(AppRequest::SetOverlay { overlay: page.id(), state: placed.clone() }).unwrap();
    let shown = test.compositor.overlays().into_iter().find(|o| o.setup.id == page.id()).unwrap().state;
    assert_eq!((shown.visible, shown.width_m), (true, 1.2));
    assert!((shown.color[3] - 0.4).abs() < 1e-6);
    // But not everybody may place it.
    let error = game.session.link().tell(AppRequest::SetOverlay { overlay: page.id(), state: placed.clone() }).unwrap_err();
    assert_eq!(error.code(), Some(AppErrorCode::NotFound));
    // Nor an overlay that is none of its pages.
    let world = other.session.create_overlay("music.world", "World", OverlayPurpose::World).unwrap();
    assert!(dashboard.session.link().tell(AppRequest::SetOverlay { overlay: world.id(), state: placed }).is_err());

    // Clicks reach the page's program only.
    let link = other.session.link();
    let (mut cursor, mut game_cursor) = (link.newest_event(), link.newest_event());
    let data = [1, 2, 3, 4, 5, 6, 7, 8];
    dashboard.session.link().tell(AppRequest::SendOverlayEvent { overlay: page.id(), kind: events::MOUSE_BUTTON_DOWN, data }).unwrap();
    let event = link.next_event(&mut cursor, other.session.id()).expect("the click");
    assert_eq!((event.kind, event.overlay, event.data), (events::MOUSE_BUTTON_DOWN, page.id(), data));
    assert_eq!(game.session.link().next_event(&mut game_cursor, game.session.id()), None);
    let error = link.tell(AppRequest::SendOverlayEvent { overlay: page.id(), kind: 300, data }).unwrap_err();
    assert_eq!(error.code(), Some(AppErrorCode::NotAllowed));

    // The system button opens it, and the game waits.
    test.set_input(LEFT, "/input/system/click", 1.0);
    test.set_input(LEFT, "/input/system/click", 0.0);
    wait_until("the dashboard is open", || test.manager.dashboard_open());
    wait_until("the game has no input", || game.session.state() == SessionState::Visible);
    assert_ne!(link.block().flags.load(Ordering::Acquire) & RUNTIME_DASHBOARD_OPEN, 0);
    let event = HapticEvent { duration_secs: 0.1, frequency_hz: 100.0, amplitude: 1.0 };
    game.session.link().trigger_haptic(LEFT, None, event).expect("no error for the game");
    assert!(test.vibrations().is_empty(), "but no vibration either");
    test.manager.show_dashboard(false).unwrap();
    wait_until("the game goes on", || game.session.state() == SessionState::Focused);
    game.session.link().trigger_haptic(LEFT, None, event).unwrap();
    assert_eq!(test.vibrations().len(), 1);
    // The user turned vibration off: the game hears no error and nothing
    // vibrates.
    let before = test.config();
    let mut quiet = before.clone();
    quiet.controllers.haptics = false;
    test.manager.set_config(&quiet);
    game.session.link().trigger_haptic(LEFT, None, event).expect("no error for the game");
    assert_eq!(test.vibrations().len(), 1);
    test.manager.set_config(&before);

    // Nor does the game get what is meant for the keyboard, or for an
    // overlay the user points at.
    let running = || match link.app(AppRequest::GetSceneApplication).unwrap() {
        AppResponse::SceneApplication(scene) => (scene.state, scene.key),
        other => panic!("{other:?}"),
    };
    assert_eq!(running(), (SceneState::Running, "game".into()));
    let refused = game.session.link().tell(AppRequest::CaptureInput { captured: true }).unwrap_err();
    assert_eq!(refused.code(), Some(AppErrorCode::NotAllowed));
    let dashboard_asks = |request| dashboard.session.link().tell(request).unwrap();
    game.session.link().tell(AppRequest::ShowKeyboard(KeyboardRequest::default())).unwrap();
    assert_eq!(game.session.state(), SessionState::Visible);
    dashboard_asks(AppRequest::CaptureInput { captured: true });
    dashboard_asks(AppRequest::CloseKeyboard { done: true });
    assert_eq!(game.session.state(), SessionState::Visible);
    dashboard_asks(AppRequest::CaptureInput { captured: false });
    assert_eq!(game.session.state(), SessionState::Focused);
    dashboard_asks(AppRequest::CaptureInput { captured: true });

    // The dashboard ends while it is open: the game must not stay paused.
    test.manager.show_dashboard(true).unwrap();
    drop((panel, dashboard));
    wait_until("the dashboard is closed", || !test.manager.dashboard_open());
    wait_until("the game goes on without it", || game.session.state() == SessionState::Focused);

    // A page goes with its program.
    drop((icon, page, world, chain, other));
    wait_until("the page is gone", || test.compositor.overlays().is_empty());
}

#[test]
fn devices_look_the_same_to_programs() {
    let test = TestRuntime::start();
    let link = connect("devices", ClientKind::Application);
    let right = link.device(RIGHT).expect("the right controller");
    let trigger = right.components.iter().position(|c| c.path == "/input/trigger/value").expect("its trigger");
    test.set_input(RIGHT, "/input/trigger/value", 0.5);
    let cell = &link.block().devices[RIGHT as usize].components[trigger];
    assert_eq!(f32::from_bits(cell.value.load(Ordering::Acquire)), 0.5);

    // A pose that is older than now is moved to where the device will be.
    let moving = Pose { position: Vec3::new(0.0, 1.0, 0.0), linear_velocity: Vec3::new(1.0, 0.0, 0.0), ..Pose::identity_valid() };
    test.set_pose(RIGHT, moving);
    let pose = link.device_pose(RIGHT);
    let ahead = pose.predict(pose.timestamp_ns + 20_000_000);
    assert!((ahead.position[0] - 0.02).abs() < 1e-4, "{ahead:?}");

    // The seated origin moves to where the head is.
    let head = Pose { position: Vec3::new(1.0, 1.25, 2.0), orientation: Quat::from_rotation_y(0.5), ..Pose::identity_valid() };
    test.set_pose(HEADSET, head);
    let mut cursor = link.newest_event();
    link.reset_seated_origin().unwrap();
    assert!(std::iter::from_fn(|| link.next_event(&mut cursor, 0)).any(|e| e.kind == events::SEATED_ORIGIN_RESET));
    let seen = TrackingSpace::new(&link.block().room.load(), 1.0).to_app(Space::Seated, &link.device_pose(HEADSET).placement);
    assert!(seen.translation().length() < 1e-3, "{seen:?}");
    assert_eq!(test.room().seated_origin.unwrap().position, head.position);

    // The boundary, seen from the play area's centre.
    let AppResponse::Boundary { corners } = link.app(AppRequest::GetBoundary).unwrap() else { panic!() };
    assert!(corners.is_empty(), "none was drawn");
    let mut room = test.room();
    room.floor_height = Some(0.1);
    room.play_area_center = Vec3::new(5.0, 0.0, 5.0);
    room.play_area_yaw = 1.0;
    test.set_room(room);
    let AppResponse::Boundary { corners } = link.app(AppRequest::GetBoundary).unwrap() else { panic!() };
    assert_eq!(corners.len(), 4);
    assert!(corners.iter().flatten().all(|c| (c.abs() - 1.0).abs() < 1e-5), "{corners:?}");
    assert_eq!(test.compositor.boundary().corners.len(), 4);
    assert_eq!(test.compositor.boundary().floor, 0.1);

    // While somebody draws another one, their line is shown, and stays when
    // the room changes.
    let line = openvrx_sessions::DrawnLine { points: vec![[0.0, 0.0], [1.0, 0.0]], floor: Some(0.15), wrong: false };
    test.manager.draw_room(Some(line.clone()));
    let mut room = test.room();
    room.floor_height = Some(0.2);
    test.set_room(room);
    let shown = test.compositor.boundary();
    assert_eq!((shown.floor, shown.corners.len(), shown.drawing), (0.2, 4, Some(line)));
    test.manager.draw_room(None);
    assert_eq!(test.compositor.boundary().drawing, None);
}

#[test]
fn programs_notice_when_the_runtime_ends() {
    let test = TestRuntime::start();
    let program = Program::start("survivor", AppKind::Scene);
    program.session.set_running(true);
    let chain = program.swapchain(32, 32, 2);
    program.frame(&chain, [0.0; 4], [0.0; 4]).unwrap();
    let no_runtime = test.end();
    assert!(program.session.should_quit());
    let started = Instant::now();
    let error = loop {
        match program.session.wait_frame(SECOND) {
            Ok(ticket) => program.session.begin_frame(ticket.index),
            Err(error) => break error,
        }
    };
    assert!(matches!(error, ClientError::Disconnected(_) | ClientError::Timeout), "{error:?}");
    assert!(started.elapsed() < 3 * SECOND);
    assert!(!RuntimeLink::is_running());
    drop(no_runtime);
    // The next runtime isn't confused by what the last one left.
    let test = TestRuntime::start();
    let next = Program::start("next", AppKind::Scene);
    wait_until("it works again", || next.session.state() == SessionState::Ready);
    drop((next, test));
}

const CHILD: &str = "OPENVRX_TEST_CHILD";

/// Not a test of its own: [`a_crash_leaves_nothing_behind`] runs it in
/// another process and kills that.
#[test]
fn child_program() {
    if std::env::var_os(CHILD).is_none() {
        return;
    }
    let program = Program::start("child", AppKind::Scene);
    program.session.set_running(true);
    let overlay = program.session.create_overlay("child.overlay", "Child", OverlayPurpose::World).unwrap();
    overlay.set_state(&OverlayState { visible: true, ..Default::default() }).unwrap();
    let chain = program.swapchain(64, 64, 2);
    let end = Instant::now() + 20 * SECOND;
    while Instant::now() < end {
        program.frame(&chain, [0.25, 0.5, 0.75, 1.0], [0.75, 0.5, 0.25, 1.0]).unwrap();
    }
}

#[test]
fn a_crash_leaves_nothing_behind() {
    let test = TestRuntime::start();
    let mut child = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "child_program"])
        .env(CHILD, "1")
        .stdout(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let started = Instant::now();
    let session = loop {
        if let Some(session) = test.manager.sessions().first() {
            break session.clone();
        }
        assert!(started.elapsed() < 10 * SECOND, "the child never came");
        std::thread::sleep(Duration::from_millis(5));
    };
    assert_eq!(session.pid, child.id());
    wait_until("the child draws", || test.compositor.last_frame(session.session).is_some_and(|f| f.number > 10));
    // Its textures belong to another process, and yet its pixels are here.
    let image = test.compositor.last_frame(session.session).unwrap().layers[0].views[0].image;
    assert_eq!(test.compositor.read_pixel(session.session, image, 1, 1).unwrap(), [64, 128, 191, 255]);

    child.kill().unwrap();
    child.wait().unwrap();
    wait_until("the runtime noticed", || test.manager.sessions().is_empty());
    assert!(test.compositor.overlays().is_empty());
    assert_eq!(test.compositor.scene(), None);
    // And the next program runs as if nothing had happened.
    let program = Program::start("after", AppKind::Scene);
    program.session.set_running(true);
    let chain = program.swapchain(32, 32, 2);
    let (number, ..) = program.frame(&chain, [1.0; 4], [1.0; 4]).unwrap();
    wait_until("its frame is shown", || test.compositor.last_frame(program.session.id()).is_some_and(|f| f.number == number));
}

#[test]
fn poses_keep_up_with_the_devices() {
    let test = TestRuntime::with(TestOptions { refresh_hz: 120.0, ..Default::default() });
    let link = connect("latency", ClientKind::Application);
    for n in 1..=200 {
        let x = n as f32 * 0.01;
        let before = shared_now_ns();
        test.set_pose(LEFT, Pose { position: Vec3::new(x, 1.0, 0.0), ..Pose::identity_valid() });
        let pose = link.device_pose(LEFT);
        assert_eq!(pose.placement.position[0], x, "a program reads the pose that was just published");
        assert!((before..=shared_now_ns()).contains(&pose.timestamp_ns), "on the clock that programs use");
    }
}
