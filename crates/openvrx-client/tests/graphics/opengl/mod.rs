//! An OpenGL program.

mod context;
mod state;
mod switching;

use std::cell::Cell;
use std::sync::Arc;

use openvrx_client::graphics::opengl::{self, OpenGl, Sharing};
use openvrx_client::graphics::{GraphicsDevice, Source};
use openvrx_compositor::gpu::AdapterChoice;
use openvrx_core::display::PixelRect;
use openvrx_ipc::formats::{self, FORMATS};
use openvrx_ipc::session::SwapchainRequest;

use self::context::{Gl, GlContext, Kind};
use self::state::{Watched, FIRST_UNIT, SCISSOR_TEST};
use crate::checks::{self, Own, Program, Shape, Target};
use crate::pixels::{shade, Colour};
use crate::skipped;
use crate::stage::Stage;

// Numbers from Khronos' registry, without the `GL_` in front.
const TEXTURE_2D: u32 = 0x0DE1;
const TEXTURE_2D_ARRAY: u32 = 0x8C1A;
const TEXTURE_2D_MULTISAMPLE: u32 = 0x9100;
const TEXTURE_2D_MULTISAMPLE_ARRAY: u32 = 0x9102;
const TEXTURE_RECTANGLE: u32 = 0x84F5;
const TEXTURE_CUBE_MAP: u32 = 0x8513;
const TEXTURE_TARGET: u32 = 0x1006;
const TEXTURE_SAMPLES: u32 = 0x9106;
const RENDERBUFFER: u32 = 0x8D41;
const RENDERBUFFER_SAMPLES: u32 = 0x8CAB;
const FRAMEBUFFER: u32 = 0x8D40;
const READ_FRAMEBUFFER: u32 = 0x8CA8;
const DRAW_FRAMEBUFFER: u32 = 0x8CA9;
const FRAMEBUFFER_COMPLETE: u32 = 0x8CD5;
const COLOR_ATTACHMENT0: u32 = 0x8CE0;
const DEPTH_ATTACHMENT: u32 = 0x8D00;
const FRAMEBUFFER_SRGB: u32 = 0x8DB9;
const RASTERIZER_DISCARD: u32 = 0x8C89;
const PIXEL_UNPACK_BUFFER: u32 = 0x88EC;
const PIXEL_PACK_BUFFER: u32 = 0x88EB;
const COLOR: u32 = 0x1800;
const DEPTH: u32 = 0x1801;
const DEPTH_COMPONENT: u32 = 0x1902;
const RGBA: u32 = 0x1908;
const UNSIGNED_BYTE: u32 = 0x1401;
const FLOAT: u32 = 0x1406;
const INVALID_ENUM: u32 = 0x0500;

/// What the library needs of a driver for one way to share textures.
fn needed(sharing: Sharing) -> &'static [&'static str] {
    match sharing {
        Sharing::MemoryObjects => {
            &["GL_ARB_direct_state_access", "GL_EXT_memory_object", "GL_EXT_memory_object_win32", "GL_EXT_semaphore", "GL_EXT_semaphore_win32"]
        }
        Sharing::Interop => &["GL_ARB_direct_state_access", "WGL_NV_DX_interop2"],
    }
}

/// A picture of the program's own, in its own words.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Made {
    /// A texture or an array of them, multisampled or not.
    Texture,
    /// A `GL_TEXTURE_RECTANGLE`.
    Rectangle,
    RenderBuffer,
}

/// Where to draw.
#[derive(Debug, Clone, Copy)]
enum Place {
    Texture { name: u32, mip: i32 },
    Layer { name: u32, mip: i32, slice: i32 },
    RenderBuffer { name: u32 },
}

/// A picture of the program's own.
struct OwnPicture {
    gl: Arc<Gl>,
    name: u32,
    is_texture: bool,
}

impl Drop for OwnPicture {
    fn drop(&mut self) {
        unsafe {
            if self.is_texture {
                (self.gl.delete_textures)(1, &self.name);
            } else {
                (self.gl.delete_render_buffers)(1, &self.name);
            }
        }
    }
}

struct Game {
    // Goes before its context.
    graphics: Watched,
    context: GlContext,
    gl: Arc<Gl>,
    /// Leaves its state as inconvenient as it can.
    untidy: bool,
    drawn: Cell<u32>,
}

