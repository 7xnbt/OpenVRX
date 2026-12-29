//! Render models of controllers, trackers and base stations, and pictures
//! from files.

use glam::{Quat, Vec3};
use openvrx_assets::model::RenderModel;
use openvrx_assets::Rgba;
use windows::core::Result;
use windows::Win32::Graphics::Direct3D11::{
    ID3D11ShaderResourceView, D3D11_BIND_SHADER_RESOURCE, D3D11_SUBRESOURCE_DATA, D3D11_TEXTURE2D_DESC, D3D11_USAGE_IMMUTABLE,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_R8G8B8A8_UNORM_SRGB, DXGI_SAMPLE_DESC};

use super::shaders::Program;
use super::tools::{missing, plain_view, slice_view, Depth, Edges, Mesh, Mix, Tools};
use crate::gpu::Gpu;
use crate::renderer::picture::{ModelInstance, ModelLook, Sampled};

/// Corner of a render model.
#[repr(C)]
#[derive(Clone, Copy)]
struct Vertex {
    position: [f32; 3],
    normal: [f32; 3],
    uv: [f32; 2],
    color: [f32; 3],
}

/// `cbuffer Model` of `models.hlsl`.
#[repr(C)]
#[derive(Clone, Copy)]
struct Constants {
    room_from_model: [f32; 16],
    diffuse: [f32; 4],
    shine: [f32; 4],
    light_direction: [f32; 4],
    light_color: [f32; 4],
    from_above: [f32; 4],
    from_below: [f32; 4],
    eye: [f32; 4],
}

struct Part {
    mesh: Mesh,
    diffuse: [f32; 4],
    /// Strength and sharpness.
    shine: [f32; 2],
    skin: Option<ID3D11ShaderResourceView>,
    vertex_colors: bool,
}

/// A render model on the graphics card.
pub struct GpuModel {
    parts: Vec<Part>,
}

/// The light a model is seen in.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Light {
    /// Towards the sun, in the tracking space.
    pub direction: Vec3,
    /// Its light.
    pub color: [f32; 3],
    /// Light of the sky.
    pub above: [f32; 3],
    /// Light of the ground.
    pub below: [f32; 3],
}

