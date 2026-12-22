//! Programs that draw with Direct3D 11.

use std::ffi::c_void;
use std::os::windows::io::{AsRawHandle, OwnedHandle};
use std::sync::Mutex;

use openvrx_core::display::PixelRect;
use openvrx_ipc::session::SwapchainRequest;
use windows::core::Interface;
use windows::Win32::Foundation::HANDLE;
use windows::Win32::Graphics::Direct3D11::{
    ID3D11Device, ID3D11Device5, ID3D11DeviceContext4, ID3D11Fence, ID3D11Texture2D, D3D11_BOX, D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT, DXGI_SAMPLE_DESC};
use windows::Win32::Graphics::Dxgi::IDXGIDevice;

use super::copying::{self, Kept, Texture};
use crate::foveation::d3d11::Foveation;
use crate::foveation::{EyeArea, Foveated};
use super::{GraphicsDevice, Source, SourceInfo, SwapchainImages};
use crate::connection::lock;
use crate::ClientError;

/// A program's Direct3D 11 device.
///
/// The immediate context isn't thread safe, so [`GraphicsDevice::signal`]
/// and [`GraphicsDevice::copy`] may only be called where the program could
/// draw itself: both APIs demand that of their callers.
pub struct Direct3D11 {
    device: ID3D11Device5,
    context: ID3D11DeviceContext4,
    luid: Option<u64>,
    fence: Mutex<Option<ID3D11Fence>>,
    /// Where multisampled textures are resolved to.
    resolved: Kept<ID3D11Texture2D>,
    /// Coarser shading at the edges, when the user wants it.
    foveation: Foveation,
}

fn failed(what: &str) -> impl Fn(windows::core::Error) -> ClientError + '_ {
    move |error| ClientError::Graphics(format!("Direct3D 11: {what}: {error}"))
}

fn describe(texture: &ID3D11Texture2D) -> D3D11_TEXTURE2D_DESC {
    let mut desc = D3D11_TEXTURE2D_DESC::default();
    // SAFETY: plain COM call that fills the structure.
    unsafe { texture.GetDesc(&mut desc) };
    desc
}

/// What [`copying::check`] wants to know.
fn shape(desc: &D3D11_TEXTURE2D_DESC) -> Texture {
    Texture { width: desc.Width, height: desc.Height, slices: desc.ArraySize, samples: desc.SampleDesc.Count, format: desc.Format.0 as u32 }
}

impl Direct3D11 {
    /// For the program's device.
    pub fn new(device: &ID3D11Device) -> Result<Self, ClientError> {
        let device: ID3D11Device5 = device.cast().map_err(failed("this version of Windows is too old"))?;
        // SAFETY: plain COM calls whose results are checked.
        unsafe {
            let context: ID3D11DeviceContext4 = device.GetImmediateContext().and_then(|c| c.cast()).map_err(failed("no usable context"))?;
            let luid = device.cast::<IDXGIDevice>().and_then(|d| d.GetAdapter()).and_then(|a| a.GetDesc()).ok().map(|desc| {
                let luid = desc.AdapterLuid;
                (luid.HighPart as u32 as u64) << 32 | u64::from(luid.LowPart)
            });
            let foveation = Foveation::new(&device, &context);
            Ok(Self { device, context, luid, fence: Mutex::new(None), resolved: Kept::new(), foveation })
        }
    }

    /// For the device that made a texture.
    ///
    /// # Safety
    /// `texture` must be null or a live `ID3D11Texture2D`.
    pub unsafe fn of_texture(texture: *mut c_void) -> Result<Self, ClientError> {
        let device = borrow(&texture)?.GetDevice().map_err(failed("a texture without a device"))?;
        Self::new(&device)
    }

    /// The device, for other APIs that go through one.
    pub(super) fn device(&self) -> &ID3D11Device5 {
        &self.device
    }

    /// Its immediate context.
    pub(super) fn context(&self) -> &ID3D11DeviceContext4 {
        &self.context
    }

    /// Make a texture without content.
    pub(super) fn make_texture(&self, desc: &D3D11_TEXTURE2D_DESC) -> Result<ID3D11Texture2D, ClientError> {
        let mut texture = None;
        // SAFETY: plain COM call whose result is checked.
        unsafe { self.device.CreateTexture2D(desc, None, Some(&mut texture)) }.map_err(failed("cannot make a texture"))?;
        texture.ok_or_else(|| ClientError::Graphics("Direct3D 11 made no texture".into()))
    }

    /// Open a texture of the compositor.
    pub(super) fn open_texture(&self, image: &OwnedHandle) -> Result<ID3D11Texture2D, ClientError> {
        // SAFETY: the handle is valid during the call; the texture keeps the
        // memory alive afterwards.
        unsafe { self.device.OpenSharedResource1(HANDLE(image.as_raw_handle())) }
            .map_err(failed("cannot open a shared texture; is the program on another graphics card than the headset?"))
    }

