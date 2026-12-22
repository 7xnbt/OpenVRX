//! What has to be true for every graphics API.  A [`Program`] does with its
//! own objects what a game would do; the checks look at the result from the
//! compositor's side.

use std::any::Any;
use std::ffi::c_void;

use openvrx_client::graphics::{GraphicsDevice, Source, SourceInfo};
use openvrx_core::display::PixelRect;
use openvrx_ipc::formats::{self, FORMATS};
use openvrx_ipc::session::SwapchainRequest;
use openvrx_ipc::shared::LAYER_FLIPPED;

use crate::pixels::{self, shade, Colour};
use crate::stage::{Picture, Stage, PATIENCE};

/// One mip level of one slice of a swapchain's image.
#[derive(Debug, Clone, Copy)]
pub struct Target {
    /// What the library calls the image.
    pub image: u64,
    /// `DXGI_FORMAT` of the view to draw through.
    pub format: u32,
    /// Size of this mip level.
    pub width: u32,
    pub height: u32,
    pub mip: u32,
    pub slice: u32,
}

/// A texture of the program's own.  Every slice has another colour in each
/// of its quarters: see [`quarter`].
#[derive(Debug, Clone, Copy)]
pub struct Shape {
    pub width: u32,
    pub height: u32,
    pub slices: u32,
    pub samples: u32,
    /// `DXGI_FORMAT`.
    pub format: u32,
}

impl Shape {
    /// The quarters: what they are filled with, and where they are, as left,
    /// top, width and height.  "Top" is where the texture begins.
    pub fn quarters(&self, slice: u32) -> [(Colour, [u32; 4]); 4] {
        let (w, h) = (self.width / 2, self.height / 2);
        [0, 1, 2, 3].map(|n| (shade(self.format, quarter(slice, n)), [n % 2 * w, n / 2 * h, w, h]))
    }
}

/// Which colour quarter `n` of a slice has.
fn quarter(slice: u32, n: u32) -> u32 {
    1 + 4 * slice + n
}

/// A texture of the program's own, and what has to live as long as it.
pub struct Own {
    /// For [`Source::texture`].
    pub texture: *mut c_void,
    pub _keep: Box<dyn Any>,
}

/// A program that draws with some graphics API.
pub trait Program {
    /// The library's side of its device.
    fn graphics(&self) -> &dyn GraphicsDevice;

    /// Fill a part of an image the program has acquired, and give the GPU
    /// that work.
    fn clear(&self, target: Target, colour: Colour);

    /// Make a texture.  `None` if the API or the graphics card has nothing
    /// like it.
    fn own_texture(&self, shape: &Shape) -> Option<Own>;

    /// What the API's validation found wrong since the last call.
    fn complaints(&self) -> Vec<String>;
}

fn assert_content(program: &dyn Program) {
    let complaints = program.complaints();
    assert!(complaints.is_empty(), "the validation complains:\n{}", complaints.join("\n"));
}

/// Pixels that would show a picture that is moved, cut off or stretched.
fn assert_filled(picture: &Picture, format: u32, colour: Colour, what: &str) {
    let (right, bottom) = (picture.width - 1, picture.height - 1);
    for (x, y) in [(0, 0), (right, 0), (0, bottom), (right, bottom), (right / 2, bottom / 2)] {
        let bytes = picture.pixel(x, y);
        assert!(pixels::is(format, bytes, colour), "{what}, pixel {x},{y}: {bytes:?} is {:?} and not {colour:?}", pixels::decode(format, bytes));
    }
}