impl Game {
    /// A program with a context of its own.  `None` if the library can't
    /// work here, which has nothing to do with the library.
    fn new(stage: &Stage, kind: Kind, sharing: Sharing, untidy: bool) -> Option<Self> {
        let Some(context) = GlContext::new(kind) else {
            skipped(&format!("there is no OpenGL of the kind {kind:?} here"));
            return None;
        };
        let gl = Arc::clone(&context.gl);
        let missing: Vec<_> = needed(sharing).iter().filter(|name| !context.has(name)).collect();
        if !missing.is_empty() {
            skipped(&format!("the driver for OpenGL lacks {missing:?}"));
            return None;
        }
        let library = unsafe { OpenGl::with_sharing(context.window.device_context.0, context.context.0, sharing) }.expect("a usable context");
        assert_eq!(library.sharing(), sharing);
        if library.adapter_luid() != Some(stage.luid()) {
            skipped("OpenGL is on another graphics card than the compositor");
            return None;
        }
        let game = Self { graphics: Watched::new(library, &gl), context, gl, untidy, drawn: Cell::new(0) };
        if untidy {
            game.mess_up();
        }
        assert_eq!(game.complaints(), Vec::<String>::new());
        Some(game)
    }

    /// Bind things wherever the library could be tempted to bind its own, and
    /// set whatever could spoil a copy.  The viewports but the first have no
    /// scissor test.
    fn mess_up(&self) {
        let gl = &self.gl;
        unsafe {
            let (mut textures, mut framebuffers, mut buffers, mut render_buffer) = ([0; 4], [0; 2], [0; 2], 0);
            (gl.generate_textures)(4, textures.as_mut_ptr());
            for (unit, target) in [TEXTURE_2D, TEXTURE_2D_ARRAY, TEXTURE_2D, TEXTURE_2D_MULTISAMPLE].into_iter().enumerate() {
                (gl.active_texture)(FIRST_UNIT + unit as u32);
                (gl.bind_texture)(target, textures[unit]);
            }
            (gl.generate_framebuffers)(2, framebuffers.as_mut_ptr());
            (gl.bind_framebuffer)(READ_FRAMEBUFFER, framebuffers[0]);
            (gl.bind_framebuffer)(DRAW_FRAMEBUFFER, framebuffers[1]);
            (gl.generate_buffers)(2, buffers.as_mut_ptr());
            (gl.bind_buffer)(PIXEL_PACK_BUFFER, buffers[0]);
            (gl.bind_buffer)(PIXEL_UNPACK_BUFFER, buffers[1]);
            (gl.generate_render_buffers)(1, &mut render_buffer);
            (gl.bind_render_buffer)(RENDERBUFFER, render_buffer);
            (gl.viewport)(1, 2, 3, 4);
            (gl.clear_colour)(1.0, 0.0, 1.0, 0.0);
        }
        self.rest();
    }

    /// The state in which the library finds the context.
    fn rest(&self) {
        if !self.untidy {
            return;
        }
        let gl = &self.gl;
        unsafe {
            (gl.enable)(SCISSOR_TEST);
            (gl.disable_indexed)(SCISSOR_TEST, 1);
            (gl.scissor)(3, 3, 1, 1);
            (gl.enable)(FRAMEBUFFER_SRGB);
            (gl.enable)(RASTERIZER_DISCARD);
            (gl.colour_mask)(0, 0, 0, 0);
            (gl.depth_mask)(0);
        }
    }