    /// Open the session's fence.
    pub(super) fn open_fence(&self, fence: &OwnedHandle) -> Result<(), ClientError> {
        let mut opened: Option<ID3D11Fence> = None;
        // SAFETY: the handle is valid during the call.
        unsafe { self.device.OpenSharedFence(HANDLE(fence.as_raw_handle()), &mut opened) }.map_err(failed("cannot open the fence"))?;
        *lock(&self.fence) = opened;
        Ok(())
    }

    /// A single-sampled texture like `desc`: an earlier one if it fits.
    fn resolve_target(&self, desc: &D3D11_TEXTURE2D_DESC) -> Result<ID3D11Texture2D, ClientError> {
        let wanted = D3D11_TEXTURE2D_DESC {
            MipLevels: 1,
            ArraySize: 1,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: 0,
            CPUAccessFlags: 0,
            MiscFlags: 0,
            ..*desc
        };
        self.resolved.get(|texture| describe(texture) == wanted, || self.make_texture(&wanted))
    }
}

/// # Safety
/// `texture` must be null or point to a live `ID3D11Texture2D`.
unsafe fn borrow(texture: &*mut c_void) -> Result<&ID3D11Texture2D, ClientError> {
    ID3D11Texture2D::from_raw_borrowed(texture).ok_or_else(|| ClientError::Graphics("the program passed no texture".into()))
}

struct Images {
    /// Keeps the pointers below alive.
    _textures: Vec<ID3D11Texture2D>,
    native: Vec<u64>,
}

impl SwapchainImages for Images {
    fn native(&self) -> &[u64] {
        &self.native
    }
}

impl GraphicsDevice for Direct3D11 {
    fn adapter_luid(&self) -> Option<u64> {
        self.luid
    }

    fn import_fence(&self, fence: OwnedHandle) -> Result<(), ClientError> {
        self.open_fence(&fence)
    }

    fn signal(&self, value: u64) -> Result<(), ClientError> {
        let fence = lock(&self.fence);
        let fence = fence.as_ref().ok_or_else(|| ClientError::Graphics("the session's fence isn't open".into()))?;
        // SAFETY: plain COM calls on the thread the program draws on.
        unsafe {
            self.context.Signal(fence, value).map_err(failed("cannot signal the fence"))?;
            // Otherwise the work may wait for the program's next call.
            self.context.Flush();
        }
        Ok(())
    }

    fn import_images(&self, images: Vec<OwnedHandle>, _request: &SwapchainRequest) -> Result<Box<dyn SwapchainImages>, ClientError> {
        let textures = images.iter().map(|image| self.open_texture(image)).collect::<Result<Vec<_>, _>>()?;
        let native = textures.iter().map(|t| t.as_raw() as u64).collect();
        Ok(Box::new(Images { _textures: textures, native }))
    }

    unsafe fn describe(&self, source: &Source) -> Result<SourceInfo, ClientError> {
        let desc = describe(borrow(&source.texture)?);
        Ok(SourceInfo { width: desc.Width, height: desc.Height, samples: desc.SampleDesc.Count, format: desc.Format.0 as u32 })
    }

    unsafe fn copy(&self, source: &Source, region: PixelRect, target: u64, slice: u32) -> Result<(), ClientError> {
        let texture = borrow(&source.texture)?;
        let target = target as *mut c_void;
        let target = borrow(&target)?;
        let (desc, target_desc) = (describe(texture), describe(target));
        let area = copying::check(&shape(&desc), source.slice, region, &shape(&target_desc), slice)?;
        let area = D3D11_BOX { left: area.left, top: area.top, front: 0, right: area.right, bottom: area.bottom, back: 1 };
        // Depth can only be copied without saying which part.
        let area = (!copying::is_depth(desc.Format.0 as u32)).then_some(&area as *const _);
        let from = source.slice * desc.MipLevels;
        let to = slice * target_desc.MipLevels;
        if desc.SampleDesc.Count > 1 {
            let resolved = self.resolve_target(&desc)?;
            self.context.ResolveSubresource(&resolved, 0, texture, from, DXGI_FORMAT(copying::typed(desc.Format.0 as u32) as i32));
            self.context.CopySubresourceRegion(target, to, 0, 0, 0, &resolved, 0, area);
        } else {
            self.context.CopySubresourceRegion(target, to, 0, 0, 0, texture, from, area);
        }
        Ok(())
    }

    fn foveate(&self, strength: f32, eye: EyeArea) -> Foveated {
        self.foveation.update(strength, eye)
    }
}
