//! Draws what egui tessellated.

use std::collections::HashMap;

use egui::epaint::{ImageData, ImageDelta, Primitive, Vertex};
use egui::{ClippedPrimitive, Color32, TextureId, TexturesDelta};
use windows::core::s;
use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct3D11::{
    ID3D11Buffer, ID3D11Device, ID3D11InputLayout, ID3D11PixelShader, ID3D11ShaderResourceView, ID3D11Texture2D, ID3D11VertexShader, D3D11_BIND_FLAG,
    D3D11_BIND_INDEX_BUFFER, D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE, D3D11_BIND_VERTEX_BUFFER, D3D11_BOX, D3D11_BUFFER_DESC,
    D3D11_CPU_ACCESS_WRITE, D3D11_INPUT_ELEMENT_DESC, D3D11_INPUT_PER_VERTEX_DATA, D3D11_MAPPED_SUBRESOURCE, D3D11_MAP_WRITE_DISCARD,
    D3D11_RESOURCE_MISC_GENERATE_MIPS, D3D11_USAGE_DYNAMIC,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT, DXGI_FORMAT_R32G32_FLOAT, DXGI_FORMAT_R32_UINT, DXGI_FORMAT_R8G8B8A8_UNORM};

use super::canvas::texture_desc;
use super::{cannot, constant_buffer, made, shaders, Blend, Canvas, Gpu, GpuError};

const VERTEX: usize = std::mem::size_of::<Vertex>();

/// A texture egui manages.
struct Picture {
    size: [usize; 2],
    texture: ID3D11Texture2D,
    view: ID3D11ShaderResourceView,
    /// It has smaller levels, to be made anew when it changes.
    levels: bool,
}

/// A buffer the CPU fills anew for every canvas.
struct Dynamic {
    buffer: ID3D11Buffer,
    capacity: usize,
    bind: D3D11_BIND_FLAG,
}

impl Dynamic {
    fn new(device: &ID3D11Device, capacity: usize, bind: D3D11_BIND_FLAG) -> Result<Self, GpuError> {
        let desc = D3D11_BUFFER_DESC {
            ByteWidth: capacity as u32,
            Usage: D3D11_USAGE_DYNAMIC,
            BindFlags: bind.0 as u32,
            CPUAccessFlags: D3D11_CPU_ACCESS_WRITE.0 as u32,
            ..Default::default()
        };
        let mut buffer = None;
        // SAFETY: the description and the out-pointer live for the call.
        unsafe { device.CreateBuffer(&desc, None, Some(&mut buffer)) }.map_err(cannot("make a buffer"))?;
        Ok(Self { buffer: made(buffer, "make a buffer")?, capacity, bind })
    }

    /// Replace the content by `parts`, one after the other.
    fn fill<T: Copy>(&mut self, gpu: &Gpu, parts: &[&[T]]) -> Result<(), GpuError> {
        let bytes: usize = parts.iter().map(|p| std::mem::size_of_val(*p)).sum();
        if bytes > self.capacity {
            *self = Self::new(&gpu.device, bytes.next_power_of_two(), self.bind)?;
        }
        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        // SAFETY: the buffer has room for all parts, which was just made
        // sure of, and nobody else has it while it is mapped.  `T` is plain
        // data: egui's vertices and indices.
        unsafe {
            gpu.context.Map(&self.buffer, 0, D3D11_MAP_WRITE_DISCARD, 0, Some(&mut mapped)).map_err(cannot("fill a buffer"))?;
            let mut target = mapped.pData.cast::<u8>();
            for part in parts {
                let size = std::mem::size_of_val(*part);
                std::ptr::copy_nonoverlapping(part.as_ptr().cast::<u8>(), target, size);
                target = target.add(size);
            }
            gpu.context.Unmap(&self.buffer, 0);
        }
        Ok(())
    }
}

/// Draws egui's shapes into canvases, and keeps egui's textures.  One
/// painter serves every panel of an egui context.
pub struct Painter {
    vertex: ID3D11VertexShader,
    pixel: ID3D11PixelShader,
    layout: ID3D11InputLayout,
    points: ID3D11Buffer,
    vertices: Dynamic,
    indices: Dynamic,
    pictures: HashMap<TextureId, Picture>,
}

