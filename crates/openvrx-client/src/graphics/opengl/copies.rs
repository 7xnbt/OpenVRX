//! Copies of the program's textures.
//!
//! They go from framebuffer to framebuffer.  `glCopyImageSubData` would need
//! less, but it refuses textures without mip levels whose filter asks for
//! some, which games have, and it can't average samples or change a format.

use std::ffi::c_void;

use super::context::{Capability, Gl};
use super::formats::from_opengl;
use super::{refuse, RENDER_BUFFER, TEXTURE_2D, TEXTURE_2D_ARRAY};
use crate::graphics::copying::{self, Area, Texture};
use crate::ClientError;

/// `GL_TEXTURE_RECTANGLE`.
const RECTANGLE: u32 = 0x84F5;
/// `GL_TEXTURE_2D_MULTISAMPLE`.
const MULTISAMPLE: u32 = 0x9100;
/// `GL_TEXTURE_2D_MULTISAMPLE_ARRAY`.
const MULTISAMPLE_ARRAY: u32 = 0x9102;
/// `GL_TEXTURE_TARGET`.
const TARGET: u32 = 0x1006;
/// `GL_TEXTURE_WIDTH`, `_HEIGHT`, `_DEPTH`, `_SAMPLES`, `_INTERNAL_FORMAT`.
const OF_A_TEXTURE: [u32; 5] = [0x1000, 0x1001, 0x8071, 0x9106, 0x1003];
/// `GL_RENDERBUFFER`.
const RENDERBUFFER: u32 = 0x8D41;
/// `GL_RENDERBUFFER_WIDTH`, `_HEIGHT`, `_SAMPLES`, `_INTERNAL_FORMAT`.
const OF_A_RENDER_BUFFER: [u32; 4] = [0x8D42, 0x8D43, 0x8CAB, 0x8D44];
/// `GL_COLOR_ATTACHMENT0`, and the bit that stands for colour in a copy.
const COLOUR: (u32, u32) = (0x8CE0, 0x4000);
/// `GL_DEPTH_ATTACHMENT`, and the bit that stands for depth in a copy.
const DEPTH: (u32, u32) = (0x8D00, 0x0100);
/// `GL_NONE`.
const NONE: u32 = 0;
/// `GL_NEAREST`.
const NEAREST: u32 = 0x2600;

/// How a picture gets into a framebuffer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Flat,
    Array,
    RenderBuffer,
}

/// Something with pixels.
#[derive(Debug, Clone, Copy)]
pub(super) struct Picture {
    name: u32,
    kind: Kind,
    /// What it is, with the `DXGI_FORMAT` that takes its numbers.
    pub shape: Texture,
}

impl Picture {
    /// Look at a texture or renderbuffer of the program, as
    /// [`super::texture`] and [`super::render_buffer`] pass it.
    pub(super) fn of_program(gl: &Gl<'_>, texture: *mut c_void) -> Result<Self, ClientError> {
        let name = texture as usize as u32;
        if name == 0 {
            return Err(refuse("the program passed no texture"));
        }
        let (kind, [width, height, slices, samples, internal]) =
            if texture as usize & RENDER_BUFFER != 0 { Self::of_render_buffer(gl, name) } else { Self::of_texture(gl, name) }?;
        let format = from_opengl(internal).ok_or_else(|| refuse(format_args!("textures of the internal format {internal:#x} can't be shown")))?;
        Ok(Self { name, kind, shape: Texture { width, height, slices, samples: samples.max(1), format } })
    }

    fn of_render_buffer(gl: &Gl<'_>, name: u32) -> Result<(Kind, [u32; 5]), ClientError> {
        let [width, height, samples, internal] = OF_A_RENDER_BUFFER.map(|parameter| {
            let mut value = 0;
            // SAFETY: there is a place for the one number.
            unsafe { (gl.render_buffer_parameter)(name, parameter, &mut value) };
            value as u32
        });
        gl.check("what the program passed is not a renderbuffer")?;
        Ok((Kind::RenderBuffer, [width, height, 1, samples, internal]))
    }

