//! Textures that are painted into.

use windows::Win32::Graphics::Direct3D::D3D11_SRV_DIMENSION_TEXTURE2D;
use windows::Win32::Graphics::Direct3D11::{
    ID3D11RenderTargetView, ID3D11ShaderResourceView, ID3D11Texture2D, D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE, D3D11_CPU_ACCESS_READ,
    D3D11_MAPPED_SUBRESOURCE, D3D11_MAP_READ, D3D11_RENDER_TARGET_VIEW_DESC, D3D11_RENDER_TARGET_VIEW_DESC_0, D3D11_RTV_DIMENSION_TEXTURE2D,
    D3D11_SHADER_RESOURCE_VIEW_DESC, D3D11_SHADER_RESOURCE_VIEW_DESC_0, D3D11_TEX2D_RTV, D3D11_TEX2D_SRV, D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT,
    D3D11_USAGE_STAGING,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT, DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_SAMPLE_DESC};

use super::{cannot, made, Gpu, GpuError};

/// Describe a texture with one slice and one sample.
pub(crate) fn texture_desc(width: u32, height: u32, levels: u32, format: DXGI_FORMAT, bind: u32) -> D3D11_TEXTURE2D_DESC {
    D3D11_TEXTURE2D_DESC {
        Width: width,
        Height: height,
        MipLevels: levels,
        ArraySize: 1,
        Format: format,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Usage: D3D11_USAGE_DEFAULT,
        BindFlags: bind,
        CPUAccessFlags: 0,
        MiscFlags: 0,
    }
}

impl Gpu {
    /// Make a texture.
    pub(crate) fn texture(&self, desc: &D3D11_TEXTURE2D_DESC) -> Result<ID3D11Texture2D, GpuError> {
        let mut texture = None;
        // SAFETY: the description and the out-pointer live for the call.
        unsafe { self.device.CreateTexture2D(desc, None, Some(&mut texture)) }.map_err(cannot("make a texture"))?;
        made(texture, "make a texture")
    }

    /// A view to read one mip level of a texture, or all of them.
    pub(crate) fn view(&self, texture: &ID3D11Texture2D, format: DXGI_FORMAT, level: Option<u32>) -> Result<ID3D11ShaderResourceView, GpuError> {
        let levels = D3D11_TEX2D_SRV { MostDetailedMip: level.unwrap_or(0), MipLevels: level.map_or(u32::MAX, |_| 1) };
        let desc = D3D11_SHADER_RESOURCE_VIEW_DESC {
            Format: format,
            ViewDimension: D3D11_SRV_DIMENSION_TEXTURE2D,
            Anonymous: D3D11_SHADER_RESOURCE_VIEW_DESC_0 { Texture2D: levels },
        };
        let mut view = None;
        // SAFETY: as above.
        unsafe { self.device.CreateShaderResourceView(texture, Some(&desc), Some(&mut view)) }.map_err(cannot("read from a texture"))?;
        made(view, "read from a texture")
    }

    /// A view to draw into one mip level of a texture.
    pub(crate) fn target(&self, texture: &ID3D11Texture2D, format: DXGI_FORMAT, level: u32) -> Result<ID3D11RenderTargetView, GpuError> {
        let desc = D3D11_RENDER_TARGET_VIEW_DESC {
            Format: format,
            ViewDimension: D3D11_RTV_DIMENSION_TEXTURE2D,
            Anonymous: D3D11_RENDER_TARGET_VIEW_DESC_0 { Texture2D: D3D11_TEX2D_RTV { MipSlice: level } },
        };
        let mut view = None;
        // SAFETY: as above.
        unsafe { self.device.CreateRenderTargetView(texture, Some(&desc), Some(&mut view)) }.map_err(cannot("draw into a texture"))?;
        made(view, "draw into a texture")
    }