fn to_linear(c: f32) -> f32 {
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

fn to_gamma(c: f32) -> u8 {
    let c = if c <= 0.003_130_8 { c * 12.92 } else { 1.055 * c.powf(1.0 / 2.4) - 0.055 };
    (c * 255.0 + 0.5) as u8
}

fn table() -> [f32; 256] {
    std::array::from_fn(|c| to_linear(c as f32 / 255.0))
}

/// Half the size, averaged in linear light.
fn halved(image: &Rgba, linear: &[f32; 256]) -> Rgba {
    let (width, height) = ((image.width / 2).max(1), (image.height / 2).max(1));
    let texel = |x: u32, y: u32| {
        let at = (y.min(image.height - 1) as usize * image.width as usize + x.min(image.width - 1) as usize) * 4;
        [image.pixels[at], image.pixels[at + 1], image.pixels[at + 2], image.pixels[at + 3]]
    };
    let mut pixels = Vec::with_capacity(width as usize * height as usize * 4);
    for y in 0..height {
        for x in 0..width {
            let four = [(0, 0), (1, 0), (0, 1), (1, 1)].map(|(dx, dy)| texel(x * 2 + dx, y * 2 + dy));
            for c in 0..3 {
                pixels.push(to_gamma(four.iter().map(|t| linear[t[c] as usize]).sum::<f32>() / 4.0));
            }
            pixels.push((four.iter().map(|t| u32::from(t[3])).sum::<u32>() / 4) as u8);
        }
    }
    Rgba { width, height, pixels }
}

/// Upload a picture with gamma-encoded bytes and all its smaller versions.
/// May be called from any thread.
fn upload(gpu: &Gpu, image: &Rgba) -> Result<(windows::Win32::Graphics::Direct3D11::ID3D11Texture2D, u32)> {
    if image.width == 0 || image.height == 0 || image.pixels.len() != image.width as usize * image.height as usize * 4 {
        return Err(missing());
    }
    let linear = table();
    let mut smaller: Vec<Rgba> = Vec::new();
    loop {
        let last = smaller.last().unwrap_or(image);
        if last.width == 1 && last.height == 1 {
            break;
        }
        let next = halved(last, &linear);
        smaller.push(next);
    }
    let levels: Vec<D3D11_SUBRESOURCE_DATA> = std::iter::once(image)
        .chain(&smaller)
        .map(|i| D3D11_SUBRESOURCE_DATA { pSysMem: i.pixels.as_ptr().cast(), SysMemPitch: i.width * 4, SysMemSlicePitch: 0 })
        .collect();
    let desc = D3D11_TEXTURE2D_DESC {
        Width: image.width,
        Height: image.height,
        MipLevels: levels.len() as u32,
        ArraySize: 1,
        Format: DXGI_FORMAT_R8G8B8A8_UNORM_SRGB,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Usage: D3D11_USAGE_IMMUTABLE,
        BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
        CPUAccessFlags: 0,
        MiscFlags: 0,
    };
    let mut texture = None;
    // SAFETY: every level points to as many bytes as its size needs (checked
    // for the first, made so for the others); the result is checked.
    unsafe { gpu.device.CreateTexture2D(&desc, Some(levels.as_ptr()), Some(&mut texture))? };
    Ok((texture.ok_or_else(missing)?, levels.len() as u32))
}

/// A picture from a file as an image to draw.  May be called from any
/// thread.
pub fn picture(gpu: &Gpu, image: &Rgba) -> Result<Sampled> {
    let (texture, mips) = upload(gpu, image)?;
    let view = slice_view(gpu, &texture, DXGI_FORMAT_R8G8B8A8_UNORM_SRGB, 0, mips)?;
    Ok(Sampled { view, size: [image.width, image.height], mips, encoded: false })
}

impl GpuModel {
    /// Upload a model.  May be called from any thread.
    pub fn new(gpu: &Gpu, model: &RenderModel) -> Result<Self> {
        let mut skins = Vec::with_capacity(model.textures.len());
        for texture in &model.textures {
            let (texture, _) = upload(gpu, &texture.image)?;
            skins.push(plain_view(gpu, &texture, DXGI_FORMAT_R8G8B8A8_UNORM_SRGB)?);
        }
        let mut parts = Vec::with_capacity(model.meshes.len());
        for mesh in &model.meshes {
            let of = |values: &Vec<[f32; 3]>, i: usize, otherwise: [f32; 3]| values.get(i).copied().unwrap_or(otherwise);
            let vertices: Vec<Vertex> = (0..mesh.positions.len())
                .map(|i| Vertex {
                    position: mesh.positions[i],
                    normal: of(&mesh.normals, i, [0.0, 1.0, 0.0]),
                    uv: mesh.uvs.get(i).copied().unwrap_or_default(),
                    color: of(&mesh.colors, i, [1.0; 3]),
                })
                .collect();
            if mesh.indices.iter().any(|i| *i as usize >= vertices.len()) {
                tracing::warn!("a part of a render model refers to corners it doesn't have; it is left out");
                continue;
            }
            let Some(on_gpu) = Mesh::new(gpu, &vertices, Some(&mesh.indices))? else { continue };
            let material = model.materials.get(mesh.material).cloned().unwrap_or_default();
            let color = material.diffuse.map(|c| to_linear(c.clamp(0.0, 1.0)));
            parts.push(Part {
                mesh: on_gpu,
                diffuse: [color[0], color[1], color[2], material.opacity.clamp(0.0, 1.0)],
                shine: [material.specular.clamp(0.0, 1.0), material.shininess.clamp(1.0, 256.0)],
                skin: material.texture.and_then(|t| skins.get(t)).cloned(),
                vertex_colors: !mesh.colors.is_empty(),
            });
        }
        // What can be seen through comes last.
        parts.sort_by_key(|p| p.diffuse[3] < 0.999);
        Ok(Self { parts })
    }

    /// True when there is nothing to see.
    pub fn is_empty(&self) -> bool {
        self.parts.is_empty()
    }
}

impl Light {
    /// Daylight in a room turned like this.  It comes from high up, a little
    /// to the left of straight ahead, and is the same whatever is around.
    pub fn turned(room: Quat) -> Light {
        const ELEVATION: f32 = 0.98;
        const AZIMUTH: f32 = -0.2;
        let sun = Vec3::new(AZIMUTH.sin() * ELEVATION.cos(), ELEVATION.sin(), -AZIMUTH.cos() * ELEVATION.cos());
        Light { direction: room * sun, color: [1.64, 1.54, 1.40], above: [0.85, 0.875, 0.9], below: [0.2025, 0.1935, 0.18] }
    }

    /// The same light multiplied with a colour, which colours what it
    /// lights, textures too, like a tint.
    pub fn tinted(&self, tint: [f32; 3]) -> Light {
        let times = |c: [f32; 3]| [c[0] * tint[0], c[1] * tint[1], c[2] * tint[2]];
        Light { direction: self.direction, color: times(self.color), above: times(self.above), below: times(self.below) }
    }
}

/// Draw devices for an eye at `eye`, `opacity` times as opaque as their
/// drivers made them, and with their other changes.
pub fn draw(tools: &Tools, eye: Vec3, light: &Light, look: &ModelLook, instances: &[ModelInstance]) -> Result<()> {
    let four = |c: [f32; 3]| [c[0], c[1], c[2], 0.0];
    let flag = |set: bool| f32::from(u8::from(set));
    let around = openvrx_config::light_around(look.reflections);
    tools.beyond(Edges::Repeat);
    for instance in instances {
        for part in &instance.model.parts {
            tools.constants(&Constants {
                room_from_model: instance.placement.matrix().to_cols_array(),
                diffuse: [part.diffuse[0], part.diffuse[1], part.diffuse[2], part.diffuse[3] * look.opacity],
                shine: [part.shine[0], part.shine[1], flag(part.skin.is_some()), flag(part.vertex_colors)],
                light_direction: light.direction.extend(0.0).to_array(),
                // Many models, the Vive's controllers among them, have no
                // shiny parts at all: what they reflect is this light.
                light_color: four(light.color.map(|c| c * look.reflections)),
                from_above: four(light.above.map(|c| c * around)),
                from_below: four(light.below.map(|c| c * around)),
                eye: eye.extend(1.0).to_array(),
            })?;
            tools.programs(Program::ModelVs, Program::ModelPs, Mix::Over, Depth::Solid);
            if let Some(skin) = &part.skin {
                tools.image(skin);
            }
            tools.mesh(&part.mesh);
        }
    }
    tools.beyond(Edges::Same);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn smaller_pictures_keep_their_brightness() {
        // Black and white in turns: half the light, not half the number.
        let pixels = (0..16u32).flat_map(|i| if (i + i / 4) % 2 == 0 { [0, 0, 0, 255] } else { [255, 255, 255, 255] }).collect();
        let half = halved(&Rgba { width: 4, height: 4, pixels }, &table());
        assert_eq!((half.width, half.height), (2, 2));
        assert!(half.pixels.chunks(4).all(|p| p == [188, 188, 188, 255]), "{:?}", half.pixels);
        // A single row stays one.
        let row = halved(&Rgba { width: 2, height: 1, pixels: vec![10, 20, 30, 40, 10, 20, 30, 40] }, &table());
        assert_eq!((row.width, row.height, row.pixels), (1, 1, vec![10, 20, 30, 40]));
    }
}