impl Painter {
    /// Make one.
    pub fn new(gpu: &Gpu) -> Result<Self, GpuError> {
        let (vertex, code) = shaders::vertex(&gpu.device, "shape_vertex")?;
        let element = |name, format: DXGI_FORMAT, offset| D3D11_INPUT_ELEMENT_DESC {
            SemanticName: name,
            SemanticIndex: 0,
            Format: format,
            InputSlot: 0,
            AlignedByteOffset: offset,
            InputSlotClass: D3D11_INPUT_PER_VERTEX_DATA,
            InstanceDataStepRate: 0,
        };
        // The order of epaint's `Vertex`.
        let elements = [
            element(s!("POSITION"), DXGI_FORMAT_R32G32_FLOAT, std::mem::offset_of!(Vertex, pos) as u32),
            element(s!("TEXCOORD"), DXGI_FORMAT_R32G32_FLOAT, std::mem::offset_of!(Vertex, uv) as u32),
            element(s!("COLOR"), DXGI_FORMAT_R8G8B8A8_UNORM, std::mem::offset_of!(Vertex, color) as u32),
        ];
        let mut layout = None;
        // SAFETY: the descriptions, the code and the out-pointer live for
        // the call.
        unsafe { gpu.device.CreateInputLayout(&elements, &code, Some(&mut layout)) }.map_err(cannot("describe vertices"))?;
        Ok(Self {
            vertex,
            pixel: shaders::pixel(&gpu.device, "shape_pixel")?,
            layout: made(layout, "describe vertices")?,
            points: constant_buffer(&gpu.device, 16)?,
            vertices: Dynamic::new(&gpu.device, 1 << 18, D3D11_BIND_VERTEX_BUFFER)?,
            indices: Dynamic::new(&gpu.device, 1 << 17, D3D11_BIND_INDEX_BUFFER)?,
            pictures: HashMap::new(),
        })
    }

    /// Take over the textures egui made or changed.  The ones it doesn't
    /// need any more are to be dropped after painting, with
    /// [`Painter::forget`].
    pub fn update(&mut self, gpu: &Gpu, delta: &TexturesDelta) -> Result<(), GpuError> {
        delta.set.iter().try_for_each(|(id, change)| self.change(gpu, *id, change))
    }

    /// Drop textures.
    pub fn forget(&mut self, textures: &[TextureId]) {
        for id in textures {
            self.pictures.remove(id);
        }
    }