    /// Draw into some picture: each rectangle in its colour, or all of it.
    fn draw(&self, place: Place, format: u32, parts: &[(Colour, Option<[u32; 4]>)]) {
        let gl = &self.gl;
        let depth = formats::find(format).unwrap().depth;
        let attachment = if depth { DEPTH_ATTACHMENT } else { COLOR_ATTACHMENT0 };
        let before = [0x8CAA, 0x8CA6].map(|binding| gl.integer(binding) as u32);
        unsafe {
            let mut framebuffer = 0;
            (gl.generate_framebuffers)(1, &mut framebuffer);
            (gl.bind_framebuffer)(FRAMEBUFFER, framebuffer);
            match place {
                Place::Texture { name, mip } => (gl.framebuffer_texture)(FRAMEBUFFER, attachment, name, mip),
                Place::Layer { name, mip, slice } => (gl.framebuffer_layer)(FRAMEBUFFER, attachment, name, mip, slice),
                Place::RenderBuffer { name } => (gl.framebuffer_render_buffer)(FRAMEBUFFER, attachment, RENDERBUFFER, name),
            }
            if depth {
                (gl.draw_buffer)(0);
                (gl.read_buffer)(0);
            }
            assert_eq!((gl.framebuffer_status)(FRAMEBUFFER), FRAMEBUFFER_COMPLETE, "{place:?}, format {format}");
            (gl.disable)(RASTERIZER_DISCARD);
            (gl.colour_mask)(1, 1, 1, 1);
            (gl.depth_mask)(1);
            // Colours are given as light.
            (gl.enable)(FRAMEBUFFER_SRGB);
            for (colour, part) in parts {
                (gl.disable)(SCISSOR_TEST);
                if let Some([left, top, width, height]) = part.map(|part| part.map(|n| n as i32)) {
                    (gl.enable)(SCISSOR_TEST);
                    (gl.scissor)(left, top, width, height);
                }
                (gl.clear_buffer)(if depth { DEPTH } else { COLOR }, 0, colour.as_ptr());
            }
            (gl.disable)(SCISSOR_TEST);
            (gl.disable)(FRAMEBUFFER_SRGB);
            (gl.bind_framebuffer)(READ_FRAMEBUFFER, before[0]);
            (gl.bind_framebuffer)(DRAW_FRAMEBUFFER, before[1]);
            (gl.delete_framebuffers)(1, &framebuffer);
            assert_eq!((gl.get_error)(), 0, "{place:?}, format {format}");
        }
        self.rest();
        self.drawn.set(self.drawn.get() + 1);
    }

    /// A picture of the program's own with this internal format.  `None` when
    /// the driver has nothing exactly like it.
    fn make(&self, made: Made, internal: u32, shape: &Shape) -> Option<Own> {
        let gl = &self.gl;
        let [width, height, slices, samples] = [shape.width, shape.height, shape.slices, shape.samples].map(|n| n as i32);
        let depth = formats::find(shape.format).unwrap().depth;
        let target = match (made, slices > 1, samples > 1) {
            (Made::Texture, false, false) => TEXTURE_2D,
            (Made::Texture, true, false) => TEXTURE_2D_ARRAY,
            (Made::Texture, false, true) => TEXTURE_2D_MULTISAMPLE,
            (Made::Texture, true, true) => TEXTURE_2D_MULTISAMPLE_ARRAY,
            (Made::Rectangle, false, false) => TEXTURE_RECTANGLE,
            (Made::RenderBuffer, false, _) => RENDERBUFFER,
            _ => return None,
        };
        let (mut name, mut has) = (0, samples);
        unsafe {
            if target == RENDERBUFFER {
                let before = gl.integer(0x8CA7) as u32;
                (gl.generate_render_buffers)(1, &mut name);
                (gl.bind_render_buffer)(RENDERBUFFER, name);
                // One sample isn't the same as a picture without samples,
                // and the driver may take more than it was asked for.
                (gl.render_buffer_storage)(RENDERBUFFER, if samples > 1 { samples } else { 0 }, internal, width, height);
                if samples > 1 {
                    (gl.render_buffer_parameter)(RENDERBUFFER, RENDERBUFFER_SAMPLES, &mut has);
                }
                (gl.bind_render_buffer)(RENDERBUFFER, before);
            } else {
                let unit = gl.integer(0x84E0) as u32;
                // This one belongs to nobody.
                (gl.active_texture)(FIRST_UNIT + 5);
                (gl.generate_textures)(1, &mut name);
                (gl.bind_texture)(target, name);
                let (channels, kind) = if depth { (DEPTH_COMPONENT, FLOAT) } else { (RGBA, UNSIGNED_BYTE) };
                let buffer = gl.integer(0x88EF) as u32;
                (gl.bind_buffer)(PIXEL_UNPACK_BUFFER, 0);
                // Like many games: one level, and a filter that asks for
                // more, which makes the texture "incomplete".
                let none = std::ptr::null();
                match target {
                    TEXTURE_2D_MULTISAMPLE => (gl.multisample_2d)(target, samples, internal, width, height, 1),
                    TEXTURE_2D_MULTISAMPLE_ARRAY => (gl.multisample_3d)(target, samples, internal, width, height, slices, 1),
                    TEXTURE_2D_ARRAY => (gl.image_3d)(target, 0, internal as i32, width, height, slices, 0, channels, kind, none),
                    _ => (gl.image_2d)(target, 0, internal as i32, width, height, 0, channels, kind, none),
                }
                (gl.bind_buffer)(PIXEL_UNPACK_BUFFER, buffer);
                if samples > 1 {
                    (gl.level_parameter)(target, 0, TEXTURE_SAMPLES, &mut has);
                }
                (gl.bind_texture)(target, 0);
                (gl.active_texture)(unit);
            }
            assert_eq!((gl.get_error)(), 0, "{made:?} of {internal:#x}, {shape:?}");
        }
        let own = OwnPicture { gl: Arc::clone(gl), name, is_texture: target != RENDERBUFFER };
        if has != samples {
            return None;
        }
        for slice in 0..shape.slices {
            let place = match made {
                Made::RenderBuffer => Place::RenderBuffer { name },
                _ if slices > 1 => Place::Layer { name, mip: 0, slice: slice as i32 },
                _ => Place::Texture { name, mip: 0 },
            };
            self.draw(place, shape.format, &shape.quarters(slice).map(|(colour, part)| (colour, Some(part))));
        }
        let texture = if own.is_texture { opengl::texture(name) } else { opengl::render_buffer(name) };
        Some(Own { texture, _keep: Box::new(own) })
    }
}