/// Frames as an OpenXR program makes them, with both eyes in one image.
pub fn both_eyes_arrive(stage: &Stage, program: &dyn Program) {
    let graphics = program.graphics();
    assert_eq!(graphics.adapter_luid(), Some(stage.luid()), "the program is on the compositor's graphics card");
    graphics.import_fence(stage.take_fence()).expect("the fence opens");
    stage.focus();
    let format = formats::RGBA8_SRGB;
    let open = stage.session.open_swapchain(graphics, SwapchainRequest::new(64, 48, 2, format)).expect("a swapchain");
    let flags = if graphics.is_bottom_up() { LAYER_FLIPPED } else { 0 };
    for n in 1..=12 {
        let colours = [shade(format, n), shade(format, n + 9)];
        let (number, image) = stage.frame(graphics, &open.swapchain, flags, || {
            let image = open.acquire().expect("no error").expect("a free image");
            assert_eq!(open.wait(PATIENCE).expect("the image becomes free"), Some(image));
            for slice in [0, 1] {
                let target = Target { image: open.images.native()[image as usize], format, width: 64, height: 48, mip: 0, slice };
                program.clear(target, colours[slice as usize]);
            }
            assert_eq!(open.release().expect("no error"), Some(image));
            image
        });
        assert_eq!(number, u64::from(n));
        stage.wait_shown(number);
        for slice in [0, 1] {
            for (x, y) in [(0, 0), (63, 47), (31, 20)] {
                let bytes = stage.test.compositor.read_pixel(stage.session.id(), open.swapchain.image_ref(image, slice), x, y).unwrap();
                let wanted = colours[slice as usize];
                assert!(pixels::is(format, &bytes, wanted), "frame {n}, slice {slice}: {bytes:?} is not {wanted:?}");
            }
        }
    }
    assert!(open.acquire().expect("no error").is_some());
    assert_eq!(open.release().expect("no error"), None, "nobody waited for that image");
    assert_eq!(stage.session.stats().shown, 12);
    images_come_round_again(stage, program);
    assert_content(program);
}

/// A program may draw and never show it.  Then it gets the same images again
/// while the GPU still works on them, and the last drawing has to win.
fn images_come_round_again(stage: &Stage, program: &dyn Program) {
    const ROUNDS: u32 = 10;
    let (graphics, format, size) = (program.graphics(), formats::RGBA8, 512);
    let open = stage.swapchain(graphics, SwapchainRequest::new(size, size, 1, format));
    for n in 0..ROUNDS {
        let image = open.chain.acquire().expect("no error").expect("a free image");
        open.chain.wait(PATIENCE).expect("nobody else uses it");
        assert_eq!(image, n % 3);
        let target = Target { image: open.chain.images.native()[image as usize], format, width: size, height: size, mip: 0, slice: 0 };
        program.clear(target, shade(format, n));
        assert_eq!(open.chain.release().expect("no error"), Some(image));
    }
    stage.reader.wait(stage.session.signal(graphics).expect("the fence is signalled"));
    for image in 0..3 {
        let last = (0..ROUNDS).rev().find(|n| n % 3 == image).expect("every image was used");
        let picture = stage.reader.read(&open.textures[image as usize], 0, 0);
        assert_filled(&picture, format, shade(format, last), &format!("image {image} that was never shown"));
    }
}

/// Every mip level of every slice of every image, in every format the API
/// has, with and without access for compute shaders.
pub fn every_format_arrives(stage: &Stage, program: &dyn Program) {
    let graphics = program.graphics();
    graphics.import_fence(stage.take_fence()).expect("the fence opens");
    let offered: Vec<_> = FORMATS.iter().filter(|f| graphics.native_format(f.format).is_some()).collect();
    assert_eq!(graphics.formats().len(), offered.len());
    assert!(offered.iter().any(|f| f.depth) && offered.iter().any(|f| !f.depth));
    for format in offered {
        let native = graphics.native_format(format.format).unwrap();
        assert_eq!(graphics.format_of(native), Some(format.format), "a number of the API stands for one format");
        for (slices, mips, usage) in [(1, 1, 0), (2, 1, 0), (1, 3, 0), (2, 3, 0), (2, 2, openvrx_ipc::session::USAGE_UNORDERED)] {
            let request = SwapchainRequest { mip_count: mips, usage, images: 2, ..SwapchainRequest::new(96, 40, slices, format.format) };
            let what = format!("format {}, {slices} slices, {mips} levels, usage {usage}", format.format);
            let open = stage.swapchain(graphics, request);
            let shade_of = |image: u32, mip, slice| shade(format.format, image * 9 + mip * slices + slice + 1);
            for image in [0, 1] {
                assert_eq!(open.chain.acquire().expect("no error"), Some(image));
                open.chain.wait(PATIENCE).expect("nobody else uses it");
                for (mip, slice) in (0..mips).flat_map(|mip| (0..slices).map(move |slice| (mip, slice))) {
                    let target = Target {
                        image: open.chain.images.native()[image as usize],
                        format: format.format,
                        width: 96 >> mip,
                        height: 40 >> mip,
                        mip,
                        slice,
                    };
                    program.clear(target, shade_of(image, mip, slice));
                }
                assert_eq!(open.chain.release().expect("no error"), Some(image));
            }
            stage.reader.wait(stage.session.signal(graphics).expect("the fence is signalled"));
            for image in [0, 1] {
                for (mip, slice) in (0..mips).flat_map(|mip| (0..slices).map(move |slice| (mip, slice))) {
                    let picture = stage.reader.read(&open.textures[image as usize], mip, slice);
                    assert_eq!((picture.width, picture.height), (96 >> mip, 40 >> mip));
                    let place = format!("{what}: image {image}, level {mip}, slice {slice}");
                    assert_filled(&picture, format.format, shade_of(image, mip, slice), &place);
                }
            }
            let complaints = program.complaints();
            assert!(complaints.is_empty(), "{what}: the validation complains:\n{}", complaints.join("\n"));
        }
    }
}

