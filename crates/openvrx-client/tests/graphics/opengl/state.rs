//! The library's device with an eye on the program's OpenGL state: whatever a
//! call changes, or an error it leaves behind, fails the test.

use std::os::windows::io::OwnedHandle;
use std::sync::Arc;

use openvrx_client::graphics::opengl::OpenGl;
use openvrx_client::graphics::{GraphicsDevice, Source, SourceInfo, SwapchainImages};
use openvrx_client::ClientError;
use openvrx_core::display::PixelRect;
use openvrx_ipc::session::SwapchainRequest;

use super::context::{self, Gl};

/// `GL_SCISSOR_TEST`.
pub const SCISSOR_TEST: u32 = 0x0C11;
/// `GL_MAJOR_VERSION`.
const MAJOR_VERSION: u32 = 0x821B;
/// `GL_MAX_VIEWPORTS`, from version 4.1 on.
const MAX_VIEWPORTS: u32 = 0x825B;
/// `GL_ACTIVE_TEXTURE`.
const ACTIVE_TEXTURE: u32 = 0x84E0;
/// `GL_TEXTURE0`.
pub const FIRST_UNIT: u32 = 0x84C0;

/// Numbers without the `GL_` in front, from Khronos' registry.
const VALUES: [(&str, u32); 29] = [
    ("CURRENT_PROGRAM", 0x8B8D),
    ("VERTEX_ARRAY_BINDING", 0x85B5),
    ("ARRAY_BUFFER_BINDING", 0x8894),
    ("UNIFORM_BUFFER_BINDING", 0x8A28),
    ("PIXEL_PACK_BUFFER_BINDING", 0x88ED),
    ("PIXEL_UNPACK_BUFFER_BINDING", 0x88EF),
    ("DRAW_FRAMEBUFFER_BINDING", 0x8CA6),
    ("READ_FRAMEBUFFER_BINDING", 0x8CAA),
    ("RENDERBUFFER_BINDING", 0x8CA7),
    ("VIEWPORT", 0x0BA2),
    ("SCISSOR_BOX", 0x0C10),
    ("DRAW_BUFFER", 0x0C01),
    ("READ_BUFFER", 0x0C02),
    ("COLOR_WRITEMASK", 0x0C23),
    ("DEPTH_WRITEMASK", 0x0B72),
    ("COLOR_CLEAR_VALUE", 0x0C22),
    ("DEPTH_CLEAR_VALUE", 0x0B73),
    ("DEPTH_FUNC", 0x0B74),
    ("BLEND_SRC_RGB", 0x80C9),
    ("BLEND_DST_RGB", 0x80C8),
    ("BLEND_SRC_ALPHA", 0x80CB),
    ("BLEND_DST_ALPHA", 0x80CA),
    ("BLEND_EQUATION_RGB", 0x8009),
    ("CULL_FACE_MODE", 0x0B45),
    ("FRONT_FACE", 0x0B46),
    ("UNPACK_ALIGNMENT", 0x0CF5),
    ("PACK_ALIGNMENT", 0x0D05),
    ("UNPACK_ROW_LENGTH", 0x0CF2),
    ("ACTIVE_TEXTURE", ACTIVE_TEXTURE),
];

const SWITCHES: [(&str, u32); 14] = [
    ("BLEND", 0x0BE2),
    ("CULL_FACE", 0x0B44),
    ("DEPTH_TEST", 0x0B71),
    ("STENCIL_TEST", 0x0B90),
    ("SCISSOR_TEST", SCISSOR_TEST),
    ("FRAMEBUFFER_SRGB", 0x8DB9),
    ("RASTERIZER_DISCARD", 0x8C89),
    ("MULTISAMPLE", 0x809D),
    ("SAMPLE_ALPHA_TO_COVERAGE", 0x809E),
    ("DITHER", 0x0BD0),
    ("COLOR_LOGIC_OP", 0x0BF2),
    ("POLYGON_OFFSET_FILL", 0x8037),
    ("DEBUG_OUTPUT", context::DEBUG_OUTPUT),
    ("DEBUG_OUTPUT_SYNCHRONOUS", context::DEBUG_OUTPUT_SYNCHRONOUS),
];

