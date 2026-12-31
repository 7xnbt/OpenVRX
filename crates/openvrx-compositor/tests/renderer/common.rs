//! A whole runtime with the compositor that draws.  Tests look at what it
//! shows through the VR View, like anybody else.  The example `watch` uses
//! this too.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::channel;
use std::sync::Arc;
use std::time::{Duration, Instant};

use openvrx_client::graphics::d3d11::Direct3D11;
use openvrx_client::graphics::{GraphicsDevice, OpenSwapchain};
use openvrx_client::identity::AppIdentity;
use openvrx_client::runtime::{ConnectOptions, RuntimeLink};
use openvrx_client::session::{Overlay, Session};
use openvrx_client::views::ViewSetup;
use openvrx_client::ClientError;
use openvrx_compositor::api::CompositorApi;
use openvrx_compositor::gpu::AdapterChoice;
use openvrx_compositor::renderer::{Renderer, RendererOptions};
use openvrx_config::{HexColor, OutputChoice, RuntimeConfig};
use openvrx_core::display::{DisplayGeometry, Fov};
use openvrx_core::time::shared_now_ns;
use openvrx_ipc::overlay::{OverlayPurpose, OverlayState};
use openvrx_ipc::protocol::ClientKind;
use openvrx_ipc::session::{AppApi, AppKind, SwapchainRequest};
use openvrx_ipc::shared::{
    mirror_block_name, FrameSubmission, FrameTicket, MirrorBlock, MirrorRequest, Placement, SessionState, SharedBlock, MIRROR_BOTH,
};
use openvrx_room_setup::RoomSetup;
use openvrx_sessions::testing::{wait_until, TestOptions, TestRuntime, HEADSET};
use windows::core::Interface;
use windows::Win32::Foundation::{HMODULE, RECT};
use windows::Win32::Graphics::Direct3D::{D3D_DRIVER_TYPE_UNKNOWN, D3D_FEATURE_LEVEL_11_1};
use windows::Win32::Graphics::Direct3D11::{
    D3D11CreateDevice, ID3D11Device, ID3D11DeviceContext, ID3D11DeviceContext1, ID3D11RenderTargetView, ID3D11Texture2D,
    D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_RENDER_TARGET_VIEW_DESC, D3D11_RENDER_TARGET_VIEW_DESC_0, D3D11_RTV_DIMENSION_TEXTURE2DARRAY,
    D3D11_SDK_VERSION, D3D11_TEX2D_ARRAY_RTV,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT;
use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory2, IDXGIAdapter1, IDXGIFactory4, DXGI_CREATE_FACTORY_FLAGS};

pub const SECOND: Duration = Duration::from_secs(1);
/// `DXGI_FORMAT_R8G8B8A8_UNORM_SRGB`: what programs usually draw into.
pub const RGBA8_SRGB: u32 = 29;
/// Edges of every eye's view, as tangents: 45 degrees to each side.
pub const FOV: Fov = Fov { left: -1.0, right: 1.0, up: 1.0, down: -1.0 };
/// The whole image.
pub const WHOLE: [f32; 4] = [0.0, 0.0, 1.0, 1.0];

/// Pixels of an eye, or of both next to each other.
#[derive(Clone)]
pub struct Image {
    pub size: [u32; 2],
    pub rgba: Vec<u8>,
}

impl Image {
    pub fn at(&self, x: u32, y: u32) -> [u8; 3] {
        let start = (y as usize * self.size[0] as usize + x as usize) * 4;
        [self.rgba[start], self.rgba[start + 1], self.rgba[start + 2]]
    }

    /// Keep it for somebody to look at, if the variable names a folder.
    pub fn save(&self, name: &str) {
        let Some(folder) = std::env::var_os("OPENVRX_TEST_PICTURES").map(PathBuf::from) else { return };
        let image = openvrx_assets::Rgba { width: self.size[0], height: self.size[1], pixels: self.rgba.clone() };
        let png = image.to_png().expect("a PNG file");
        std::fs::write(folder.join(format!("{name}.png")), png).expect("the picture is written");
    }
}

/// How to start a room.
pub struct Setup {
    pub config: RuntimeConfig,
    pub adapter: AdapterChoice,
    /// Pixels of the part of the panel in front of each eye.
    pub panel: [u32; 2],
    pub refresh_hz: f32,
    pub room: RoomSetup,
    /// Changes to the display before anybody sees it.
    pub display: fn(&mut DisplayGeometry),
    /// Where device models come from; without, no device is drawn.
    pub assets: Option<Arc<openvrx_assets::library::AssetLibrary>>,
}