impl Program for Game {
    fn graphics(&self) -> &dyn GraphicsDevice {
        &self.graphics
    }

    fn clear(&self, target: Target, colour: Colour) {
        let (name, mip) = (target.image as u32, target.mip as i32);
        let mut kind = 0;
        unsafe { (self.gl.texture_parameter)(name, TEXTURE_TARGET, &mut kind) };
        let place = match kind as u32 {
            TEXTURE_2D => Place::Texture { name, mip },
            TEXTURE_2D_ARRAY => Place::Layer { name, mip, slice: target.slice as i32 },
            other => panic!("{target:?} is of the kind {other:#x}"),
        };
        self.draw(place, target.format, &[(colour, None)]);
    }

    fn own_texture(&self, shape: &Shape) -> Option<Own> {
        self.make(Made::Texture, self.graphics.native_format(shape.format)? as u32, shape)
    }

    fn complaints(&self) -> Vec<String> {
        self.context.messages()
    }
}

/// The same program with other pictures of its own.
struct With<'a> {
    game: &'a Game,
    made: Made,
    /// `None` for the one the library names for a format.
    internal: Option<u32>,
}

impl Program for With<'_> {
    fn graphics(&self) -> &dyn GraphicsDevice {
        self.game.graphics()
    }

    fn clear(&self, target: Target, colour: Colour) {
        self.game.clear(target, colour);
    }

    fn own_texture(&self, shape: &Shape) -> Option<Own> {
        let internal = self.internal.or_else(|| self.game.graphics.native_format(shape.format).map(|f| f as u32))?;
        self.game.make(self.made, internal, shape)
    }

    fn complaints(&self) -> Vec<String> {
        self.game.complaints()
    }
}

/// Run a test on the first graphics card, if it has OpenGL, with each way to
/// share textures.
fn on_card(key: &str, kind: Kind, untidy: bool, test: impl Fn(&Stage, &Game)) {
    for sharing in [Sharing::MemoryObjects, Sharing::Interop] {
        println!("{sharing:?}, {kind:?}");
        let stage = Stage::open(&format!("{key}.{sharing:?}"), AdapterChoice::First);
        if let Some(game) = Game::new(&stage, kind, sharing, untidy) {
            test(&stage, &game);
            assert!(game.drawn.get() > 0);
        }
    }
}

const NEWEST: Kind = Kind::Core(4, 6);
const OLDEST: Kind = Kind::Core(3, 2);

/// A program that doesn't ask for a certain way gets the one without copies
/// if the driver has it.
#[test]
fn the_best_way_is_chosen() {
    let Some(context) = GlContext::new(NEWEST) else { return skipped("there is no OpenGL 4.6 here") };
    let best = [Sharing::MemoryObjects, Sharing::Interop].into_iter().find(|way| needed(*way).iter().all(|name| context.has(name)));
    let Some(best) = best else { return skipped("the driver for OpenGL can't share textures") };
    assert_eq!(OpenGl::current().expect("a usable context").sharing(), best);
    let named = unsafe { OpenGl::new(context.window.device_context.0, context.context.0) }.expect("a usable context");
    assert_eq!(named.sharing(), best);
}

