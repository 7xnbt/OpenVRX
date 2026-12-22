//! What the renderer keeps on the GPU: shader programs, meshes, textures
//! and models.
//!
//! The functions here are `unsafe` because OpenGL is: they must be called
//! while the context everything was created in is current, and with objects
//! that haven't been deleted yet.

use std::collections::HashMap;

use eframe::glow::{self, HasContext};
use openvrx_assets::{RenderModel, Rgba};

use super::{env, shaders};

pub const ATTR_POS: u32 = 0;
pub const ATTR_NORMAL: u32 = 1;
pub const ATTR_UV: u32 = 2;
pub const ATTR_COLOR: u32 = 3;

/// A linked shader program and where its uniforms are.
pub struct Program {
    pub program: glow::Program,
    uniforms: HashMap<&'static str, glow::UniformLocation>,
}

impl Program {
    /// Where a uniform is; `None` when the compiler left it out.
    pub fn u(&self, name: &'static str) -> Option<&glow::UniformLocation> {
        self.uniforms.get(name)
    }

    /// Compile and link a program.
    ///
    /// # Safety
    /// See the module.
    pub unsafe fn new(gl: &glow::Context, vs: &str, fs: &str, attribs: &[(u32, &str)], uniforms: &[&'static str]) -> Result<Program, String> {
        let header = "#version 140\n";
        let program = gl.create_program()?;
        let mut shaders = Vec::new();
        for (kind, body) in [(glow::VERTEX_SHADER, vs.to_owned()), (glow::FRAGMENT_SHADER, format!("{}{}", shaders::COMMON_FS, fs))] {
            let shader = gl.create_shader(kind)?;
            gl.shader_source(shader, &format!("{header}{body}"));
            gl.compile_shader(shader);
            if !gl.get_shader_compile_status(shader) {
                let log = gl.get_shader_info_log(shader);
                gl.delete_shader(shader);
                gl.delete_program(program);
                return Err(format!("shader did not compile: {log}"));
            }
            gl.attach_shader(program, shader);
            shaders.push(shader);
        }
        for (index, name) in attribs {
            gl.bind_attrib_location(program, *index, name);
        }
        gl.link_program(program);
        for s in shaders {
            gl.detach_shader(program, s);
            gl.delete_shader(s);
        }
        if !gl.get_program_link_status(program) {
            let log = gl.get_program_info_log(program);
            gl.delete_program(program);
            return Err(format!("shader program did not link: {log}"));
        }
        let uniforms = uniforms.iter().filter_map(|name| Some((*name, gl.get_uniform_location(program, name)?))).collect();
        Ok(Program { program, uniforms })
    }
}

/// A mesh with the model shader's vertices.
pub struct GpuMesh {
    pub vao: glow::VertexArray,
    vbo: glow::Buffer,
    ebo: glow::Buffer,
    pub count: i32,
    pub material: usize,
    pub colored: bool,
}

impl GpuMesh {
    /// Upload a mesh of [`env::MODEL_STRIDE`] floats per vertex.
    ///
    /// # Safety
    /// See the module.
    pub unsafe fn new(gl: &glow::Context, vertices: &[f32], indices: &[u32], material: usize, colored: bool) -> Result<GpuMesh, String> {
        let vao = gl.create_vertex_array()?;
        let vbo = gl.create_buffer()?;
        let ebo = gl.create_buffer()?;
        gl.bind_vertex_array(Some(vao));
        gl.bind_buffer(glow::ARRAY_BUFFER, Some(vbo));
        gl.buffer_data_u8_slice(glow::ARRAY_BUFFER, as_bytes(vertices), glow::STATIC_DRAW);
        gl.bind_buffer(glow::ELEMENT_ARRAY_BUFFER, Some(ebo));
        gl.buffer_data_u8_slice(glow::ELEMENT_ARRAY_BUFFER, as_bytes(indices), glow::STATIC_DRAW);
        let stride = (env::MODEL_STRIDE * 4) as i32;
        for (attr, size, offset) in [(ATTR_POS, 3, 0), (ATTR_NORMAL, 3, 12), (ATTR_UV, 2, 24), (ATTR_COLOR, 3, 32)] {
            gl.enable_vertex_attrib_array(attr);
            gl.vertex_attrib_pointer_f32(attr, size, glow::FLOAT, false, stride, offset);
        }
        gl.bind_vertex_array(None);
        Ok(GpuMesh { vao, vbo, ebo, count: indices.len() as i32, material, colored })
    }