/// Images as large as the panel and the same view for both eyes, so that
/// pixels are easy to predict.
fn plain(display: &mut DisplayGeometry) {
    display.recommended_size = [display.eyes[0].viewport.width, display.eyes[0].viewport.height];
    display.eyes.iter_mut().for_each(|eye| eye.fov = FOV);
}

impl Default for Setup {
    fn default() -> Self {
        let mut config = RuntimeConfig { output: OutputChoice::Nothing, ..RuntimeConfig::default() };
        // Plain colours, no background.
        config.environment.background = String::new();
        // Blue over sand, which the tests tell apart; the stock ones are all
        // black.
        config.environment.horizon = HexColor([0xAC, 0xD1, 0xE9]);
        config.environment.ground = HexColor([0xE8, 0xD0, 0xA9]);
        Self { config, adapter: AdapterChoice::Software, panel: [200, 200], refresh_hz: 90.0, room: RoomSetup::default(), display: plain, assets: None }
    }
}

/// The runtime and its compositor.
pub struct Room {
    pub renderer: Arc<Renderer>,
    pub test: TestRuntime,
    pub view: SharedBlock<MirrorBlock>,
}

impl Room {
    pub fn start() -> Self {
        Self::with(Setup::default())
    }

    pub fn with(setup: Setup) -> Self {
        // Whoever wants to see what the compositor logs sets `RUST_LOG`.
        // Fails for every test but the first, which has done it for all.
        let _ = tracing_subscriber::fmt().with_env_filter(tracing_subscriber::EnvFilter::from_default_env()).with_test_writer().try_init();
        let options = TestOptions { panel: setup.panel, refresh_hz: setup.refresh_hz, config: setup.config, room: setup.room, ..Default::default() };
        let test = TestRuntime::with(options);
        test.display().change(setup.display);
        test.compositor.shutdown();
        let name = mirror_block_name();
        let mirror = SharedBlock::<MirrorBlock>::create(&name).expect("shared memory for the VR View");
        mirror.publish();
        let view = SharedBlock::open(&name, true).expect("the VR View's memory");
        let services = test.manager.compositor_services(Some(Arc::new(mirror)));
        let options = RendererOptions { adapter: setup.adapter, assets: setup.assets, debug: true };
        let renderer = Renderer::start(services, options).expect("the compositor starts");
        test.manager.set_compositor(Some(Arc::clone(&renderer) as _));
        let room = Self { renderer, test, view };
        room.wait_for_headset();
        room
    }

    /// Wait until the compositor has heard of the headset.
    pub fn wait_for_headset(&self) {
        wait_until("the compositor knows the headset", || self.renderer.status().refresh_hz > 0.0);
    }

    /// What the headset shows, from now on.
    pub fn look(&self, view: u32, size: [u32; 2]) -> Image {
        self.look_as(MirrorRequest { view, width: size[0], height: size[1], fps: 240, ..MirrorRequest::default() })
    }

    /// The same, as a viewer wants it.
    pub fn look_as(&self, request: MirrorRequest) -> Image {
        let (asked_ns, size) = (shared_now_ns(), [request.width, request.height]);
        let deadline = Instant::now() + 5 * SECOND;
        let (mut rgba, mut seen) = (Vec::new(), 0);
        loop {
            let now_ns = shared_now_ns();
            let block: &MirrorBlock = &self.view;
            block.watch(request, now_ns);
            if let Some(info) = block.read(seen, now_ns, &mut rgba) {
                seen = info.number;
                if [info.width, info.height] == size && info.at_ns > asked_ns {
                    return Image { size, rgba };
                }
            }
            assert!(Instant::now() < deadline, "the VR View gets no pictures");
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    /// Both eyes, pixel by pixel.
    pub fn eyes(&self) -> Image {
        let [width, height] = self.renderer.status().render_size;
        self.look(MIRROR_BOTH, [width * 2, height])
    }

    /// Look until the picture is as wanted.
    #[track_caller]
    pub fn see(&self, what: &str, mut wanted: impl FnMut(&Image) -> bool) -> Image {
        let deadline = Instant::now() + 10 * SECOND;
        loop {
            let image = self.eyes();
            if wanted(&image) {
                return image;
            }
            if Instant::now() > deadline {
                image.save("failed");
                panic!("never seen: {what}");
            }
        }
    }
}

impl Drop for Room {
    fn drop(&mut self) {
        self.test.manager.set_compositor(None);
        self.renderer.shutdown();
    }
}

pub fn connect(key: &str, client: ClientKind) -> Arc<RuntimeLink> {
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

/// A device on the adapter with this LUID.
pub fn create_device(luid: u64) -> (ID3D11Device, ID3D11DeviceContext) {
    let (mut device, mut context) = (None, None);
    unsafe {
        let factory: IDXGIFactory4 = CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0)).expect("DXGI");
        let adapter: IDXGIAdapter1 = factory.EnumAdapterByLuid(openvrx_compositor::gpu::luid_from_u64(luid)).expect("the compositor's adapter");
        D3D11CreateDevice(
            &adapter,
            D3D_DRIVER_TYPE_UNKNOWN,
            HMODULE::default(),
            D3D11_CREATE_DEVICE_BGRA_SUPPORT,
            Some(&[D3D_FEATURE_LEVEL_11_1]),
            D3D11_SDK_VERSION,
            Some(&mut device),
            None,
            Some(&mut context),
        )
        .expect("a device");
    }
    (device.expect("a device"), context.expect("a context"))
}

/// A coloured rectangle of an image: left, top, right, bottom, and the
/// colour as linear light.
pub type Patch = ([i32; 4], [f32; 4]);

/// What an image shows: a colour everywhere, and rectangles on it.
pub type Drawing<'a> = ([f32; 4], &'a [Patch]);

