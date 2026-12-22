//! Sharing with `WGL_NV_DX_interop2`, for drivers that can't open the
//! compositor's textures themselves: a Direct3D 11 device of the library's own
//! lends OpenGL its textures.
//!
//! It can't lend textures that were opened from another process; NVIDIA's
//! driver refuses them.  So the program draws into others, and their content
//! is copied into the compositor's before the fence is signalled.
//!
//! A texture is locked while it is OpenGL's and unlocked while it is
//! Direct3D's.  Here that is OpenGL's all the time but for the moment of the
//! copy.  The device's immediate context isn't thread safe, and doesn't have
//! to be: whoever uses it has the program's context current, and that is one
//! thread at a time.

use std::ffi::c_void;
use std::os::windows::io::OwnedHandle;
use std::sync::Arc;

use openvrx_ipc::formats;
use openvrx_ipc::session::{SwapchainRequest, USAGE_UNORDERED};
use windows::core::{s, w, Interface, HRESULT};
use windows::Win32::Graphics::Direct3D::{D3D_DRIVER_TYPE, D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_UNKNOWN};
use windows::Win32::Graphics::Direct3D11::{
    ID3D11Device, ID3D11Texture2D, D3D11_BIND_DEPTH_STENCIL, D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE,
    D3D11_BIND_UNORDERED_ACCESS, D3D11_SDK_VERSION, D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT, DXGI_SAMPLE_DESC};
use windows::Win32::Graphics::Dxgi::{IDXGIAdapter, IDXGIDevice, IDXGIFactory1};
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32};

use super::context::{Context, Gl};
use super::functions::InteropFunctions;
use super::{refuse, Backing, Image, Way, TEXTURE_2D, TEXTURE_2D_ARRAY};
use crate::graphics::copying::Texture;
use crate::graphics::d3d11::Direct3D11;
use crate::graphics::GraphicsDevice;
use crate::ClientError;

/// `WGL_ACCESS_READ_WRITE_NV`.
const READ_WRITE: u32 = 1;

/// `D3D11CreateDevice`.  Looked up instead of linked to, so that programs
/// that don't need it don't load Direct3D because of this library.
type CreateDevice = unsafe extern "system" fn(
    adapter: *mut c_void,
    kind: D3D_DRIVER_TYPE,
    software: *mut c_void,
    flags: u32,
    levels: *const i32,
    level_count: u32,
    version: u32,
    device: *mut Option<ID3D11Device>,
    level: *mut i32,
    context: *mut *mut c_void,
) -> HRESULT;

fn failed(what: &str) -> impl Fn(windows::core::Error) -> ClientError + '_ {
    move |error| refuse(format_args!("{what}: {error}"))
}

/// An error out of what `WGL_NV_DX_interop` left behind.
fn last_error(what: &str) -> ClientError {
    // The numbers are Windows' own in the lower half and NVIDIA's mark in the
    // upper one, so Windows has no text for them.
    let code = std::io::Error::last_os_error().raw_os_error().unwrap_or(0);
    refuse(format_args!("{what} (error {code:#x})"))
}

