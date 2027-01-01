//! Programs that draw with Direct3D 11.

use std::ffi::c_void;

use openvrx_client::graphics::d3d11::Direct3D11;
use openvrx_client::graphics::{GraphicsDevice, OpenSwapchain};
use openvrx_client::Session;
use openvrx_dashboard::gpu::{Adapter, Canvas, Gpu, Target};
use windows::core::Interface;
use windows::Win32::Graphics::Direct3D11::ID3D11Texture2D;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_R8G8B8A8_UNORM_SRGB;

/// What a program tells the client library about.
pub type Graphics = Direct3D11;

/// A program's device on the compositor's card.
pub fn open(session: &Session) -> (Gpu, Graphics) {
    let luid = session.link().display().and_then(|d| d.adapter_luid).expect("the compositor's adapter");
    let gpu = Gpu::new(Adapter::Luid(luid)).unwrap();
    let device = Direct3D11::new(&gpu.device).unwrap();
    device.import_fence(session.take_fence().unwrap()).unwrap();
    (gpu, device)
}

/// Put a picture into the first image of a chain.
pub fn put(gpu: &Gpu, chain: &OpenSwapchain, canvas: &Canvas) {
    let pointer = chain.images.native()[0] as *mut c_void;
    // SAFETY: the number is a pointer to the texture, which lives as long
    // as `chain`.
    let texture = unsafe { ID3D11Texture2D::from_raw_borrowed(&pointer) }.expect("a texture");
    let target = Target::new(gpu, texture, DXGI_FORMAT_R8G8B8A8_UNORM_SRGB).unwrap();
    gpu.publish(canvas, &target);
}
