//! What programs draw, with Vulkan.
//!
//! They open textures and announce frames with `openvrx-vulkan` directly: what
//! is tested here is the runtime's side.  `openvrx-client` has tests of its own
//! for programs that bring their own device.

use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Instant;

use openvrx_client::runtime::RuntimeLink;
use openvrx_client::session::{Overlay, Session};
use openvrx_client::swapchain::Swapchain;
use openvrx_client::views::ViewSetup;
use openvrx_client::ClientError;
use openvrx_ipc::protocol::ClientKind;
use openvrx_ipc::session::{AppApi, AppErrorCode, AppKind, OverlayPurpose, SwapchainRequest};
use openvrx_ipc::shared::{FrameSubmission, SessionState};
use openvrx_sessions::testing::{wait_until, TestRuntime, HEADSET};
use openvrx_vulkan::announcer::Announcer;
use openvrx_vulkan::ash::vk::Format;
use openvrx_vulkan::{share, CardChoice, Context, Device, DeviceRequest, Image, Instance, InstanceRequest, View, ViewRequest};

use super::{connect, SECOND};

const RGBA8: u32 = 28;

/// The images of a swapchain.
pub struct Chain {
    pub swapchain: Arc<Swapchain>,
    images: Vec<Arc<Image>>,
}

/// A program with a Vulkan device.
pub struct Program {
    pub session: Arc<Session>,
    context: Arc<Context>,
    announcer: Announcer,
    signalled: AtomicU64,
}

impl Program {
    pub fn start(key: &str, kind: AppKind) -> Self {
        Self::on(connect(key, ClientKind::Application), kind)
    }

    pub fn on(link: Arc<RuntimeLink>, kind: AppKind) -> Self {
        let session = link.open_session(AppApi::OpenXr, kind, None).expect("a session");
        let number = link.display().expect("a display").adapter_luid.expect("the compositor has a card");
        let instance = Instance::new(&InstanceRequest { name: c"openvrx test program", ..Default::default() }).expect("Vulkan");
        let device = Device::open(&instance, CardChoice::Number(number), &DeviceRequest::default()).expect("the compositor's card");
        let announcer = Announcer::new(&device, session.take_fence().expect("the fence").into_number()).expect("an announcer");
        Self { session, context: Context::new(&device).expect("a context"), announcer, signalled: AtomicU64::new(0) }
    }

    pub fn swapchain(&self, width: u32, height: u32, slices: u32) -> Chain {
        let (swapchain, handles, _) = self.session.create_swapchain(SwapchainRequest::new(width, height, slices, RGBA8)).expect("a swapchain");
        let open = |handle| share::open(self.context.device(), handle).expect("a texture of the compositor");
        Chain { swapchain, images: handles.into_iter().map(open).collect() }
    }

    /// Fill one slice of an image.
    fn clear(&self, chain: &Chain, image: u32, slice: u32, color: [f32; 4]) {
        let request = ViewRequest::target(Format::R8G8B8A8_UNORM, slice, 0);
        self.context.clear(&View::new(&chain.images[image as usize], &request).expect("a view"), color);
    }

    /// Hand everything to the card.  Returns the number the runtime waits for.
    fn signal(&self) -> u64 {
        self.context.flush().expect("work for the card");
        let number = self.signalled.fetch_add(1, Ordering::AcqRel) + 1;
        self.announcer.signal(number).expect("a signal");
        number
    }

    /// Draw one frame in two colours.  Returns its number, the index of the
    /// image and the ticket's display time.
    pub fn frame(&self, chain: &Chain, left: [f32; 4], right: [f32; 4]) -> Result<(u64, u32, u64), ClientError> {
        let ticket = self.session.wait_frame(2 * SECOND)?;
        self.session.begin_frame(ticket.index);
        let link = self.session.link();
        let display = link.display().expect("a display");
        let views = ViewSetup::new(&display.geometry, &self.session.limits());
        let head = link.device_pose(HEADSET).predict(ticket.display_time_ns);
        let image = chain.swapchain.next_image(2 * SECOND)?;
        self.clear(chain, image, 0, left);
        self.clear(chain, image, 1, right);
        let fence_value = self.signal();
        let images = [chain.swapchain.image_ref(image, 0), chain.swapchain.image_ref(image, 1)];
        let mut submission = FrameSubmission { frame: ticket.index, display_time_ns: ticket.display_time_ns, fence_value, ..Default::default() };
        assert!(submission.push(views.projection_layer(images, [[0.0, 0.0, 1.0, 1.0]; 2], &head, 0)));
        Ok((self.session.submit(submission), image, ticket.display_time_ns))
    }