/// A Direct3D 11 device on that card, or on the one Windows prefers.
fn create_device(adapter: Option<&IDXGIAdapter>) -> Result<ID3D11Device, ClientError> {
    // SAFETY: the library is Windows' own and stays loaded, the function has
    // the type in Microsoft's documentation, and it gets a place for the
    // device.
    unsafe {
        let library = LoadLibraryExW(w!("d3d11.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32).map_err(failed("cannot load d3d11.dll"))?;
        let create = GetProcAddress(library, s!("D3D11CreateDevice")).ok_or_else(|| refuse("d3d11.dll has no D3D11CreateDevice"))?;
        let create = std::mem::transmute::<unsafe extern "system" fn() -> isize, CreateDevice>(create);
        let (card, kind) = adapter.map_or((std::ptr::null_mut(), D3D_DRIVER_TYPE_HARDWARE), |card| (card.as_raw(), D3D_DRIVER_TYPE_UNKNOWN));
        let (nothing, mut device) = (std::ptr::null_mut(), None);
        create(card, kind, nothing, 0, std::ptr::null(), 0, D3D11_SDK_VERSION, &mut device, std::ptr::null_mut(), std::ptr::null_mut())
            .and_then(|| device.ok_or_else(windows::core::Error::empty))
            .map_err(failed("cannot make a Direct3D 11 device"))
    }
}

/// The device that lends its textures to one context.
pub(super) struct Interop {
    context: Arc<Context>,
    functions: InteropFunctions,
    device: Direct3D11,
    /// The driver's name for the device, a `HANDLE`.
    handle: usize,
}

impl Interop {
    pub(super) fn new(context: &Arc<Context>, gl: &Gl<'_>) -> Result<Arc<Self>, ClientError> {
        let functions: InteropFunctions = gl.functions()?;
        let preferred = create_device(None)?;
        // SAFETY: plain COM calls whose results are checked, here and below.
        let factory: IDXGIFactory1 = unsafe { preferred.cast::<IDXGIDevice>().and_then(|d| d.GetAdapter()).and_then(|a| a.GetParent()) }
            .map_err(failed("cannot list the graphics cards"))?;
        let cards = (0..).map_while(|n| unsafe { factory.EnumAdapters(n) }.ok());
        let others = cards.filter_map(|card| create_device(Some(&card)).ok());
        // OpenGL doesn't say which card the program's context is on, but it
        // takes a device of that one only.
        let mut refusal = refuse("there is no Direct3D 11 device");
        for device in std::iter::once(preferred).chain(others) {
            let own = match Direct3D11::new(&device) {
                Ok(own) => own,
                Err(error) => {
                    refusal = error;
                    continue;
                }
            };
            // SAFETY: the device is live.  A failure is null.
            let handle = unsafe { (functions.open_device)(device.as_raw()) } as usize;
            if handle != 0 {
                return Ok(Arc::new(Self { context: Arc::clone(context), functions, device: own, handle }));
            }
            refusal = last_error("no Direct3D 11 device can share textures with the program's context");
            // Also OpenGL's own note of it, if there is one.
            gl.forget_errors();
        }
        Err(refusal)
    }

    /// Give textures to OpenGL, or take them back.
    fn pass(&self, lent: &[&Lent], to_opengl: bool) -> Result<(), ClientError> {
        let objects: Vec<_> = lent.iter().map(|lent| lent.object as *mut c_void).collect();
        let count = i32::try_from(objects.len()).map_err(|_| refuse("too many images at once"))?;
        let (pass, what) = if to_opengl {
            (self.functions.lock, "cannot give a texture of Direct3D to OpenGL")
        } else {
            (self.functions.unlock, "cannot take a texture back from OpenGL")
        };
        // SAFETY: the list has `count` entries, all of this device.
        if unsafe { pass(self.handle as *mut c_void, count, objects.as_ptr()) } == 0 {
            return Err(last_error(what));
        }
        Ok(())
    }
}

impl Drop for Interop {
    fn drop(&mut self) {
        // Every texture holds on to this, so they are all unregistered, or
        // will be before this.
        let (f, handle, device) = (self.functions, self.handle, self.device.device().clone());
        self.context.discard(move |_| {
            // SAFETY: the device lives until after the call.
            if unsafe { (f.close_device)(handle as *mut c_void) } == 0 {
                tracing::debug!(error = %last_error("cannot close the device"), "ignored");
            }
            drop(device);
        });
    }
}

impl Way for Arc<Interop> {
    fn luid(&self) -> Option<u64> {
        self.device.adapter_luid()
    }

    fn open_fence(&self, _gl: &Gl<'_>, fence: &OwnedHandle) -> Result<(), ClientError> {
        self.device.open_fence(fence)
    }

    fn open_image(&self, gl: &Gl<'_>, image: &OwnedHandle, request: &SwapchainRequest, _internal: u32) -> Result<Image, ClientError> {
        let shared = self.device.open_texture(image)?;
        let format = formats::find(request.format).ok_or_else(|| refuse(format_args!("DXGI_FORMAT {} can't be shared", request.format)))?;
        let mut bind = if format.depth { D3D11_BIND_DEPTH_STENCIL.0 } else { D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0 };
        if request.usage & USAGE_UNORDERED != 0 && !format.depth && format.format != formats::RGBA8_SRGB {
            // No API lets compute shaders write gamma-encoded numbers.
            bind |= D3D11_BIND_UNORDERED_ACCESS.0;
        }
        let own = self.device.make_texture(&D3D11_TEXTURE2D_DESC {
            Width: request.width,
            Height: request.height,
            MipLevels: request.mip_count,
            ArraySize: request.array_size,
            // Not the family's: NVIDIA's driver lends nothing typeless.
            Format: DXGI_FORMAT(request.format as i32),
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: bind as u32,
            CPUAccessFlags: 0,
            MiscFlags: 0,
        })?;
        let mut texture = 0;
        let kind = if request.array_size > 1 { TEXTURE_2D_ARRAY } else { TEXTURE_2D };
        // SAFETY: there is a place for one name, and both the device and its
        // texture are live.
        let object = unsafe {
            (self.functions.generate_textures)(1, &mut texture);
            (self.functions.register)(self.handle as *mut c_void, own.as_raw(), texture, kind, READ_WRITE)
        };
        if object.is_null() {
            let error = last_error(&format!("the driver can't share a texture ({request:?})"));
            // SAFETY: the name is ours.
            unsafe { (gl.delete_textures)(1, &texture) };
            return Err(error);
        }
        // From here on, dropping it unregisters and deletes everything.
        let lent = Lent {
            interop: Arc::clone(self),
            object: object as usize,
            texture,
            own,
            shared,
            slices: request.array_size,
            levels: request.mip_count,
        };
        self.pass(&[&lent], true)?;
        gl.check(&format!("cannot share a texture ({request:?})"))?;
        Ok(Image {
            texture,
            shape: Texture { width: request.width, height: request.height, slices: request.array_size, samples: 1, format: request.format },
            backing: Backing::Lent(lent),
        })
    }

    fn signal(&self, gl: &Gl<'_>, value: u64, changed: &[Arc<Image>]) -> Result<(), ClientError> {
        let lent: Vec<_> = changed.iter().filter_map(|image| image.lent()).collect();
        if lent.is_empty() {
            return self.device.signal(value);
        }
        self.pass(&lent, false)?;
        lent.iter().for_each(|lent| lent.hand_over());
        let signalled = self.device.signal(value);
        // Also when that failed: the program goes on drawing into them.
        self.pass(&lent, true)?;
        gl.check("cannot share what was drawn")?;
        signalled
    }
}

/// A texture that OpenGL draws into, and the compositor's, which gets its
/// content.
pub(super) struct Lent {
    interop: Arc<Interop>,
    /// The driver's name for what is shared, a `HANDLE`.
    object: usize,
    /// OpenGL's name for it.
    texture: u32,
    own: ID3D11Texture2D,
    shared: ID3D11Texture2D,
    slices: u32,
    levels: u32,
}

impl Lent {
    /// Copy everything into the compositor's texture, which may have more
    /// levels.
    fn hand_over(&self) {
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        // SAFETY: plain COM calls.  Both textures have all these levels of
        // all these slices, in the same sizes and formats of one family.
        unsafe {
            self.shared.GetDesc(&mut desc);
            for (slice, level) in (0..self.slices).flat_map(|slice| (0..self.levels).map(move |level| (slice, level))) {
                let (to, from) = (slice * desc.MipLevels + level, slice * self.levels + level);
                self.interop.device.context().CopySubresourceRegion(&self.shared, to, 0, 0, 0, &self.own, from, None);
            }
        }
    }
}

impl Drop for Lent {
    fn drop(&mut self) {
        let (f, device, object, texture, own) = (self.interop.functions, self.interop.handle, self.object, self.texture, self.own.clone());
        self.interop.context.discard(move |gl| {
            let (device, object) = (device as *mut c_void, object as *mut c_void);
            // SAFETY: the texture lives until after the calls.
            unsafe {
                // Fails when an earlier failure left it unlocked already.
                (f.unlock)(device, 1, &object);
                if (f.unregister)(device, object) != 0 {
                    (gl.delete_textures)(1, &texture);
                } else {
                    tracing::debug!(error = %last_error("cannot unregister a texture"), "ignored");
                }
            }
            drop(own);
        });
    }
}