/// An overlay and the images it shows.
pub struct Panel {
    pub overlay: Overlay,
    pub chain: OpenSwapchain,
}

/// A program with a Direct3D 11 device on the compositor's adapter.
pub struct Program {
    pub session: Arc<Session>,
    pub graphics: Direct3D11,
    pub device: ID3D11Device,
    pub context: ID3D11DeviceContext,
}

impl Program {
    pub fn start(key: &str, kind: AppKind) -> Self {
        Self::on(connect(key, ClientKind::Application), kind)
    }

    pub fn on(link: Arc<RuntimeLink>, kind: AppKind) -> Self {
        let session = link.open_session(AppApi::OpenXr, kind, None).expect("a session");
        let luid = link.display().expect("a display").adapter_luid.expect("the compositor has an adapter");
        let (device, context) = create_device(luid);
        let graphics = Direct3D11::new(&device).expect("a usable device");
        graphics.import_fence(session.take_fence().expect("the fence")).expect("the fence opens");
        Self { session, graphics, device, context }
    }

    /// Start a scene application and wait until it may draw.
    pub fn scene(key: &str) -> Self {
        let program = Self::start(key, AppKind::Scene);
        wait_until("the program may begin", || program.session.state() >= SessionState::Ready);
        program.session.set_running(true);
        wait_until("the program is seen", || program.session.state() >= SessionState::Visible);
        program
    }

    pub fn swapchain(&self, width: u32, height: u32, slices: u32) -> OpenSwapchain {
        self.open(SwapchainRequest::new(width, height, slices, RGBA8_SRGB))
    }

    pub fn open(&self, request: SwapchainRequest) -> OpenSwapchain {
        self.session.open_swapchain(&self.graphics, request).expect("a swapchain")
    }

    /// A view to draw into a slice of an image of 8-bit gamma-encoded
    /// colours.
    pub fn target(&self, chain: &OpenSwapchain, image: u32, slice: u32) -> ID3D11RenderTargetView {
        let raw = chain.images.native()[image as usize] as *mut std::ffi::c_void;
        let desc = D3D11_RENDER_TARGET_VIEW_DESC {
            Format: DXGI_FORMAT(RGBA8_SRGB as i32),
            ViewDimension: D3D11_RTV_DIMENSION_TEXTURE2DARRAY,
            Anonymous: D3D11_RENDER_TARGET_VIEW_DESC_0 {
                Texture2DArray: D3D11_TEX2D_ARRAY_RTV { MipSlice: 0, FirstArraySlice: slice, ArraySize: 1 },
            },
        };
        let mut view = None;
        unsafe {
            let texture = ID3D11Texture2D::from_raw_borrowed(&raw).expect("a texture");
            self.device.CreateRenderTargetView(texture, Some(&desc), Some(&mut view)).expect("a view");
        }
        view.expect("a view")
    }

    /// Fill a slice of an image with one colour, then draw rectangles on it.
    pub fn paint(&self, chain: &OpenSwapchain, image: u32, slice: u32, (ground, patches): Drawing) {
        let view = self.target(chain, image, slice);
        let context: ID3D11DeviceContext1 = self.context.cast().expect("Direct3D 11.1");
        unsafe {
            context.ClearRenderTargetView(&view, &ground);
            for ([left, top, right, bottom], color) in patches {
                let area = RECT { left: *left, top: *top, right: *right, bottom: *bottom };
                context.ClearView(&view, color, Some(&[area]));
            }
        }
    }