    /// Show something white on an overlay.  Returns what holds its images.
    pub fn fill(&self, overlay: &Overlay) -> Chain {
        let chain = self.swapchain(8, 8, 1);
        let image = chain.swapchain.next_image(SECOND).unwrap();
        self.clear(&chain, image, 0, [1.0; 4]);
        overlay.set_image(&chain.swapchain, image, 0, self.signal()).unwrap();
        chain
    }
}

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
    assert_eq!(test.compositor.scene(), Some(session.id()));

    let chain = program.swapchain(64, 48, 2);
    for n in 1..=20u64 {
        let shade = n as f32 / 20.0;
        let (number, image, display_time) = program.frame(&chain, [shade, 0.0, 0.0, 1.0], [0.0, shade, 0.0, 1.0]).expect("a frame");
        assert_eq!(number, n);
        wait_until("the frame is taken over", || test.compositor.last_frame(session.id()).is_some_and(|f| f.number == n));
        assert_eq!(test.compositor.last_frame(session.id()).unwrap().display_time_ns, display_time);
        let left = test.compositor.read_pixel(session.id(), chain.swapchain.image_ref(image, 0), 5, 7).unwrap();
        let right = test.compositor.read_pixel(session.id(), chain.swapchain.image_ref(image, 1), 63, 47).unwrap();
        assert!(is_shade(left[0], shade) && is_shade(right[1], shade), "{left:?} and {right:?} instead of {shade}");
        assert_eq!([left[1], left[2], left[3], right[0], right[2], right[3]], [0, 0, 255, 0, 0, 255]);
    }
    wait_until("the program hears of it", || session.stats().shown == 20);
    // A frame that the card never finishes is never shown, and holds nobody up.
    session.submit(FrameSubmission { fence_value: 1 << 40, ..Default::default() });
    program.frame(&chain, [0.0; 4], [0.0; 4]).unwrap();
    wait_until("the one after it is taken over", || test.compositor.last_frame(session.id()).is_some_and(|f| f.number == 22));
    assert_eq!(session.stats().fresh, 21);

    let id = session.id();
    drop((chain, program));
    wait_until("the session is gone", || test.manager.sessions().is_empty());
    assert_eq!(test.compositor.scene(), None);
    assert!(test.compositor.stats(id).is_none());
}

#[test]
fn overlays_show_their_images() {
    let test = TestRuntime::start();
    let program = Program::start("overlay", AppKind::Overlay);
    let overlay = program.session.create_overlay("test.overlay", "Test", OverlayPurpose::World).expect("an overlay");
    // Far more pictures than there are images.
    let chain = program.swapchain(16, 16, 1);
    for n in 0..30u32 {
        let image = chain.swapchain.next_image(SECOND).expect("an image is free again");
        let shade = n as f32 / 30.0;
        program.clear(&chain, image, 0, [0.0, 0.0, shade, 1.0]);
        overlay.set_image(&chain.swapchain, image, 0, program.signal()).unwrap();
        wait_until("the picture is taken over", || test.compositor.overlays()[0].image.is_some_and(|i| i.update == u64::from(n) + 1));
        let pixel = test.compositor.read_pixel(program.session.id(), chain.swapchain.image_ref(image, 0), 3, 3).unwrap();
        assert!(is_shade(pixel[2], shade), "{pixel:?} instead of {shade}");
    }
    drop(overlay);
    assert!(test.compositor.overlays().is_empty());
}

/// Textures and fences are passed on, and nothing of them stays behind in the
/// runtime.
#[test]
fn swapchains_leave_no_descriptors_behind() {
    let _test = TestRuntime::start();
    let program = Program::start("swapchains", AppKind::Overlay);
    let error = program.session.create_swapchain(SwapchainRequest::new(8, 8, 1, 45)).map(|_| ()).expect_err("can't be shared");
    assert_eq!(error.code(), Some(AppErrorCode::UnsupportedFormat));
    let open = || std::fs::read_dir("/proc/self/fd").unwrap().count();
    drop(program.swapchain(16, 16, 2));
    let before = open();
    for _ in 0..20 {
        drop(program.swapchain(16, 16, 2));
    }
    // This process is the runtime and the program at once.
    wait_until("both sides have let go", || open() <= before + 4);
}

/// Whoever has ended is noticed at once, without its connection's help: that
/// stays open here, in a child of the program.
#[test]
fn a_program_that_dies_is_noticed_by_its_process() {
    const CHILD: &str = "OPENVRX_TEST_DIES";
    if std::env::var_os(CHILD).is_some() {
        let program = Program::start("dies", AppKind::Scene);
        // Descriptors with this mark stay open in programs that are started.
        // SAFETY: plain calls on descriptors of this process.
        for file in 3..256 {
            unsafe { libc::fcntl(file, libc::F_SETFD, 0) };
        }
        let quiet = || Stdio::null();
        let sleeper = Command::new("sleep").arg("60").stdin(quiet()).stdout(quiet()).stderr(quiet()).spawn().expect("a child");
        eprintln!("sleeper {}", sleeper.id());
        std::mem::forget(program);
        // SAFETY: ends this process at once, as a crash does.
        unsafe { libc::_exit(3) };
    }
    let test = TestRuntime::start();
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args(["a_program_that_dies_is_noticed_by_its_process", "--nocapture", "--test-threads=1"])
        .env(CHILD, "1")
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .expect("a child");
    let said = std::io::read_to_string(child.stderr.take().unwrap()).expect("what it said");
    assert_eq!(child.wait().unwrap().code(), Some(3), "{said}");
    let sleeper = said.lines().find_map(|line| line.strip_prefix("sleeper ")?.parse::<libc::pid_t>().ok()).expect("its child");
    let given_up = Instant::now() + 3 * SECOND;
    let given = |test: &TestRuntime| test.manager.sessions().iter().all(|session| session.state == SessionState::Stopping);
    while !given(&test) && Instant::now() < given_up {
        std::thread::sleep(SECOND / 100);
    }
    let noticed = given(&test);
    // SAFETY: only asks about a process that this test has started, and ends it.
    let waited = unsafe { libc::kill(sleeper, 0) == 0 && libc::kill(sleeper, libc::SIGKILL) == 0 };
    assert!(waited, "nothing held the connection open");
    assert!(noticed, "nobody noticed");
    wait_until("the session goes with its connection", || test.manager.sessions().is_empty());
}