/// Copies of the program's own textures, as OpenVR programs need them.
/// Returns how many there were.
pub fn copies_arrive(stage: &Stage, program: &dyn Program, formats: &[u32]) -> usize {
    program.graphics().import_fence(stage.take_fence()).expect("the fence opens");
    more_copies_arrive(stage, program, formats)
}

/// The same for a program whose fence is open already.
pub fn more_copies_arrive(stage: &Stage, program: &dyn Program, formats: &[u32]) -> usize {
    let graphics = program.graphics();
    let mut tried = 0;
    for &format in formats {
        let depth = formats::for_copies_of(format, false).is_some_and(|f| f.depth);
        for (slices, samples) in [(1, 1), (2, 1), (1, 4), (2, 4), (1, 2), (1, 8)] {
            let shape = Shape { width: 64, height: 48, slices, samples, format };
            let Some(own) = program.own_texture(&shape) else { continue };
            let source = Source { texture: own.texture, slice: slices - 1 };
            let info = unsafe { graphics.describe(&source) }.expect("the texture is described");
            assert_eq!((info.width, info.height, info.samples), (64, 48, samples), "{shape:?}");
            let target = formats::for_copies_of(info.format, true).expect("a format for copies").format;
            if depth && samples > 1 {
                let region = PixelRect { x: 0, y: 0, width: 64, height: 48 };
                let open = stage.swapchain(graphics, SwapchainRequest::new(64, 48, 1, target));
                assert!(unsafe { graphics.copy(&source, region, open.chain.images.native()[0], 0) }.is_err(), "depth can't be averaged");
                continue;
            }
            // Parts that begin and end in every possible quarter; depth only
            // goes as a whole.
            let regions: &[[u32; 4]] = if depth { &[[0, 0, 64, 48]] } else { &[[20, 10, 40, 30], [0, 0, 64, 48], [33, 25, 31, 23], [0, 0, 1, 1]] };
            for &[left, top, width, height] in regions {
                let request = SwapchainRequest { images: 1, ..SwapchainRequest::new(width.max(40), height.max(30), 2, target) };
                let open = stage.swapchain(graphics, request);
                let image = open.chain.swapchain.next_image(PATIENCE).expect("a free image");
                let native = open.chain.images.native()[image as usize];
                let region = PixelRect { x: left as i32, y: top as i32, width, height };
                // Twice, because the second time finds everything prepared.
                for slice in [0, 1] {
                    unsafe { graphics.copy(&source, region, native, slice) }.unwrap_or_else(|e| panic!("{shape:?}, {region:?}: {e}"));
                }
                stage.reader.wait(stage.session.signal(graphics).expect("the fence is signalled"));
                for slice in [0, 1] {
                    let picture = stage.reader.read(&open.textures[0], 0, slice);
                    for (x, y) in (0..height).flat_map(|y| (0..width).map(move |x| (x, y))) {
                        let n = (left + x) / 32 + 2 * ((top + y) / 24);
                        let (bytes, wanted) = (picture.pixel(x, y), shade(format, quarter(slices - 1, n)));
                        assert!(
                            pixels::is(format, bytes, wanted),
                            "{shape:?}, {region:?}, slice {slice}, pixel {x},{y}: {bytes:?} is not {wanted:?}"
                        );
                    }
                }
                tried += 1;
            }
            refuses_what_cannot_be(stage, graphics, &source, info);
            let complaints = program.complaints();
            assert!(complaints.is_empty(), "{shape:?}: the validation complains:\n{}", complaints.join("\n"));
        }
    }
    tried
}

