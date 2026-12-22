//! Textures that always hold what the eyes see, for recording programs and
//! for windows that show what happens in VR.

use std::collections::HashMap;
use std::ffi::c_void;
use std::os::windows::io::{AsRawHandle, OwnedHandle};
use std::sync::Mutex;

use openvrx_client::graphics::opengl::{OpenGl, Sharing};
use openvrx_client::graphics::{GraphicsDevice, SwapchainImages};
use openvrx_client::{handles, ClientError};
use openvrx_ipc::session::{AppRequest, AppResponse, SwapchainRequest};
use windows::core::{IUnknown, Interface};
use windows::Win32::Foundation::HANDLE;
use windows::Win32::Graphics::Direct3D::D3D11_SRV_DIMENSION_TEXTURE2D;
use windows::Win32::Graphics::Direct3D11::{
    ID3D11Device, ID3D11Device1, ID3D11DeviceChild, ID3D11ShaderResourceView, ID3D11Texture2D, D3D11_SHADER_RESOURCE_VIEW_DESC,
    D3D11_SHADER_RESOURCE_VIEW_DESC_0, D3D11_TEX2D_SRV,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT;

use super::CompositorError;
use crate::abi::Out;
use crate::program::{lock, Program};

/// The textures OpenGL programs have, by their names.  They go away with the
/// context they belong to.
#[derive(Default)]
pub(super) struct Mirrors(Mutex<HashMap<u32, GlMirror>>);

struct GlMirror {
    // The images before the device they are on.
    _images: Box<dyn SwapchainImages>,
    _device: OpenGl,
}

struct Mirror {
    image: OwnedHandle,
    format: u32,
    size: [u32; 2],
}

fn open(program: &Program, eye: i32) -> Result<Mirror, ClientError> {
    let eye = u32::from(eye == 1);
    match program.link().app(AppRequest::OpenMirror { eye })? {
        AppResponse::Mirror { image, texture_format, size } => {
            let image = handles::take(image).map_err(|error| ClientError::Graphics(format!("the mirror texture can't be opened: {error}")))?;
            Ok(Mirror { image, format: texture_format, size })
        }
        other => Err(ClientError::Incompatible(format!("the runtime answered with {other:?}"))),
    }
}

/// The format to read a texture in.  Typeless ones need to be told.
fn readable(format: u32) -> DXGI_FORMAT {
    DXGI_FORMAT(match format {
        27 => 29,
        90 => 91,
        other => other as i32,
    })
}

/// A view of the mirror texture on the program's device.
fn view(program: &Program, eye: i32, device: &ID3D11Device) -> Result<ID3D11ShaderResourceView, CompositorError> {
    let mirror = open(program, eye).map_err(|error| {
        tracing::warn!("there is no mirror texture: {error}");
        CompositorError::REQUEST_FAILED
    })?;
    let description = D3D11_SHADER_RESOURCE_VIEW_DESC {
        Format: readable(mirror.format),
        ViewDimension: D3D11_SRV_DIMENSION_TEXTURE2D,
        Anonymous: D3D11_SHADER_RESOURCE_VIEW_DESC_0 { Texture2D: D3D11_TEX2D_SRV { MostDetailedMip: 0, MipLevels: 1 } },
    };
    let mut view = None;
    // SAFETY: the handle is valid during the call, and the description fits
    // the texture.
    let made = unsafe {
        device.cast::<ID3D11Device1>().and_then(|device| {
            let texture: ID3D11Texture2D = device.OpenSharedResource1(HANDLE(mirror.image.as_raw_handle()))?;
            device.CreateShaderResourceView(&texture, Some(&description), Some(&mut view))
        })
    };
    match (made, view) {
        (Ok(()), Some(view)) => Ok(view),
        (made, _) => {
            tracing::warn!(?made, "the mirror texture can't be used on the program's device");
            Err(CompositorError::SHARED_TEXTURES_NOT_SUPPORTED)
        }
    }
}

/// `object` is a device, or anything that was made by one.
pub(super) fn get_mirror_texture_d3d11(program: &Program, eye: i32, object: *mut c_void, out: Out<*mut c_void>) -> CompositorError {
    out.write(std::ptr::null_mut());
    // SAFETY: the program passes a live object or nothing.
    let device = unsafe { IUnknown::from_raw_borrowed(&object) }.and_then(|object| {
        let child = || object.cast::<ID3D11DeviceChild>().and_then(|child| unsafe { child.GetDevice() });
        object.cast::<ID3D11Device>().or_else(|_| child()).ok()
    });
    let Some(device) = device.filter(|_| out.is_wanted()) else { return CompositorError::REQUEST_FAILED };
    match view(program, eye, &device) {
        Ok(view) => {
            // The reference is the program's now.
            out.write(view.into_raw());
            CompositorError::NONE
        }
        Err(code) => code,
    }
}

pub(super) fn release_mirror_texture_d3d11(_: &Program, view: *mut c_void) {
    if !view.is_null() {
        // SAFETY: it is the reference that the program got above.
        drop(unsafe { ID3D11ShaderResourceView::from_raw(view) });
    }
}

/// The handle is the texture's name once more: access needs no lock.
pub(super) fn get_mirror_texture_gl(program: &Program, eye: i32, name: Out<u32>, handle: Out<*mut c_void>) -> CompositorError {
    let made = open(program, eye).and_then(|mirror| {
        let device = OpenGl::current()?;
        if device.sharing() != Sharing::MemoryObjects {
            // The other way only goes from the program to the compositor.
            return Err(ClientError::Graphics("the OpenGL driver lacks GL_EXT_memory_object_win32, which this needs".into()));
        }
        let request = SwapchainRequest { images: 1, ..SwapchainRequest::new(mirror.size[0], mirror.size[1], 1, readable(mirror.format).0 as u32) };
        let images = device.import_images(vec![mirror.image], &request)?;
        Ok((images, device))
    });
    let (images, device) = match made {
        Ok(made) => made,
        Err(error) => {
            tracing::warn!("there is no mirror texture: {error}");
            return CompositorError::REQUEST_FAILED;
        }
    };
    let Some(texture) = images.native().first().and_then(|name| u32::try_from(*name).ok()) else {
        return CompositorError::REQUEST_FAILED;
    };
    name.write(texture);
    handle.write(texture as usize as *mut c_void);
    lock(&program.states.compositor.mirrors.0).insert(texture, GlMirror { _images: images, _device: device });
    CompositorError::NONE
}

pub(super) fn release_shared_gl_texture(program: &Program, name: u32, _handle: *mut c_void) -> bool {
    let mirror = lock(&program.states.compositor.mirrors.0).remove(&name);
    mirror.is_some()
}

/// The compositor doesn't lock the texture either: at worst a picture shows
/// parts of two frames.
pub(super) fn lock_gl_shared_texture_for_access(_: &Program, _handle: *mut c_void) {}

pub(super) fn unlock_gl_shared_texture_for_access(_: &Program, _handle: *mut c_void) {}
