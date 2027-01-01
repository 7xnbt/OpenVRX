//! A runtime with a compositor that shows nothing, a program connected to
//! it, and a look at its textures from the compositor's side.

#[cfg_attr(windows, path = "stage/windows.rs")]
#[cfg_attr(target_os = "linux", path = "stage/linux.rs")]
mod reader;

use std::cell::Cell;
use std::sync::Arc;
use std::time::{Duration, Instant};

use openvrx_client::graphics::{GraphicsDevice, OpenSwapchain, SwapchainImages};
use openvrx_client::handles::Fence;
use openvrx_client::identity::AppIdentity;
use openvrx_client::runtime::{ConnectOptions, RuntimeLink};
use openvrx_client::session::Session;
use openvrx_client::views::ViewSetup;
use openvrx_client::{ClientError, Swapchain};
use openvrx_compositor::api::CompositorApi;
use openvrx_compositor::gpu::AdapterChoice;
use openvrx_core::time::shared_now_ns;
use openvrx_ipc::session::{AppApi, AppKind, SwapchainRequest};
use openvrx_ipc::shared::{FrameSubmission, SessionState};
use openvrx_sessions::testing::{wait_until, TestOptions, TestRuntime, HEADSET};

pub use reader::{Reader, Texture};

/// How long anything may take.  Nothing here takes that long unless it hangs,
/// also when the computer is busy with other things.
pub const PATIENCE: Duration = Duration::from_secs(10);

fn connect(key: &str) -> Arc<RuntimeLink> {
    let identity = AppIdentity { app_key: key.into(), name: key.into(), ..AppIdentity::current() };
    let options = ConnectOptions::application(identity, false);
    // The server may still be opening its pipe.
    let deadline = Instant::now() + PATIENCE;
    loop {
        match RuntimeLink::connect(&options) {
            Err(ClientError::NotRunning) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(5)),
            other => return other.expect("a connection"),
        }
    }
}

/// One mip level of one slice.
pub struct Picture {
    pub width: u32,
    pub height: u32,
    pixel_bytes: usize,
    bytes: Vec<u8>,
}

impl Picture {
    /// The bytes of a pixel, counted from where the texture begins.
    pub fn pixel(&self, x: u32, y: u32) -> &[u8] {
        let start = (y * self.width + x) as usize * self.pixel_bytes;
        &self.bytes[start..start + self.pixel_bytes]
    }
}

/// A swapchain that the compositor's side looks into.
pub struct WatchedSwapchain {
    /// As a program has it.
    pub chain: OpenSwapchain,
    /// The same images on the other side.
    pub textures: Vec<Texture>,
}

/// Everything around a program.  Its graphics device is the test's business.
pub struct Stage {
    // Dropped first: the session says goodbye to a runtime that still runs.
    pub session: Arc<Session>,
    pub reader: Reader,
    fence: Cell<Option<Fence>>,
    pub test: TestRuntime,
}

impl Stage {
    /// Start a runtime on `adapter` and connect a program to it.
    pub fn open(key: &str, adapter: AdapterChoice) -> Self {
        // Whatever is written to files doesn't go where the user's are.
        std::env::set_var("OPENVRX_HOME", std::env::temp_dir().join(format!("openvrx-test-{}", std::process::id())));
        let test = TestRuntime::with(TestOptions { adapter, ..TestOptions::default() });
        let session = connect(key).open_session(AppApi::OpenXr, AppKind::Scene, None).expect("a session");
        let fence = session.take_fence().expect("the fence");
        Self { reader: Reader::new(adapter, &fence), fence: Cell::new(Some(fence)), session, test }
    }

    /// Number of the compositor's graphics card.
    pub fn luid(&self) -> u64 {
        self.test.compositor.adapter_luid().expect("a compositor with a graphics card")
    }

    /// The session's fence, for the program.
    pub fn take_fence(&self) -> Fence {
        self.fence.take().expect("taken once")
    }

    /// Open a swapchain on both sides.
    pub fn swapchain(&self, graphics: &dyn GraphicsDevice, request: SwapchainRequest) -> WatchedSwapchain {
        // What `Session::open_swapchain` does, with copies of the handles.
        let request = graphics.adapt_request(request);
        let (swapchain, handles, _): (Arc<Swapchain>, _, _) = self.session.create_swapchain(request).expect("a swapchain");
        let textures = handles.iter().map(|image| self.reader.open(image)).collect();
        let images: Box<dyn SwapchainImages> = graphics.import_images(handles, &request).expect("the images open");
        assert_eq!(images.native().len(), request.images as usize);
        WatchedSwapchain { chain: OpenSwapchain { images, swapchain }, textures }
    }

    /// Get the user's attention, as a program does before its first frame.
    pub fn focus(&self) {
        wait_until("the program may begin", || self.session.state() == SessionState::Ready);
        self.session.set_running(true);
        wait_until("the program has the user's attention", || self.session.state() == SessionState::Focused);
    }

    /// One frame.  `draw` fills an image and returns its number.  Returns
    /// the number of the frame and the image.
    pub fn frame(&self, graphics: &dyn GraphicsDevice, swapchain: &Swapchain, flags: u32, draw: impl FnOnce() -> u32) -> (u64, u32) {
        let session = &self.session;
        let ticket = session.wait_frame(PATIENCE).unwrap_or_else(|error| {
            let clock = session.link().block().display.load();
            let last_refresh = Duration::from_nanos(shared_now_ns().saturating_sub(clock.vsync_ns));
            panic!("a frame is due: {error}; the last refresh was {last_refresh:?} ago, and the session is {:?}", session.state());
        });
        session.begin_frame(ticket.index);
        let link = session.link();
        let views = ViewSetup::new(&link.display().expect("a display").geometry, &session.limits());
        let head = link.device_pose(HEADSET).predict(ticket.display_time_ns);
        let image = draw();
        let fence_value = session.signal(graphics).expect("the fence is signalled");
        let mut submission = FrameSubmission { frame: ticket.index, display_time_ns: ticket.display_time_ns, fence_value, ..Default::default() };
        let slices = [0, swapchain.request().array_size - 1];
        let images = slices.map(|slice| swapchain.image_ref(image, slice));
        assert!(submission.push(views.projection_layer(images, [[0.0, 0.0, 1.0, 1.0]; 2], &head, flags)));
        (session.submit(submission), image)
    }

    /// Wait until the compositor has taken over frame `number`.
    pub fn wait_shown(&self, number: u64) {
        let id = self.session.id();
        wait_until("the frame is taken over", || self.test.compositor.last_frame(id).is_some_and(|f| f.number >= number));
    }
}
