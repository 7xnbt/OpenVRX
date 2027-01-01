//! The compositor's side with Direct3D 11.

use std::os::windows::io::{AsRawHandle, OwnedHandle};
use std::time::{Duration, Instant};

use openvrx_compositor::gpu::{AdapterChoice, Gpu};
use openvrx_ipc::formats::FORMATS;
use windows::Win32::Foundation::HANDLE;
use windows::Win32::Graphics::Direct3D11::{
    ID3D11Fence, ID3D11Texture2D, D3D11_CPU_ACCESS_READ, D3D11_MAPPED_SUBRESOURCE, D3D11_MAP_READ, D3D11_TEXTURE2D_DESC, D3D11_USAGE_STAGING,
};

use super::{Picture, PATIENCE};

/// A texture of the runtime as this side has it.
pub type Texture = ID3D11Texture2D;

/// Reads textures with a Direct3D 11 device of its own, as the compositor
/// would.
pub struct Reader {
    gpu: Gpu,
    fence: ID3D11Fence,
}

impl Reader {
    pub fn new(adapter: AdapterChoice, fence: &OwnedHandle) -> Self {
        let gpu = Gpu::new(adapter, false).expect("a device to read with");
        let mut opened = None;
        unsafe { gpu.device.OpenSharedFence(HANDLE(fence.as_raw_handle()), &mut opened) }.expect("the fence opens");
        Self { gpu, fence: opened.unwrap() }
    }

    /// Wait until the program's GPU work before signal `value` is done.
    pub fn wait(&self, value: u64) {
        let deadline = Instant::now() + PATIENCE;
        while unsafe { self.fence.GetCompletedValue() } < value {
            assert!(Instant::now() < deadline, "the fence never reached {value}");
            std::thread::sleep(Duration::from_micros(200));
        }
    }

    pub fn open(&self, image: &OwnedHandle) -> ID3D11Texture2D {
        unsafe { self.gpu.device.OpenSharedResource1(HANDLE(image.as_raw_handle())) }.expect("the image opens")
    }

    /// Fill a texture that has one slice, one level and four bytes per pixel.
    /// When this returns, the GPU has done it.
    pub fn fill(&self, texture: &ID3D11Texture2D, pixel: [u8; 4]) {
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        unsafe { texture.GetDesc(&mut desc) };
        let bytes = pixel.repeat((desc.Width * desc.Height) as usize);
        unsafe { self.gpu.context.UpdateSubresource(texture, 0, None, bytes.as_ptr().cast(), desc.Width * 4, 0) };
        // Reading waits for the GPU.
        assert_eq!(self.read(texture, 0, 0).pixel(0, 0), pixel);
    }

    /// Copy one mip level of one slice to the CPU.
    pub fn read(&self, texture: &ID3D11Texture2D, mip: u32, slice: u32) -> Picture {
        unsafe {
            let mut desc = D3D11_TEXTURE2D_DESC::default();
            texture.GetDesc(&mut desc);
            let (levels, format) = (desc.MipLevels, desc.Format.0 as u32);
            let pixel_bytes = FORMATS.iter().find(|f| f.texture == format).expect("a format of the list").bytes as usize;
            desc.Width = (desc.Width >> mip).max(1);
            desc.Height = (desc.Height >> mip).max(1);
            desc.MipLevels = 1;
            desc.ArraySize = 1;
            desc.Usage = D3D11_USAGE_STAGING;
            desc.BindFlags = 0;
            desc.MiscFlags = 0;
            desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ.0 as u32;
            let mut staging = None;
            self.gpu.device.CreateTexture2D(&desc, None, Some(&mut staging)).expect("a texture to read from");
            let staging = staging.unwrap();
            // Without a region, because depth can only be copied as a whole.
            self.gpu.context.CopySubresourceRegion(&staging, 0, 0, 0, 0, texture, slice * levels + mip, None);
            let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
            self.gpu.context.Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped)).expect("the pixels");
            let row = desc.Width as usize * pixel_bytes;
            let mut bytes = Vec::with_capacity(row * desc.Height as usize);
            for y in 0..desc.Height as usize {
                let start = mapped.pData.cast::<u8>().add(y * mapped.RowPitch as usize);
                bytes.extend_from_slice(std::slice::from_raw_parts(start, row));
            }
            self.gpu.context.Unmap(&staging, 0);
            Picture { width: desc.Width, height: desc.Height, pixel_bytes, bytes }
        }
    }
}
