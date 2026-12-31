//! What programs draw, with Direct3D 11.

use std::sync::atomic::Ordering;
use std::sync::Arc;

use openvrx_client::graphics::d3d11::Direct3D11;
use openvrx_client::graphics::{GraphicsDevice, OpenSwapchain};
use openvrx_client::runtime::RuntimeLink;
use openvrx_client::session::{Overlay, Session};
use openvrx_client::views::ViewSetup;
use openvrx_client::ClientError;
use openvrx_ipc::protocol::ClientKind;
use openvrx_ipc::session::{AppApi, AppKind, OverlayPurpose, SwapchainRequest};
use openvrx_ipc::shared::{FrameSubmission, SessionState};
use openvrx_sessions::testing::{wait_until, TestRuntime, HEADSET};
use windows::Win32::Graphics::Direct3D::{D3D_DRIVER_TYPE_WARP, D3D_FEATURE_LEVEL_11_0, D3D_FEATURE_LEVEL_11_1};
use windows::Win32::Graphics::Direct3D11::{
    D3D11CreateDevice, ID3D11Device, ID3D11DeviceContext, ID3D11RenderTargetView, ID3D11Texture2D, D3D11_CREATE_DEVICE_BGRA_SUPPORT,
    D3D11_RENDER_TARGET_VIEW_DESC, D3D11_RTV_DIMENSION_TEXTURE2DARRAY, D3D11_SDK_VERSION, D3D11_TEX2D_ARRAY_RTV,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT;

use super::{connect, SECOND};

/// Programs can draw.
pub const HAS_PICTURES: bool = true;

const RGBA8: u32 = 28;

/// A program with a Direct3D 11 device.
pub struct Program {
    pub session: Arc<Session>,
    graphics: Direct3D11,
    device: ID3D11Device,
    context: ID3D11DeviceContext,
}

impl Program {
    pub fn start(key: &str, kind: AppKind) -> Self {
        Self::on(connect(key, ClientKind::Application), kind)
    }

    pub fn on(link: Arc<RuntimeLink>, kind: AppKind) -> Self {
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

    pub fn swapchain(&self, width: u32, height: u32, slices: u32) -> OpenSwapchain {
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
    pub fn frame(&self, chain: &OpenSwapchain, left: [f32; 4], right: [f32; 4]) -> Result<(u64, u32, u64), ClientError> {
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

    /// Show something white on an overlay.  Returns what holds its images.
    pub fn fill(&self, overlay: &Overlay) -> OpenSwapchain {
        let chain = self.swapchain(8, 8, 1);
        let image = chain.swapchain.next_image(SECOND).unwrap();
        self.clear(&chain, image, 0, [1.0; 4]);
        overlay.set_image(&chain.swapchain, image, 0, self.session.signal(&self.graphics).unwrap()).unwrap();
        chain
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
        let fence = program.session.signal(&program.graphics).unwrap();
        overlay.set_image(&chain.swapchain, image, 0, fence).unwrap();
        wait_until("the picture is taken over", || test.compositor.overlays()[0].image.is_some_and(|i| i.update == u64::from(n) + 1));
        let pixel = test.compositor.read_pixel(program.session.id(), chain.swapchain.image_ref(image, 0), 3, 3).unwrap();
        assert!(is_shade(pixel[2], shade), "{pixel:?} instead of {shade}");
    }
    drop(overlay);
    assert!(test.compositor.overlays().is_empty());
}