    fn change(&mut self, gpu: &Gpu, id: TextureId, delta: &ImageDelta) -> Result<(), GpuError> {
        let size = delta.image.size();
        let pixels: std::borrow::Cow<'_, [Color32]> = match &delta.image {
            ImageData::Color(image) => std::borrow::Cow::Borrowed(&image.pixels),
            ImageData::Font(image) => std::borrow::Cow::Owned(image.srgba_pixels(None).collect()),
        };
        if size[0] == 0 || size[1] == 0 || pixels.len() != size[0] * size[1] {
            tracing::warn!(?id, ?size, "egui sent a texture that makes no sense");
            return Ok(());
        }
        if delta.pos.is_none() && self.pictures.get(&id).is_none_or(|p| p.size != size) {
            self.pictures.insert(id, Self::picture(gpu, size, delta.options.mipmap_mode.is_some())?);
        }
        let Some(picture) = self.pictures.get(&id) else {
            tracing::warn!(?id, "egui changed a texture it never made");
            return Ok(());
        };
        let [x, y] = delta.pos.unwrap_or([0, 0]);
        if x + size[0] > picture.size[0] || y + size[1] > picture.size[1] {
            tracing::warn!(?id, ?size, x, y, "egui changed a part outside of its texture");
            return Ok(());
        }
        let area = D3D11_BOX { left: x as u32, top: y as u32, front: 0, right: (x + size[0]) as u32, bottom: (y + size[1]) as u32, back: 1 };
        // SAFETY: the area lies within the texture, and there are as many
        // pixels of four bytes as it needs; both were checked above.
        unsafe {
            gpu.context.UpdateSubresource(&picture.texture, 0, Some(&area), pixels.as_ptr().cast(), size[0] as u32 * 4, 0);
            if picture.levels {
                gpu.context.GenerateMips(&picture.view);
            }
        }
        Ok(())
    }

    fn picture(gpu: &Gpu, size: [usize; 2], levels: bool) -> Result<Picture, GpuError> {
        let format = DXGI_FORMAT_R8G8B8A8_UNORM;
        let mut desc = texture_desc(size[0] as u32, size[1] as u32, 1, format, D3D11_BIND_SHADER_RESOURCE.0 as u32);
        if levels {
            desc.MipLevels = 0;
            desc.BindFlags |= D3D11_BIND_RENDER_TARGET.0 as u32;
            desc.MiscFlags = D3D11_RESOURCE_MISC_GENERATE_MIPS.0 as u32;
        }
        let texture = gpu.texture(&desc)?;
        Ok(Picture { size, view: gpu.view(&texture, format, None)?, texture, levels })
    }

    /// Draw shapes into an emptied canvas.
    pub fn paint(&mut self, gpu: &Gpu, canvas: &Canvas, shapes: &[ClippedPrimitive], pixels_per_point: f32) -> Result<(), GpuError> {
        let meshes: Vec<_> = shapes
            .iter()
            .filter_map(|shape| match &shape.primitive {
                Primitive::Mesh(mesh) if !mesh.indices.is_empty() && mesh.is_valid() => Some((shape.clip_rect, mesh)),
                Primitive::Mesh(_) => None,
                Primitive::Callback(_) => {
                    tracing::warn!("the dashboard can't draw egui's callbacks");
                    None
                }
            })
            .collect();
        let [width, height] = canvas.size();
        gpu.begin(canvas.target(), width, height, Blend::Over);
        // SAFETY: plain COM call with an object of this device.
        unsafe { gpu.context.ClearRenderTargetView(canvas.target(), &[0.0; 4]) };
        if meshes.is_empty() {
            return Ok(());
        }
        self.vertices.fill(gpu, &meshes.iter().map(|(_, m)| m.vertices.as_slice()).collect::<Vec<_>>())?;
        self.indices.fill(gpu, &meshes.iter().map(|(_, m)| m.indices.as_slice()).collect::<Vec<_>>())?;
        let points = [width as f32 / pixels_per_point, height as f32 / pixels_per_point, 0.0, 0.0];
        // SAFETY: plain COM calls with objects of this device; the buffers
        // were filled with exactly the meshes that are drawn, whose indices
        // are valid.
        unsafe {
            let context = &gpu.context;
            context.UpdateSubresource(&self.points, 0, None, points.as_ptr().cast(), 0, 0);
            context.IASetInputLayout(&self.layout);
            let (buffer, stride, offset) = (Some(self.vertices.buffer.clone()), VERTEX as u32, 0);
            context.IASetVertexBuffers(0, 1, Some(&buffer), Some(&stride), Some(&offset));
            context.IASetIndexBuffer(&self.indices.buffer, DXGI_FORMAT_R32_UINT, 0);
            context.VSSetShader(&self.vertex, None);
            context.VSSetConstantBuffers(0, Some(&[Some(self.points.clone())]));
            context.PSSetShader(&self.pixel, None);
            let (mut first_vertex, mut first_index) = (0, 0);
            for (clip, mesh) in meshes {
                let clip = RECT {
                    left: (clip.min.x * pixels_per_point).round().clamp(0.0, width as f32) as i32,
                    top: (clip.min.y * pixels_per_point).round().clamp(0.0, height as f32) as i32,
                    right: (clip.max.x * pixels_per_point).round().clamp(0.0, width as f32) as i32,
                    bottom: (clip.max.y * pixels_per_point).round().clamp(0.0, height as f32) as i32,
                };
                if let Some(picture) = self.pictures.get(&mesh.texture_id).filter(|_| clip.right > clip.left && clip.bottom > clip.top) {
                    context.RSSetScissorRects(Some(&[clip]));
                    context.PSSetShaderResources(0, Some(&[Some(picture.view.clone())]));
                    context.DrawIndexed(mesh.indices.len() as u32, first_index, first_vertex);
                }
                first_vertex += mesh.vertices.len() as i32;
                first_index += mesh.indices.len() as u32;
            }
            context.PSSetShaderResources(0, Some(&[None]));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gpu::Adapter;
    use egui::{pos2, vec2, Rect, TextureOptions};

    /// Draw one frame of a user interface.
    fn draw(gpu: &Gpu, painter: &mut Painter, ctx: &egui::Context, size: [u32; 2], ui: impl FnMut(&egui::Context)) -> Vec<u8> {
        let screen = Rect::from_min_size(pos2(0.0, 0.0), vec2(size[0] as f32, size[1] as f32));
        let output = ctx.run(egui::RawInput { screen_rect: Some(screen), ..Default::default() }, ui);
        let shapes = ctx.tessellate(output.shapes, 1.0);
        let canvas = Canvas::new(gpu, size[0], size[1]).unwrap();
        painter.update(gpu, &output.textures_delta).unwrap();
        painter.paint(gpu, &canvas, &shapes, 1.0).unwrap();
        painter.forget(&output.textures_delta.free);
        canvas.read(gpu).unwrap()
    }

    fn pixel(pixels: &[u8], width: u32, x: u32, y: u32) -> [u8; 4] {
        let at = ((y * width + x) * 4) as usize;
        pixels[at..at + 4].try_into().unwrap()
    }

    #[test]
    fn shapes_clipping_and_pictures_come_out_right() {
        let gpu = Gpu::new(Adapter::Software).unwrap();
        let mut painter = Painter::new(&gpu).unwrap();
        let ctx = egui::Context::default();
        let red_and_green = egui::ColorImage { size: [2, 1], pixels: vec![Color32::RED, Color32::GREEN] };
        let picture = ctx.load_texture("test", red_and_green, TextureOptions::NEAREST);
        let pixels = draw(&gpu, &mut painter, &ctx, [64, 32], |ctx| {
            let painter = ctx.debug_painter();
            painter.rect_filled(Rect::from_min_max(pos2(4.0, 4.0), pos2(12.0, 12.0)), 0.0, Color32::from_rgb(109, 146, 155));
            let clipped = painter.with_clip_rect(Rect::from_min_max(pos2(0.0, 0.0), pos2(20.0, 20.0)));
            clipped.rect_filled(Rect::from_min_max(pos2(16.0, 16.0), pos2(30.0, 30.0)), 0.0, Color32::BLUE);
            let whole = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
            painter.image(picture.id(), Rect::from_min_max(pos2(32.0, 0.0), pos2(64.0, 16.0)), whole, Color32::WHITE);
        });
        assert_eq!(pixel(&pixels, 64, 8, 8), [109, 146, 155, 255]);
        assert_eq!(pixel(&pixels, 64, 2, 8), [0; 4]);
        assert_eq!(pixel(&pixels, 64, 18, 18), [0, 0, 255, 255]);
        assert_eq!(pixel(&pixels, 64, 24, 24), [0; 4], "clipped");
        assert_eq!(pixel(&pixels, 64, 34, 8), [255, 0, 0, 255]);
        assert_eq!(pixel(&pixels, 64, 62, 8), [0, 255, 0, 255]);
    }

    #[test]
    fn text_appears_and_so_do_letters_that_come_later() {
        let gpu = Gpu::new(Adapter::Software).unwrap();
        let mut painter = Painter::new(&gpu).unwrap();
        let ctx = egui::Context::default();
        let ink = |pixels: &[u8]| pixels.chunks(4).filter(|p| p[3] > 200).count();
        let mut write = |text: &str| {
            let pixels = draw(&gpu, &mut painter, &ctx, [200, 40], |ctx| {
                ctx.debug_painter().text(pos2(4.0, 4.0), egui::Align2::LEFT_TOP, text, egui::FontId::proportional(20.0), Color32::WHITE);
            });
            ink(&pixels)
        };
        assert_eq!(write(""), 0);
        let (first, second) = (write("OpenVRX"), write("dashboard"));
        // Letters that weren't in egui's font texture before are uploaded as
        // a part of it.
        assert!(first > 100 && second > 100, "{first} {second}");
    }
}