/// Wrong regions, slices and formats come back as errors.
fn refuses_what_cannot_be(stage: &Stage, graphics: &dyn GraphicsDevice, source: &Source, info: SourceInfo) {
    let target = formats::for_copies_of(info.format, true).expect("a format for copies").format;
    let open = stage.swapchain(graphics, SwapchainRequest { images: 1, ..SwapchainRequest::new(64, 48, 1, target) });
    let native = open.chain.images.native()[0];
    let whole = PixelRect { x: 0, y: 0, width: 64, height: 48 };
    let copy = |source: &Source, region, slice| unsafe { graphics.copy(source, region, native, slice) };
    assert!(copy(source, PixelRect { x: 1, ..whole }, 0).is_err(), "reaches over the edge");
    assert!(copy(source, PixelRect { y: -1, ..whole }, 0).is_err(), "begins before the edge");
    assert!(copy(source, PixelRect { width: 0, ..whole }, 0).is_err(), "nothing to copy");
    assert!(copy(source, whole, 1).is_err(), "the image has one slice");
    assert!(copy(&Source { slice: source.slice + 1, ..*source }, whole, 0).is_err(), "there is no such slice");
    let other = if target == formats::RGBA16F { formats::RGB10A2 } else { formats::RGBA16F };
    let open = stage.swapchain(graphics, SwapchainRequest { images: 1, ..SwapchainRequest::new(64, 48, 1, other) });
    assert!(unsafe { graphics.copy(source, whole, open.chain.images.native()[0], 0) }.is_err(), "another format");
    assert!(unsafe { graphics.describe(&Source { texture: std::ptr::null_mut(), slice: 0 }) }.is_err(), "no texture at all");
}

/// Several hundred frames, half of them drawn and half of them copied.
pub fn hundreds_of_frames_arrive(stage: &Stage, program: &dyn Program, format: u32) {
    const FRAMES: u32 = 300;
    let graphics = program.graphics();
    graphics.import_fence(stage.take_fence()).expect("the fence opens");
    stage.focus();
    let (width, height) = (256, 192);
    let samples = [4, 1].into_iter().find_map(|samples| {
        let shape = Shape { width, height, slices: 2, samples, format };
        program.own_texture(&shape).map(|own| (own, shape))
    });
    let (own, shape) = samples.expect("a texture of the program's own");
    let target = formats::for_copies_of(format, true).expect("a format for copies").format;
    let open = stage.session.open_swapchain(graphics, SwapchainRequest::new(width, height, 2, target)).expect("a swapchain");
    let depth = stage.session.open_swapchain(graphics, SwapchainRequest::new(width, height, 2, formats::D32F)).expect("a swapchain for depth");
    let mut last = (0, 0);
    for n in 0..FRAMES {
        let drawn = n % 2 == 0;
        last = stage.frame(graphics, &open.swapchain, 0, || {
            if !drawn {
                let image = open.swapchain.next_image(PATIENCE).expect("an image");
                for slice in [0, 1] {
                    let source = Source { texture: own.texture, slice };
                    let region = PixelRect { x: 0, y: 0, width, height };
                    unsafe { graphics.copy(&source, region, open.images.native()[image as usize], slice) }.expect("a copy");
                }
                return image;
            }
            for chain in [&depth, &open] {
                let image = chain.acquire().expect("no error").expect("a free image");
                chain.wait(PATIENCE).expect("the image becomes free");
                for slice in [0, 1] {
                    let format = chain.swapchain.request().format;
                    let target = Target { image: chain.images.native()[image as usize], format, width, height, mip: 0, slice };
                    program.clear(target, shade(format, n % 20 + slice));
                }
                assert_eq!(chain.release().expect("no error"), Some(image));
            }
            open.swapchain.latest().expect("the image just drawn")
        });
        if n % 50 == 49 || n % 50 == 48 {
            stage.wait_shown(last.0);
            for slice in [0, 1] {
                // Copies have the bytes of the source, whatever the target's
                // format makes of them.
                let (format, wanted) = if drawn { (target, shade(target, n % 20 + slice)) } else { (format, shape.quarters(slice)[3].0) };
                let pixel = open.swapchain.image_ref(last.1, slice);
                let bytes = stage.test.compositor.read_pixel(stage.session.id(), pixel, width - 1, height - 1).unwrap();
                assert!(pixels::is(format, &bytes, wanted), "frame {n}, slice {slice}: {bytes:?} is not {wanted:?}");
            }
        }
    }
    assert_eq!(last.0, u64::from(FRAMES));
    stage.wait_shown(last.0);
    assert_content(program);
}