    /// Where the head will be when the frame of a ticket is seen.
    pub fn head(&self, ticket: &FrameTicket) -> Placement {
        self.session.link().device_pose(HEADSET).predict(ticket.display_time_ns)
    }

    /// How this program should draw.
    pub fn views(&self) -> ViewSetup {
        ViewSetup::new(&self.session.link().display().expect("a display").geometry, &self.session.limits())
    }

    /// Draw a frame for where the head will be.  Returns its number and its
    /// ticket.
    pub fn frame(&self, chain: &OpenSwapchain, eyes: [Drawing; 2]) -> Result<(u64, FrameTicket), ClientError> {
        let ticket = self.session.wait_frame(2 * SECOND)?;
        self.session.begin_frame(ticket.index);
        let head = self.head(&ticket);
        self.submit(&ticket, chain, eyes, &head).map(|number| (number, ticket))
    }

    /// Submit the frame of a ticket, drawn for a head pose.
    pub fn submit(&self, ticket: &FrameTicket, chain: &OpenSwapchain, eyes: [Drawing; 2], head: &Placement) -> Result<u64, ClientError> {
        let image = chain.swapchain.next_image(2 * SECOND)?;
        self.submit_image(ticket, chain, image, eyes, head)
    }

    /// The same with an image the program has already.
    pub fn submit_image(
        &self,
        ticket: &FrameTicket,
        chain: &OpenSwapchain,
        image: u32,
        eyes: [Drawing; 2],
        head: &Placement,
    ) -> Result<u64, ClientError> {
        for (slice, drawing) in eyes.into_iter().enumerate() {
            self.paint(chain, image, slice as u32, drawing);
        }
        let fence_value = self.session.signal(&self.graphics)?;
        let images = [chain.swapchain.image_ref(image, 0), chain.swapchain.image_ref(image, 1)];
        let mut submission = FrameSubmission { frame: ticket.index, display_time_ns: ticket.display_time_ns, fence_value, ..Default::default() };
        assert!(submission.push(self.views().projection_layer(images, [WHOLE; 2], head, 0)));
        Ok(self.session.submit(submission))
    }

    /// Show an overlay.
    pub fn panel(&self, key: &str, purpose: OverlayPurpose, size: [u32; 2], drawing: Drawing, state: &OverlayState) -> Panel {
        let overlay = self.session.create_overlay(key, key, purpose).expect("an overlay");
        let panel = Panel { overlay, chain: self.swapchain(size[0], size[1], 1) };
        self.redraw(&panel, drawing);
        panel.overlay.set_state(state).expect("the overlay is placed");
        panel
    }

    /// Give an overlay a new picture.
    pub fn redraw(&self, panel: &Panel, drawing: Drawing) {
        let image = panel.chain.swapchain.next_image(2 * SECOND).expect("an image");
        self.paint(&panel.chain, image, 0, drawing);
        let fence = self.session.signal(&self.graphics).expect("the fence");
        panel.overlay.set_image(&panel.chain.swapchain, image, 0, fence).expect("the picture is taken");
    }
}

/// Ends a thread's loop, also when the test fails.
pub struct Stop<'a>(pub &'a AtomicBool);

impl Drop for Stop<'_> {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Release);
    }
}

/// Do something while a scene application always draws the same.  `work`
/// gets its connection.
pub fn with_scene<T>(eyes: [Drawing; 2], work: impl FnOnce(&RuntimeLink) -> T) -> T {
    let over = AtomicBool::new(false);
    std::thread::scope(|threads| {
        let stop = Stop(&over);
        let (sender, link) = channel();
        let game = threads.spawn(|| {
            let sender = sender;
            let program = Program::scene("scene");
            let chain = program.swapchain(200, 200, 2);
            sender.send(Arc::clone(program.session.link())).expect("the test waits for it");
            while !over.load(Ordering::Acquire) {
                program.frame(&chain, eyes).expect("a frame");
            }
        });
        let result = work(&link.recv().expect("the program starts"));
        drop(stop);
        game.join().expect("the program ends well");
        result
    })
}

/// Whether a colour is as expected, give or take what rounding does.
pub fn close(a: [u8; 3], b: [u8; 3]) -> bool {
    a.iter().zip(b).all(|(a, b)| a.abs_diff(b) <= 2)
}