    /// Copy a mip level of a texture with four bytes per pixel to the CPU.
    /// Waits for the GPU.
    pub fn read(&self, texture: &ID3D11Texture2D, level: u32) -> Result<Vec<u8>, GpuError> {
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        // SAFETY: plain COM calls; every row is copied from within the
        // mapped memory, which has at least `RowPitch` times the height.
        unsafe {
            texture.GetDesc(&mut desc);
            let (width, height) = ((desc.Width >> level).max(1), (desc.Height >> level).max(1));
            desc.Width = width;
            desc.Height = height;
            desc.MipLevels = 1;
            desc.Usage = D3D11_USAGE_STAGING;
            desc.BindFlags = 0;
            desc.MiscFlags = 0;
            desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ.0 as u32;
            let staging = self.texture(&desc)?;
            self.context.CopySubresourceRegion(&staging, 0, 0, 0, 0, texture, level, None);
            let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
            self.context.Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped)).map_err(cannot("read a texture"))?;
            let row = width as usize * 4;
            let mut bytes = Vec::with_capacity(row * height as usize);
            for y in 0..height as usize {
                bytes.extend_from_slice(std::slice::from_raw_parts(mapped.pData.cast::<u8>().add(y * mapped.RowPitch as usize), row));
            }
            self.context.Unmap(&staging, 0);
            Ok(bytes)
        }
    }
}

/// What egui's shapes are drawn into: gamma-encoded colours, multiplied by
/// alpha.
pub struct Canvas {
    width: u32,
    height: u32,
    texture: ID3D11Texture2D,
    target: ID3D11RenderTargetView,
    view: ID3D11ShaderResourceView,
}

impl Canvas {
    /// Make one.
    pub fn new(gpu: &Gpu, width: u32, height: u32) -> Result<Self, GpuError> {
        let format = DXGI_FORMAT_R8G8B8A8_UNORM;
        let bind = (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32;
        let texture = gpu.texture(&texture_desc(width, height, 1, format, bind))?;
        Ok(Self { width, height, target: gpu.target(&texture, format, 0)?, view: gpu.view(&texture, format, None)?, texture })
    }

    /// Make one with a picture in it: four bytes per pixel, gamma-encoded
    /// and multiplied by alpha.
    pub fn with_pixels(gpu: &Gpu, width: u32, height: u32, pixels: &[u8]) -> Result<Self, GpuError> {
        let canvas = Self::new(gpu, width, height)?;
        canvas.write(gpu, pixels);
        Ok(canvas)
    }

    /// Replace the whole picture.  Nothing happens when `pixels` has another
    /// size.
    pub fn write(&self, gpu: &Gpu, pixels: &[u8]) {
        if pixels.len() != self.width as usize * self.height as usize * 4 {
            return;
        }
        // SAFETY: the pixels have the size of the texture.
        unsafe { gpu.context.UpdateSubresource(&self.texture, 0, None, pixels.as_ptr().cast(), self.width * 4, 0) };
    }

    /// Width and height in pixels.
    pub fn size(&self) -> [u32; 2] {
        [self.width, self.height]
    }

    pub(crate) fn target(&self) -> &ID3D11RenderTargetView {
        &self.target
    }

    pub(crate) fn view(&self) -> &ID3D11ShaderResourceView {
        &self.view
    }

    /// Its pixels as red, green, blue and alpha.  Waits for the GPU.
    pub fn read(&self, gpu: &Gpu) -> Result<Vec<u8>, GpuError> {
        gpu.read(&self.texture, 0)
    }
}

/// One mip level of a [`Target`].
pub(crate) struct Level {
    pub width: u32,
    pub height: u32,
    pub target: ID3D11RenderTargetView,
    pub view: ID3D11ShaderResourceView,
}

/// A texture that the compositor shows, with a view for each of its levels.
pub struct Target {
    levels: Vec<Level>,
}

impl Target {
    /// For a texture whose `_SRGB` format is `format`.
    pub fn new(gpu: &Gpu, texture: &ID3D11Texture2D, format: DXGI_FORMAT) -> Result<Self, GpuError> {
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        // SAFETY: plain COM call that fills the structure.
        unsafe { texture.GetDesc(&mut desc) };
        let levels = (0..desc.MipLevels)
            .map(|level| {
                Ok(Level {
                    width: (desc.Width >> level).max(1),
                    height: (desc.Height >> level).max(1),
                    target: gpu.target(texture, format, level)?,
                    view: gpu.view(texture, format, Some(level))?,
                })
            })
            .collect::<Result<Vec<_>, GpuError>>()?;
        Ok(Self { levels })
    }

    pub(crate) fn levels(&self) -> &[Level] {
        &self.levels
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gpu::{Adapter, Blend};
    use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_R8G8B8A8_TYPELESS, DXGI_FORMAT_R8G8B8A8_UNORM_SRGB};