    /// # Safety
    /// See the module.
    pub unsafe fn free(&self, gl: &glow::Context) {
        gl.delete_vertex_array(self.vao);
        gl.delete_buffer(self.vbo);
        gl.delete_buffer(self.ebo);
    }
}

/// A render model of a device.
pub struct GpuModel {
    pub meshes: Vec<GpuMesh>,
    pub materials: Vec<openvrx_assets::Material>,
    pub textures: Vec<glow::Texture>,
    pub triangles: usize,
}

impl GpuModel {
    /// # Safety
    /// See the module.
    pub unsafe fn new(gl: &glow::Context, model: &RenderModel) -> Result<GpuModel, String> {
        let mut meshes = Vec::new();
        let mut triangles = 0;
        for m in &model.meshes {
            let colored = !m.colors.is_empty();
            let mut v = Vec::with_capacity(m.positions.len() * env::MODEL_STRIDE);
            for (i, p) in m.positions.iter().enumerate() {
                let n = m.normals.get(i).copied().unwrap_or([0.0, 1.0, 0.0]);
                let uv = m.uvs.get(i).copied().unwrap_or([0.0, 0.0]);
                let c = m.colors.get(i).copied().unwrap_or([1.0, 1.0, 1.0]);
                v.extend_from_slice(&[p[0], p[1], p[2], n[0], n[1], n[2], uv[0], uv[1], c[0], c[1], c[2]]);
            }
            triangles += m.indices.len() / 3;
            meshes.push(GpuMesh::new(gl, &v, &m.indices, m.material, colored)?);
        }
        let mut textures = Vec::new();
        for t in &model.textures {
            textures.push(texture(gl, &t.image, glow::REPEAT)?);
        }
        let materials = model
            .materials
            .iter()
            .map(|m| {
                let mut m = m.clone();
                // MTL colors are authored in sRGB.
                m.diffuse = m.diffuse.map(srgb_to_linear);
                m
            })
            .collect();
        Ok(GpuModel { meshes, materials, textures, triangles })
    }

    /// # Safety
    /// See the module.
    pub unsafe fn free(&self, gl: &glow::Context) {
        for mesh in &self.meshes {
            mesh.free(gl);
        }
        for texture in &self.textures {
            gl.delete_texture(*texture);
        }
    }
}

/// Upload a picture with smaller copies of itself for the distance.  It
/// repeats to the sides; `vertical` says what is above and below it.
///
/// # Safety
/// See the module.
pub unsafe fn texture(gl: &glow::Context, image: &Rgba, vertical: u32) -> Result<glow::Texture, String> {
    let texture = gl.create_texture()?;
    gl.bind_texture(glow::TEXTURE_2D, Some(texture));
    gl.pixel_store_i32(glow::UNPACK_ALIGNMENT, 1);
    let pixels = glow::PixelUnpackData::Slice(Some(&image.pixels));
    let (width, height) = (image.width as i32, image.height as i32);
    gl.tex_image_2d(glow::TEXTURE_2D, 0, glow::SRGB8_ALPHA8 as i32, width, height, 0, glow::RGBA, glow::UNSIGNED_BYTE, pixels);
    gl.generate_mipmap(glow::TEXTURE_2D);
    for (parameter, value) in [
        (glow::TEXTURE_MIN_FILTER, glow::LINEAR_MIPMAP_LINEAR),
        (glow::TEXTURE_MAG_FILTER, glow::LINEAR),
        (glow::TEXTURE_WRAP_S, glow::REPEAT),
        (glow::TEXTURE_WRAP_T, vertical),
    ] {
        gl.tex_parameter_i32(glow::TEXTURE_2D, parameter, value as i32);
    }
    gl.bind_texture(glow::TEXTURE_2D, None);
    Ok(texture)
}

/// Numbers as the bytes OpenGL reads.
pub fn as_bytes<T: Number>(v: &[T]) -> &[u8] {
    // SAFETY: the types of `Number` have no padding, and the bytes are read
    // only while `v` is borrowed.
    unsafe { std::slice::from_raw_parts(v.as_ptr().cast(), std::mem::size_of_val(v)) }
}

/// What vertex and index buffers are made of.
pub trait Number: Copy {}
impl Number for f32 {}
impl Number for u32 {}

fn srgb_to_linear(c: f32) -> f32 {
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}
