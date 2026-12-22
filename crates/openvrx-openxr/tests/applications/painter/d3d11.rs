//! Drawing with Direct3D 11.

use std::ffi::c_void;

use openvrx_openxr::sys::*;
use windows::core::Interface;
use windows::Win32::Foundation::{LUID, RECT};
use windows::Win32::Graphics::Direct3D::{
    D3D_DRIVER_TYPE, D3D_DRIVER_TYPE_UNKNOWN, D3D_FEATURE_LEVEL, D3D_FEATURE_LEVEL_11_0, D3D_FEATURE_LEVEL_11_1,
};
use windows::Win32::Graphics::Direct3D11::{
    D3D11CreateDevice, ID3D11Device, ID3D11DeviceContext1, ID3D11Texture2D, D3D11_CLEAR_DEPTH, D3D11_CREATE_DEVICE_BGRA_SUPPORT,
    D3D11_DEPTH_STENCIL_VIEW_DESC, D3D11_DEPTH_STENCIL_VIEW_DESC_0, D3D11_DSV_DIMENSION_TEXTURE2DARRAY, D3D11_RENDER_TARGET_VIEW_DESC,
    D3D11_RENDER_TARGET_VIEW_DESC_0, D3D11_RTV_DIMENSION_TEXTURE2DARRAY, D3D11_SDK_VERSION, D3D11_TEX2D_ARRAY_DSV, D3D11_TEX2D_ARRAY_RTV,
    D3D11_TEX2D_ARRAY_UAV, D3D11_TEXTURE2D_DESC, D3D11_UAV_DIMENSION_TEXTURE2DARRAY, D3D11_UNORDERED_ACCESS_VIEW_DESC,
    D3D11_UNORDERED_ACCESS_VIEW_DESC_0,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT, DXGI_FORMAT_D32_FLOAT, DXGI_FORMAT_R8G8B8A8_UNORM_SRGB};
use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIAdapter1, IDXGIFactory4};

use super::{Painter, Part};
use crate::call;
use crate::xr::{list, ok, Functions};

/// A Direct3D 11 device.
pub struct Direct3D11 {
    device: ID3D11Device,
    context: ID3D11DeviceContext1,
    binding: XrGraphicsBindingD3D11KHR,
}

/// The graphics card the runtime names.
pub fn adapter(luid: Luid) -> IDXGIAdapter1 {
    let luid = LUID { LowPart: luid.low_part, HighPart: luid.high_part };
    unsafe { CreateDXGIFactory1::<IDXGIFactory4>().and_then(|factory| factory.EnumAdapterByLuid(luid)) }.expect("the runtime's graphics card")
}

/// A device on a graphics card.
pub fn device_on(adapter: &IDXGIAdapter1, lowest: i32) -> ID3D11Device {
    let levels: Vec<D3D_FEATURE_LEVEL> = [D3D_FEATURE_LEVEL_11_1, D3D_FEATURE_LEVEL_11_0].into_iter().filter(|level| level.0 >= lowest).collect();
    let mut device = None;
    unsafe {
        D3D11CreateDevice(
            adapter,
            D3D_DRIVER_TYPE_UNKNOWN,
            None,
            D3D11_CREATE_DEVICE_BGRA_SUPPORT,
            Some(&levels),
            D3D11_SDK_VERSION,
            Some(&mut device),
            None,
            None,
        )
    }
    .expect("a Direct3D 11 device");
    device.expect("a device")
}

/// A device that the runtime was not asked about; `None` when the PC has
/// none of this kind.
pub fn device_of(kind: D3D_DRIVER_TYPE) -> Option<ID3D11Device> {
    let (flags, mut device) = (D3D11_CREATE_DEVICE_BGRA_SUPPORT, None);
    unsafe { D3D11CreateDevice(None, kind, None, flags, None, D3D11_SDK_VERSION, Some(&mut device), None, None) }.ok()?;
    device
}

impl Direct3D11 {
    /// A device on the graphics card that the runtime names.
    pub fn new(xr: &Functions, instance: XrInstance, system: XrSystemId) -> Self {
        let mut requirements = XrGraphicsRequirementsD3D11KHR::default();
        ok(call!(xr.xrGetD3D11GraphicsRequirementsKHR(instance, system, &mut requirements)));
        Self::with(device_on(&adapter(requirements.adapter_luid), requirements.min_feature_level))
    }

    /// A painter for a device.
    pub fn with(device: ID3D11Device) -> Self {
        let context = unsafe { device.GetImmediateContext() }.and_then(|context| context.cast()).expect("its context");
        let binding = XrGraphicsBindingD3D11KHR { device: device.as_raw(), ..Default::default() };
        Self { device, context, binding }
    }
}