/// The other way takes over when the better one opens nothing, and then
/// everything arrives as if it had been chosen from the start.
#[test]
fn a_driver_that_breaks_its_promise_is_used_in_the_other_way() {
    let key = "opengl.promise";
    let stage = Stage::open(key, AdapterChoice::First);
    let Some(mut game) = Game::new(&stage, NEWEST, Sharing::Interop, true) else { return };
    if !needed(Sharing::MemoryObjects).iter().all(|name| game.context.has(name)) {
        return skipped("the driver for OpenGL has no memory objects, so it promises nothing");
    }
    let library = unsafe { OpenGl::with_empty_promises(game.context.window.device_context.0, game.context.context.0) }.expect("a usable context");
    assert_eq!(library.sharing(), Sharing::MemoryObjects);
    game.graphics = Watched::new(library, &game.gl);
    checks::both_eyes_arrive(&stage, &game);
    assert_eq!(game.graphics.library.sharing(), Sharing::Interop);
}

#[test]
fn both_eyes_arrive() {
    for (kind, untidy) in [(Kind::Old, true), (OLDEST, false), (NEWEST, true)] {
        on_card("opengl.eyes", kind, untidy, |stage, game| checks::both_eyes_arrive(stage, game));
    }
}

#[test]
fn every_format_arrives() {
    on_card("opengl.formats", NEWEST, true, |stage, game| checks::every_format_arrives(stage, game));
}

#[test]
fn copies_arrive() {
    on_card("opengl.copies", NEWEST, true, |stage, game| {
        assert!(checks::copies_arrive(stage, game, &FORMATS.map(|f| f.format)) > 50);
    });
    on_card("opengl.copies.old", OLDEST, false, |stage, game| {
        assert!(checks::copies_arrive(stage, game, &[formats::RGBA8_SRGB, formats::D32F]) > 10);
    });
}

/// What the other APIs don't have: renderbuffers, rectangles, and formats
/// that have to be converted.
#[test]
fn every_kind_of_picture_is_copied() {
    on_card("opengl.pictures", NEWEST, true, |stage, game| {
        game.graphics.import_fence(stage.take_fence()).expect("the fence opens");
        let copies = |made, internal, format| {
            println!("{made:?} of the internal format {internal:x?} for format {format}");
            let tried = checks::more_copies_arrive(stage, &With { game, made, internal }, &[format]);
            assert!(tried > 0, "{made:?} of {internal:x?}");
        };
        for format in FORMATS.iter().filter(|f| game.graphics.native_format(f.format).is_some()) {
            copies(Made::RenderBuffer, None, format.format);
            copies(Made::Rectangle, None, format.format);
        }
        for (internal, format) in [
            (0x1908, formats::RGBA8),       // RGBA
            (0x1907, formats::RGBA8),       // RGB
            (0x8051, formats::RGBA8),       // RGB8
            (0x8C42, formats::RGBA8_SRGB),  // SRGB_ALPHA
            (0x8C40, formats::RGBA8_SRGB),  // SRGB
            (0x8C41, formats::RGBA8_SRGB),  // SRGB8
            (0x8052, formats::RGB10A2),     // RGB10
            (0x881B, formats::RGBA16F),     // RGB16F
            (0x805B, formats::RGBA16F),     // RGBA16
            (0x8054, formats::RGBA16F),     // RGB16
            (0x8814, formats::RGBA16F),     // RGBA32F
            (0x8815, formats::RGBA16F),     // RGB32F
        ] {
            copies(Made::Texture, Some(internal), format);
        }
    });
}

#[test]
fn hundreds_of_frames_arrive() {
    on_card("opengl.frames", NEWEST, true, |stage, game| checks::hundreds_of_frames_arrive(stage, game, formats::RGBA8_SRGB));
}

/// Some textures are the compositor's to draw into, like the mirror of what
/// the eyes see.
#[test]
fn what_the_compositor_draws_is_seen_with_memory_objects_only() {
    on_card("opengl.mirror", OLDEST, false, |stage, game| {
        let (width, height, format, gl) = (32, 24, formats::RGBA8, &game.gl);
        let open = stage.swapchain(&game.graphics, SwapchainRequest { images: 1, ..SwapchainRequest::new(width, height, 1, format) });
        let image = open.chain.images.native()[0];
        game.clear(Target { image, format, width, height, mip: 0, slice: 0 }, shade(format, 1));
        // Not before that is done.
        game.graphics.import_fence(stage.take_fence()).expect("the fence opens");
        stage.reader.wait(stage.session.signal(&game.graphics).expect("the fence is signalled"));
        for pixel in [[10, 20, 30, 40], [200, 100, 50, 255]] {
            stage.reader.fill(&open.textures[0], pixel);
            let mut seen = vec![[0u8; 4]; (width * height) as usize];
            unsafe {
                (gl.bind_texture)(TEXTURE_2D, image as u32);
                (gl.get_image)(TEXTURE_2D, 0, RGBA, UNSIGNED_BYTE, seen.as_mut_ptr().cast());
                (gl.bind_texture)(TEXTURE_2D, 0);
            }
            let wanted = game.graphics.library.sharing() == Sharing::MemoryObjects;
            assert_eq!(seen.iter().all(|seen| *seen == pixel), wanted, "{pixel:?} was drawn, and {:?} is there", seen[0]);
        }
        assert_eq!(game.complaints(), Vec::<String>::new());
    });
}