    fn of_texture(gl: &Gl<'_>, name: u32) -> Result<(Kind, [u32; 5]), ClientError> {
        let mut target = 0;
        // SAFETY: there is a place for the one number, here and below.
        unsafe { (gl.texture_parameter)(name, TARGET, &mut target) };
        gl.check("what the program passed is not a texture")?;
        let kind = match target as u32 {
            TEXTURE_2D | RECTANGLE | MULTISAMPLE => Kind::Flat,
            TEXTURE_2D_ARRAY | MULTISAMPLE_ARRAY => Kind::Array,
            other => return Err(refuse(format_args!("a texture of the kind {other:#x} can't be shown; it has to be a two-dimensional one"))),
        };
        let values = OF_A_TEXTURE.map(|parameter| {
            let mut value = 0;
            unsafe { (gl.level_parameter)(name, 0, parameter, &mut value) };
            value as u32
        });
        gl.check("the driver doesn't say what the program's texture is")?;
        Ok((kind, values))
    }

    /// An image of a swapchain.
    pub(super) fn of_swapchain(texture: u32, shape: Texture) -> Self {
        Self { name: texture, kind: if shape.slices > 1 { Kind::Array } else { Kind::Flat }, shape }
    }

    /// Put one slice of it into a framebuffer.
    fn attach(&self, gl: &Gl<'_>, framebuffer: u32, attachment: u32, slice: u32) {
        // SAFETY: plain calls; OpenGL checks the names.
        unsafe {
            match self.kind {
                Kind::Flat => (gl.framebuffer_texture)(framebuffer, attachment, self.name, 0),
                Kind::Array => (gl.framebuffer_layer)(framebuffer, attachment, self.name, 0, slice as i32),
                Kind::RenderBuffer => (gl.framebuffer_render_buffer)(framebuffer, attachment, RENDERBUFFER, self.name),
            }
        }
    }
}

/// Two framebuffers, for as long as a copy takes.  Kept ones would keep the
/// program's textures alive.
struct Framebuffers<'g, 'a> {
    gl: &'g Gl<'a>,
    from: u32,
    to: u32,
}

impl<'g, 'a> Framebuffers<'g, 'a> {
    fn new(gl: &'g Gl<'a>) -> Self {
        let mut names = [0; 2];
        // SAFETY: there is a place for both names.
        unsafe { (gl.create_framebuffers)(2, names.as_mut_ptr()) };
        Self { gl, from: names[0], to: names[1] }
    }
}

impl Drop for Framebuffers<'_, '_> {
    fn drop(&mut self) {
        // SAFETY: there are two names.
        unsafe { (self.gl.delete_framebuffers)(2, [self.from, self.to].as_ptr()) };
    }
}

/// Copy `area` of a slice of `from` to the first corner of a slice of `to`.
/// [`copying::check`] has to agree.
pub(super) fn copy(gl: &Gl<'_>, from: &Picture, from_slice: u32, area: &Area, to: &Picture, to_slice: u32) -> Result<(), ClientError> {
    let depth = copying::is_depth(from.shape.format);
    let (attachment, bit) = if depth { DEPTH } else { COLOUR };
    let gamma = |picture: &Picture| picture.shape.format == openvrx_ipc::formats::RGBA8_SRGB;
    // A copy takes the numbers as they are.  Only an average has to be one
    // of light, when the format says that the numbers are gamma-encoded.
    let convert = from.shape.samples > 1 && gamma(from) && gamma(to);
    let _scissor = gl.switch(Capability::Scissor, false);
    let _discard = gl.switch(Capability::Discard, false);
    let _srgb = gl.switch(Capability::Srgb, convert);
    let framebuffers = Framebuffers::new(gl);
    from.attach(gl, framebuffers.from, attachment, from_slice);
    to.attach(gl, framebuffers.to, attachment, to_slice);
    let [left, top, right, bottom] = [area.left, area.top, area.right, area.bottom].map(|edge| edge as i32);
    // SAFETY: plain calls; the area lies within both pictures.
    unsafe {
        if depth {
            // Old versions take a framebuffer without colour only this way.
            (gl.framebuffer_read_buffer)(framebuffers.from, NONE);
            (gl.framebuffer_draw_buffer)(framebuffers.to, NONE);
        }
        (gl.blit)(framebuffers.from, framebuffers.to, left, top, right, bottom, 0, 0, right - left, bottom - top, bit, NEAREST);
    }
    gl.check("cannot copy the program's texture")
}