/// Run something with a texture that the runtime owns.
fn with_texture<T>(image: u64, run: impl FnOnce(&ID3D11Texture2D) -> T) -> T {
    let raw = image as *mut c_void;
    run(unsafe { ID3D11Texture2D::from_raw_borrowed(&raw) }.expect("a texture"))
}

/// What a swapchain's texture was made as.
pub fn describe(image: u64) -> D3D11_TEXTURE2D_DESC {
    let mut desc = D3D11_TEXTURE2D_DESC::default();
    with_texture(image, |texture| unsafe { texture.GetDesc(&mut desc) });
    desc
}

/// Fill a slice the way compute shaders write: through an unordered access
/// view.
pub fn write_unordered(part: &Part, numbers: [f32; 4]) {
    let desc = D3D11_UNORDERED_ACCESS_VIEW_DESC {
        Format: DXGI_FORMAT(part.format as i32),
        ViewDimension: D3D11_UAV_DIMENSION_TEXTURE2DARRAY,
        Anonymous: D3D11_UNORDERED_ACCESS_VIEW_DESC_0 {
            Texture2DArray: D3D11_TEX2D_ARRAY_UAV { MipSlice: part.mip, FirstArraySlice: part.slice, ArraySize: 1 },
        },
    };
    let mut view = None;
    with_texture(part.image, |texture| unsafe {
        let device = texture.GetDevice().expect("its device");
        device.CreateUnorderedAccessView(texture, Some(&desc), Some(&mut view)).expect("a view");
        device.GetImmediateContext().expect("its context").ClearUnorderedAccessViewFloat(&view.expect("a view"), &numbers);
    });
}

impl Painter for Direct3D11 {
    fn binding(&self) -> *const c_void {
        (&raw const self.binding).cast()
    }

    fn images(&self, xr: &Functions, swapchain: XrSwapchain) -> Vec<u64> {
        let images = list(XrSwapchainImageD3D11KHR::default(), |capacity, count, room| {
            call!(xr.xrEnumerateSwapchainImages(swapchain, capacity, count, room.cast()))
        });
        images.iter().map(|image| image.texture as u64).collect()
    }

    fn fill(&self, part: &Part, colour: [f32; 4]) {
        let desc = D3D11_RENDER_TARGET_VIEW_DESC {
            Format: DXGI_FORMAT(part.format as i32),
            ViewDimension: D3D11_RTV_DIMENSION_TEXTURE2DARRAY,
            Anonymous: D3D11_RENDER_TARGET_VIEW_DESC_0 {
                Texture2DArray: D3D11_TEX2D_ARRAY_RTV { MipSlice: part.mip, FirstArraySlice: part.slice, ArraySize: 1 },
            },
        };
        let [x, y, width, height] = part.rect.map(|v| v as i32);
        let rect = RECT { left: x, top: y, right: x + width, bottom: y + height };
        let mut view = None;
        with_texture(part.image, |texture| unsafe {
            self.device.CreateRenderTargetView(texture, Some(&desc), Some(&mut view)).expect("a view");
            self.context.ClearView(&view.expect("a view"), &colour, Some(&[rect]));
        });
    }

    fn fill_depth(&self, part: &Part, depth: f32) {
        let desc = D3D11_DEPTH_STENCIL_VIEW_DESC {
            Format: DXGI_FORMAT(part.format as i32),
            ViewDimension: D3D11_DSV_DIMENSION_TEXTURE2DARRAY,
            Flags: 0,
            Anonymous: D3D11_DEPTH_STENCIL_VIEW_DESC_0 {
                Texture2DArray: D3D11_TEX2D_ARRAY_DSV { MipSlice: part.mip, FirstArraySlice: part.slice, ArraySize: 1 },
            },
        };
        let mut view = None;
        with_texture(part.image, |texture| unsafe {
            self.device.CreateDepthStencilView(texture, Some(&desc), Some(&mut view)).expect("a view");
            self.context.ClearDepthStencilView(&view.expect("a view"), D3D11_CLEAR_DEPTH.0, depth, 0);
        });
    }

    fn colour_format(&self) -> i64 {
        i64::from(DXGI_FORMAT_R8G8B8A8_UNORM_SRGB.0)
    }

    fn depth_format(&self) -> i64 {
        i64::from(DXGI_FORMAT_D32_FLOAT.0)
    }

    fn dxgi(&self, format: i64) -> u32 {
        format as u32
    }
}