/// Of every texture unit.
const TEXTURES: [(&str, u32); 7] = [
    ("TEXTURE_BINDING_2D", 0x8069),
    ("TEXTURE_BINDING_2D_ARRAY", 0x8C1D),
    ("TEXTURE_BINDING_2D_MULTISAMPLE", 0x9104),
    ("TEXTURE_BINDING_2D_MULTISAMPLE_ARRAY", 0x9105),
    ("TEXTURE_BINDING_RECTANGLE", 0x84F6),
    ("TEXTURE_BINDING_3D", 0x806A),
    ("TEXTURE_BINDING_CUBE_MAP", 0x8514),
];
/// How many units to look at.
const UNITS: u32 = 4;

/// What a program may rely on.
#[derive(PartialEq)]
struct State {
    values: Vec<(String, [i32; 4])>,
    context: usize,
}

impl State {
    fn of(gl: &Gl) -> Self {
        let context = context::current();
        if context == 0 {
            return Self { values: Vec::new(), context };
        }
        let integers = |name| {
            let mut values = [0; 4];
            unsafe { (gl.get_integers)(name, values.as_mut_ptr()) };
            values
        };
        let mut values: Vec<_> = VALUES.iter().map(|(name, number)| (name.to_string(), integers(*number))).collect();
        let on = |on: u8| [i32::from(on), 0, 0, 0];
        unsafe {
            values.extend(SWITCHES.iter().map(|(name, number)| (name.to_string(), on((gl.is_enabled)(*number)))));
            if integers(MAJOR_VERSION)[0] >= 4 {
                let count = integers(MAX_VIEWPORTS)[0] as u32;
                values.extend((0..count).map(|i| (format!("SCISSOR_TEST {i}"), on((gl.is_enabled_indexed)(SCISSOR_TEST, i)))));
            }
            let active = integers(ACTIVE_TEXTURE)[0] as u32;
            for unit in 0..UNITS {
                (gl.active_texture)(FIRST_UNIT + unit);
                values.extend(TEXTURES.iter().map(|(name, number)| (format!("{name} of unit {unit}"), integers(*number))));
            }
            (gl.active_texture)(active);
        }
        Self { values, context }
    }

    fn assert_unchanged(&self, before: &Self, what: &str) {
        assert_eq!(self.context, before.context, "{what} leaves another context current");
        for ((name, after), (_, before)) in self.values.iter().zip(&before.values) {
            assert_eq!(after, before, "{what} changes GL_{name}");
        }
    }
}

/// See the module.
pub struct Watched {
    pub library: OpenGl,
    gl: Arc<Gl>,
}

impl Watched {
    pub fn new(library: OpenGl, gl: &Arc<Gl>) -> Self {
        Self { library, gl: Arc::clone(gl) }
    }

    /// Do something that may not change the program's state.
    pub fn unchanged<T>(&self, what: &str, call: impl FnOnce() -> T) -> T {
        let before = State::of(&self.gl);
        let result = call();
        let after = State::of(&self.gl);
        after.assert_unchanged(&before, what);
        if after.context != 0 {
            assert_eq!(unsafe { (self.gl.get_error)() }, 0, "{what} leaves an error behind");
        }
        result
    }
}

impl GraphicsDevice for Watched {
    fn adapter_luid(&self) -> Option<u64> {
        self.library.adapter_luid()
    }

    fn import_fence(&self, fence: OwnedHandle) -> Result<(), ClientError> {
        self.unchanged("opening the fence", || self.library.import_fence(fence))
    }

    fn signal(&self, value: u64) -> Result<(), ClientError> {
        self.unchanged("signalling the fence", || self.library.signal(value))
    }

    fn native_format(&self, format: u32) -> Option<i64> {
        self.library.native_format(format)
    }

    fn is_bottom_up(&self) -> bool {
        self.library.is_bottom_up()
    }

    fn adapt_request(&self, request: SwapchainRequest) -> SwapchainRequest {
        self.library.adapt_request(request)
    }

    fn import_images(&self, images: Vec<OwnedHandle>, request: &SwapchainRequest) -> Result<Box<dyn SwapchainImages>, ClientError> {
        self.unchanged("opening images", || self.library.import_images(images, request))
    }

    unsafe fn describe(&self, source: &Source) -> Result<SourceInfo, ClientError> {
        self.unchanged("describing a texture", || self.library.describe(source))
    }

    unsafe fn copy(&self, source: &Source, region: PixelRect, target: u64, slice: u32) -> Result<(), ClientError> {
        self.unchanged("copying", || self.library.copy(source, region, target, slice))
    }
}
