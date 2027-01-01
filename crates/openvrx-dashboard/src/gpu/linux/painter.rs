//! Draws what egui tessellated.

use std::collections::HashMap;
use std::sync::Arc;

use egui::epaint::{ImageData, ImageDelta, Primitive, Vertex};
use egui::{ClippedPrimitive, Color32, TextureId, TexturesDelta};
use openvrx_vulkan::ash::vk;
use openvrx_vulkan::ash::vk::ImageUsageFlags as Usage;
use openvrx_vulkan::{Blend, Buffer, Device, Error, Image, ImageRequest, Place, Program, Reach, Vertices, View, ViewRequest};

use super::{program, shaders, Canvas, Gpu, GpuError, PLAIN};

/// A texture egui manages.
struct Picture {
    size: [usize; 2],
    image: Arc<Image>,
    view: View,
    /// It has smaller levels, to be made anew when it changes.
    levels: bool,
}

/// Buffers for one kind of content.  Each canvas needs one until the card has
/// drawn it, and then the next canvas can have it.
struct Buffers {
    usage: vk::BufferUsageFlags,
    /// Bytes of the smallest one.
    least: usize,
    all: Vec<Arc<Buffer>>,
}

impl Buffers {
    fn new(usage: vk::BufferUsageFlags, least: usize) -> Self {
        Self { usage, least, all: Vec::new() }
    }

    /// A buffer with `parts` in it, one after the other.
    fn with<T: Copy>(&mut self, device: &Arc<Device>, parts: &[&[T]]) -> Result<Arc<Buffer>, GpuError> {
        for buffer in &mut self.all {
            // The card's work holds on to those it still needs.
            if Arc::get_mut(buffer).is_some_and(|free| free.fill(parts)) {
                return Ok(Arc::clone(buffer));
            }
        }
        let bytes = parts.iter().map(|part| std::mem::size_of_val(*part)).sum::<usize>().next_power_of_two().max(self.least);
        // Smaller ones that nobody uses won't do next time either.
        self.all.retain(|buffer| Arc::strong_count(buffer) > 1 || buffer.size() >= bytes);
        let mut buffer = Buffer::new(device, bytes, self.usage, Reach::ToCard)?;
        if !buffer.fill(parts) {
            return Err(Error::refused("a buffer is smaller than it was asked for").into());
        }
        let buffer = Arc::new(buffer);
        self.all.push(Arc::clone(&buffer));
        Ok(buffer)
    }
}

/// Draws egui's shapes into canvases, and keeps egui's textures.  One
/// painter serves every panel of an egui context.
pub struct Painter {
    program: Arc<Program>,
    vertices: Buffers,
    indices: Buffers,
    pictures: HashMap<TextureId, Picture>,
}

impl Painter {
    /// Make one.
    pub fn new(gpu: &Gpu) -> Result<Self, GpuError> {
        // In the order of the program, with the places of epaint's `Vertex`.
        let parts = [
            (vk::Format::R32G32_SFLOAT, std::mem::offset_of!(Vertex, pos) as u32),
            (vk::Format::R32G32_SFLOAT, std::mem::offset_of!(Vertex, uv) as u32),
            (vk::Format::R8G8B8A8_UNORM, std::mem::offset_of!(Vertex, color) as u32),
        ];
        let vertices = Vertices { stride: std::mem::size_of::<Vertex>() as u32, parts: &parts };
        Ok(Self {
            program: program(&gpu.context, [shaders::SHAPE_VERTEX, shaders::SHAPE_PIXEL], Blend::Over, Some(vertices), PLAIN)?,
            vertices: Buffers::new(vk::BufferUsageFlags::VERTEX_BUFFER, 1 << 18),
            indices: Buffers::new(vk::BufferUsageFlags::INDEX_BUFFER, 1 << 17),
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
        // SAFETY: a colour is four bytes without gaps: red, green, blue and alpha.
        let bytes = unsafe { std::slice::from_raw_parts(pixels.as_ptr().cast::<u8>(), std::mem::size_of_val(&*pixels)) };
        let place = Place { at: [x as u32, y as u32], ..Place::default() };
        gpu.context.upload(&picture.image, place, size.map(|side| side as u32), bytes, size[0] * 4);
        if picture.levels {
            gpu.context.make_mips(&picture.image);
        }
        Ok(())
    }

    fn picture(gpu: &Gpu, size: [usize; 2], levels: bool) -> Result<Picture, GpuError> {
        let mut request = ImageRequest::new(size.map(|side| side as u32), PLAIN, Usage::SAMPLED | Usage::TRANSFER_DST);
        if levels {
            request.mips = request.size[0].max(request.size[1]).max(1).ilog2() + 1;
            request.usage |= Usage::TRANSFER_SRC;
        }
        let image = Image::new(gpu.context.device(), &request)?;
        Ok(Picture { size, view: View::new(&image, &ViewRequest::plain(&image, PLAIN))?, image, levels })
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
        let ([width, height], context) = (canvas.size(), &gpu.context);
        context.target(Some(canvas.view()), None, [0.0, 0.0, width as f32, height as f32]);
        context.clear(canvas.view(), [0.0; 4]);
        if meshes.is_empty() {
            return gpu.flush();
        }
        // What the card has finished lets go of its buffers here.
        context.done();
        let vertices = self.vertices.with(context.device(), &meshes.iter().map(|(_, m)| m.vertices.as_slice()).collect::<Vec<_>>())?;
        let indices = self.indices.with(context.device(), &meshes.iter().map(|(_, m)| m.indices.as_slice()).collect::<Vec<_>>())?;
        context.constants(0, &[width as f32 / pixels_per_point, height as f32 / pixels_per_point, 0.0, 0.0]);
        context.use_program(&self.program);
        let (mut first_vertex, mut first_index) = (0, 0);
        for (clip, mesh) in meshes {
            let edge = |at: f32, most: u32| (at * pixels_per_point).round().clamp(0.0, most as f32) as u32;
            let clip = [edge(clip.min.x, width), edge(clip.min.y, height), edge(clip.max.x, width), edge(clip.max.y, height)];
            let last_index = first_index + mesh.indices.len() as u32;
            if let Some(picture) = self.pictures.get(&mesh.texture_id).filter(|_| clip[2] > clip[0] && clip[3] > clip[1]) {
                context.clip(Some(clip));
                context.image(0, Some(&picture.view));
                context.draw_part(&vertices, first_vertex, &indices, first_index..last_index);
            }
            first_vertex += mesh.vertices.len() as u32;
            first_index = last_index;
        }
        context.image(0, None);
        // The picture may never be shown, and work must not pile up then.
        gpu.flush()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gpu::Adapter;

    #[test]
    fn buffers_are_used_again_once_the_card_is_done_with_them() {
        let gpu = Gpu::new(Adapter::Software).unwrap();
        let mut buffers = Buffers::new(vk::BufferUsageFlags::VERTEX_BUFFER, 16);
        let mut take = |bytes: usize| buffers.with(gpu.context.device(), &[&vec![1u8; bytes][..]]).unwrap();
        let first = take(10);
        let place = |buffer: &Arc<Buffer>| Arc::as_ptr(buffer);
        let (first_place, second) = (place(&first), take(10));
        assert_ne!(place(&second), first_place, "somebody still needs the first one");
        drop(first);
        assert_eq!(place(&take(16)), first_place);
        assert_eq!(take(100).size(), 128);
        drop(second);
        take(1000);
        assert_eq!(buffers.all.len(), 1, "small ones that nobody uses are gone");
    }
}
