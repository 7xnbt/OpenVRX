//! Programs that draw with Direct3D 11.

use openvrx_client::graphics::d3d11::Direct3D11;
use openvrx_client::graphics::OpenSwapchain;
use openvrx_compositor::api::MirrorTexture;
use windows::core::Interface;
use windows::Win32::Foundation::{HMODULE, RECT};
use windows::Win32::Graphics::Direct3D::{D3D_DRIVER_TYPE_UNKNOWN, D3D_FEATURE_LEVEL_11_1};
use windows::Win32::Graphics::Direct3D11::{
    D3D11CreateDevice, ID3D11Device, ID3D11Device1, ID3D11DeviceContext, ID3D11DeviceContext1, ID3D11RenderTargetView, ID3D11Texture2D,
    D3D11_CPU_ACCESS_READ, D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_MAPPED_SUBRESOURCE, D3D11_MAP_READ, D3D11_RENDER_TARGET_VIEW_DESC,
    D3D11_RENDER_TARGET_VIEW_DESC_0, D3D11_RTV_DIMENSION_TEXTURE2DARRAY, D3D11_SDK_VERSION, D3D11_TEX2D_ARRAY_RTV, D3D11_TEXTURE2D_DESC,
    D3D11_USAGE_STAGING,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT;
use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory2, IDXGIAdapter1, IDXGIFactory4, DXGI_CREATE_FACTORY_FLAGS};

use super::{Drawing, RGBA8_SRGB};

/// What a program tells the client library about.
pub type Graphics = Direct3D11;

/// A program's device.
pub struct Card {
    pub device: ID3D11Device,
    pub context: ID3D11DeviceContext,
}

/// A device on the adapter with this LUID.
fn create_device(luid: u64) -> (ID3D11Device, ID3D11DeviceContext) {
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

impl Card {
    /// On the adapter with this LUID.
    pub fn open(luid: u64) -> (Self, Graphics) {
        let (device, context) = create_device(luid);
        let graphics = Direct3D11::new(&device).expect("a usable device");
        (Self { device, context }, graphics)
    }

    /// Have the card start with what it has so far.
    pub fn flush(&self) {
        // SAFETY: plain COM call.
        unsafe { self.context.Flush() };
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
    pub fn paint(&self, _: &Graphics, chain: &OpenSwapchain, image: u32, slice: u32, (ground, patches): Drawing) {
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
}

/// A pixel of an eye's mirror texture, read by a device of its own.
pub fn pixel_of(luid: u64, mirror: &MirrorTexture, [x, y]: [usize; 2]) -> [u8; 4] {
    let (device, context) = create_device(luid);
    let device: ID3D11Device1 = device.cast().expect("Direct3D 11.1");
    // SAFETY of the calls: the handle belongs to a texture that exists, and the
    // mapped texture has this pixel.
    unsafe {
        let shared: ID3D11Texture2D = device.OpenSharedResource1(openvrx_compositor::gpu::handle(mirror.handle)).expect("it opens");
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        shared.GetDesc(&mut desc);
        assert_eq!([desc.Width, desc.Height], mirror.size);
        (desc.Usage, desc.BindFlags, desc.MiscFlags) = (D3D11_USAGE_STAGING, 0, 0);
        desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ.0 as u32;
        let mut copy = None;
        device.CreateTexture2D(&desc, None, Some(&mut copy)).expect("a copy");
        let copy = copy.expect("a copy");
        context.CopyResource(&copy, &shared);
        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        context.Map(&copy, 0, D3D11_MAP_READ, 0, Some(&mut mapped)).expect("it can be read");
        let pixel = *mapped.pData.cast::<u8>().add(y * mapped.RowPitch as usize + x * 4).cast::<[u8; 4]>();
        context.Unmap(&copy, 0);
        pixel
    }
}