/// What can't be shown comes back as an error that says why.
#[test]
fn what_is_no_picture_is_refused() {
    on_card("opengl.wrong", OLDEST, false, |stage, game| {
        let graphics = &game.graphics;
        graphics.import_fence(stage.take_fence()).expect("the fence opens");
        let gl = &game.gl;
        let mut names = [0; 2];
        unsafe {
            (gl.generate_textures)(2, names.as_mut_ptr());
            (gl.bind_texture)(TEXTURE_CUBE_MAP, names[0]);
            (gl.bind_texture)(TEXTURE_CUBE_MAP, 0);
        }
        let shape = Shape { width: 16, height: 16, slices: 1, samples: 1, format: formats::RGBA8 };
        // GL_R8.
        let red = game.make(Made::Texture, 0x8229, &shape).expect("a texture");
        assert_eq!(game.complaints(), Vec::<String>::new());
        for (texture, reason) in [
            (opengl::texture(0), "no texture"),
            (opengl::texture(names[0]), "of the kind 0x8513"),
            (opengl::texture(names[1]), "not a texture"),
            (opengl::texture(99_999), "not a texture"),
            (opengl::render_buffer(99_999), "not a renderbuffer"),
            (red.texture, "internal format 0x8229"),
        ] {
            let error = unsafe { graphics.describe(&Source { texture, slice: 0 }) }.expect_err(reason).to_string();
            assert!(error.contains(reason), "{error:?} doesn't say {reason:?}");
        }
        assert!(!game.complaints().is_empty(), "the debug layer sees what is wrong");
        let whole = PixelRect { x: 0, y: 0, width: 16, height: 16 };
        let error = unsafe { graphics.copy(&Source { texture: red.texture, slice: 0 }, whole, 99_999, 0) }.expect_err("no image").to_string();
        assert!(error.contains("no image of a swapchain"), "{error}");
        unsafe { (gl.delete_textures)(2, names.as_ptr()) };
        assert_eq!(stage.session.signal(graphics), Ok(1), "it goes on after that");
    });
}

/// The program's own mistakes aren't the library's, and don't stay in the
/// way.
#[test]
fn the_programs_errors_do_not_count() {
    on_card("opengl.errors", NEWEST, true, |stage, game| {
        let graphics = &game.graphics.library;
        graphics.import_fence(stage.take_fence()).expect("the fence opens");
        for value in 1..4 {
            unsafe { (game.gl.enable)(INVALID_ENUM) };
            assert_eq!(game.complaints().len(), 1, "that was an error");
            assert_eq!(stage.session.signal(graphics), Ok(value));
        }
        stage.reader.wait(3);
        let shape = Shape { width: 16, height: 16, slices: 1, samples: 1, format: formats::RGBA8 };
        let own = game.make(Made::Texture, RGBA, &shape).expect("a texture");
        unsafe { (game.gl.enable)(INVALID_ENUM) };
        assert!(unsafe { graphics.describe(&Source { texture: own.texture, slice: 0 }) }.is_ok());
        assert_eq!(game.complaints().len(), 1, "that was the program's error, and nothing of the library's");
    });
}

/// That is what programs get when the graphics driver isn't installed, or
/// over a remote desktop.
#[test]
fn microsofts_software_renderer_is_refused() {
    let Some(context) = GlContext::software() else { return skipped("there is no software renderer for OpenGL") };
    let error = OpenGl::current().err().expect("it can't share anything").to_string();
    assert!(error.contains("OpenGL 3.0 or newer") && error.contains("GDI Generic"), "{error}");
    let nothing = unsafe { OpenGl::new(context.window.device_context.0, std::ptr::null_mut()) };
    assert!(nothing.err().expect("no context").to_string().contains("passed no context"));
}