    /// A shared texture as the compositor makes them, without the sharing.
    fn shared(gpu: &Gpu, width: u32, height: u32, levels: u32) -> (ID3D11Texture2D, Target) {
        let bind = (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32;
        let texture = gpu.texture(&texture_desc(width, height, levels, DXGI_FORMAT_R8G8B8A8_TYPELESS, bind)).unwrap();
        let target = Target::new(gpu, &texture, DXGI_FORMAT_R8G8B8A8_UNORM_SRGB).unwrap();
        (texture, target)
    }

    fn canvas_with(gpu: &Gpu, width: u32, height: u32, pixel: impl Fn(u32, u32) -> [u8; 4]) -> Canvas {
        let pixels: Vec<u8> = (0..height).flat_map(|y| (0..width).map(move |x| (x, y))).flat_map(|(x, y)| pixel(x, y)).collect();
        Canvas::with_pixels(gpu, width, height, &pixels).unwrap()
    }

    #[test]
    fn opaque_colours_reach_the_compositor_unchanged() {
        let gpu = Gpu::new(Adapter::Software).unwrap();
        let canvas = canvas_with(&gpu, 4, 4, |x, _| [[0, 0, 0, 255], [255, 255, 255, 255], [109, 146, 155, 255], [10, 200, 3, 255]][x as usize]);
        let (texture, target) = shared(&gpu, 4, 4, 1);
        gpu.publish(&canvas, &target);
        let pixels = gpu.read(&texture, 0).unwrap();
        for (x, wanted) in [[0, 0, 0, 255], [255, 255, 255, 255], [109, 146, 155, 255], [10, 200, 3, 255]].iter().enumerate() {
            let got = &pixels[x * 4..x * 4 + 4];
            assert!(got.iter().zip(wanted).all(|(a, b)| a.abs_diff(*b) <= 1), "{got:?} instead of {wanted:?}");
        }
    }

    #[test]
    fn translucent_colours_are_multiplied_by_alpha_in_linear_light() {
        let gpu = Gpu::new(Adapter::Software).unwrap();
        // White at half opacity, as egui writes it, and nothing at all.
        let canvas = canvas_with(&gpu, 2, 1, |x, _| if x == 0 { [128, 128, 128, 128] } else { [0; 4] });
        let (texture, target) = shared(&gpu, 2, 1, 1);
        gpu.publish(&canvas, &target);
        let pixels = gpu.read(&texture, 0).unwrap();
        // Half the light of white is 188 in sRGB.
        assert!(pixels[0].abs_diff(188) <= 1 && pixels[3] == 128, "{pixels:?}");
        assert_eq!(pixels[4..8], [0; 4]);
    }

    #[test]
    fn smaller_levels_average_light() {
        let gpu = Gpu::new(Adapter::Software).unwrap();
        let canvas = canvas_with(&gpu, 8, 8, |x, y| if (x + y) % 2 == 0 { [255; 4] } else { [0, 0, 0, 255] });
        let (texture, target) = shared(&gpu, 8, 8, 3);
        gpu.publish(&canvas, &target);
        for level in [1, 2] {
            let pixels = gpu.read(&texture, level).unwrap();
            assert_eq!(pixels.len(), 4 * (8 >> level) * (8 >> level));
            // A fine chequerboard looks like half the light, not like 128.
            assert!(pixels.chunks(4).all(|p| p[0].abs_diff(188) <= 2 && p[3] == 255), "{pixels:?}");
        }
    }

    #[test]
    fn white_inverts_what_is_below() {
        let gpu = Gpu::new(Adapter::Software).unwrap();
        let below = canvas_with(&gpu, 2, 1, |_, _| [200, 50, 0, 255]);
        let above = canvas_with(&gpu, 2, 1, |x, _| if x == 0 { [255, 255, 255, 0] } else { [0; 4] });
        gpu.begin(below.target(), 2, 1, Blend::Invert);
        gpu.draw_placed(above.view(), [[0.0, 0.0], [1.0, 0.0], [0.0, 1.0], [1.0, 1.0]]);
        assert_eq!(below.read(&gpu).unwrap(), [55, 205, 255, 255, 200, 50, 0, 255]);
    }
}
