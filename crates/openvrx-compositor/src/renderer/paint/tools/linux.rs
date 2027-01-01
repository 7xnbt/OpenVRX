//! The tools with Vulkan.
//!
//! A program of the driver holds everything at once: both shader programs, how
//! colours combine, what becomes of distances, and even the format of the
//! target.  [`Tools::programs`] puts these together, and [`PREPARED`] says which
//! are compiled before the first picture.  Another one works as well, but is
//! compiled in the middle of drawing, which the log tells.
//!
//! What goes wrong while drawing comes out when the work is handed over
//! ([`hand_over`](crate::renderer::backend::hand_over)), so most of what returns
//! a result here never fails; on Windows it can.

use std::cell::RefCell;
use std::mem::size_of;
use std::sync::Arc;

use openvrx_vulkan::ash::vk::{BufferUsageFlags, CompareOp, Format as F, FormatFeatureFlags, ImageUsageFlags};
use openvrx_vulkan::{
    formats, Blend, Buffer, Edge, Error, Image, ImageRequest, Marks, Place, ProgramRequest, Result, Sampler, SamplerRequest, Shader, TargetKind,
    Use, Vertices, View, ViewRequest,
};

use super::super::shaders::{Compiled, Program};
use super::super::targets::SAMPLES;
use super::{Depth, Edges, Layout, Level, Mix, TextureRequest, MOST_CONSTANTS, PIXEL_PROGRAMS, VERTEX_PROGRAMS};
use crate::gpu::Gpu;
use crate::renderer::backend::{Format, R16F, R32F, RG16F, RGBA16F, RGBA8_SRGB};

/// What becomes of data that has no size or not the one it says.
pub fn missing() -> Error {
    Error::refused("there is nothing in it, or not as much as it says")
}

/// Vertex and index buffer of a mesh.
#[derive(Clone)]
pub struct Mesh {
    vertices: Arc<Buffer>,
    indices: Option<Arc<Buffer>>,
    /// Number of indices, or of vertices without any.
    count: u32,
}

/// What a program of the driver is made of.  Without a pixel program it marks
/// where it draws.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Combination {
    vertex: Program,
    pixel: Option<Program>,
    mix: Mix,
    depth: Depth,
}

/// Where something is drawn, as far as programs have to know it beforehand.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Onto {
    /// An eye image, with one sample per pixel or several.
    Eye,
    /// An eye image with several samples: there are meshes.
    Smooth,
    /// An image without distances.
    Plain(Format),
    /// One with them.
    Deep(Format),
}

impl Onto {
    fn kinds(self, marks: Format) -> Vec<TargetKind> {
        let kind = |color, depth, samples| TargetKind { color: Some(color), depth, samples };
        match self {
            Self::Eye => vec![kind(RGBA8_SRGB, Some(marks), 1), kind(RGBA8_SRGB, Some(marks), SAMPLES)],
            Self::Smooth => vec![kind(RGBA8_SRGB, Some(marks), SAMPLES)],
            Self::Plain(format) => vec![kind(format, None, 1)],
            Self::Deep(format) => vec![kind(format, Some(marks), 1)],
        }
    }
}

const PREPARED: &[(Program, Program, Mix, Depth, Onto)] = {
    use {Depth::*, Mix::*, Onto::*, Program::*};
    &[
        (FullVs, GroundPs, Replace, Flat, Eye),
        (FullVs, EmptyPs, Replace, Flat, Eye),
        (FullVs, PanoramaPs, Replace, Flat, Eye),
        (FullVs, DomePs, Replace, Flat, Eye),
        (FullVs, ViewPs, Over, Flat, Eye),
        (PanelVs, PanelPs, Over, Flat, Eye),
        (FullVs, GlobePs, Over, Flat, Eye),
        (FullVs, ViewPs, Over, Hides, Eye),
        (PanelVs, PanelPs, Over, Hides, Eye),
        (FullVs, GlobePs, Over, Hides, Eye),
        // The world on its own, while it fades.
        (FullVs, ViewPs, Over, Ignored, Plain(RGBA8_SRGB)),
        (PanelVs, PanelPs, Over, Ignored, Plain(RGBA8_SRGB)),
        (FullVs, GlobePs, Over, Ignored, Plain(RGBA8_SRGB)),
        (FullVs, BlendPs, Over, Flat, Eye),
        (FullVs, ColorPs, Over, Flat, Eye),
        (FullVs, CameraPs, Over, Flat, Eye),
        (CameraScreenVs, CameraScreenPs, Over, Hides, Eye),
        (BoundaryVs, FloorPs, Over, Flat, Eye),
        (BoundaryVs, WallPs, Over, Flat, Eye),
        (BoundaryVs, LinePs, Over, Flat, Eye),
        (ModelVs, ModelPs, Over, Solid, Smooth),
        // Displays and other programs take one of these.
        (LensVs, LensPs, Replace, Ignored, Plain(RGBA8_SRGB)),
        (LensVs, LensPs, Replace, Ignored, Plain(F::B8G8R8A8_SRGB)),
        (LensVs, LensGradedPs, Replace, Ignored, Plain(RGBA8_SRGB)),
        (LensVs, LensGradedPs, Replace, Ignored, Plain(F::B8G8R8A8_SRGB)),
        (FullVs, CopyPs, Replace, Ignored, Plain(RGBA8_SRGB)),
        (FullVs, CopyPs, Replace, Ignored, Plain(F::B8G8R8A8_SRGB)),
        (FullVs, CopyGradedPs, Replace, Ignored, Plain(RGBA8_SRGB)),
        (FullVs, CopyGradedPs, Replace, Ignored, Plain(F::B8G8R8A8_SRGB)),
        (FullVs, CameraViewPs, Replace, Ignored, Plain(RGBA8_SRGB)),
        (FullVs, CameraViewGradedPs, Replace, Ignored, Plain(RGBA8_SRGB)),
        // Both eyes as one picture.
        (FullVs, JoinedPs, Replace, Ignored, Plain(RGBA8_SRGB)),
        (FullVs, JoinedGradedPs, Replace, Ignored, Plain(RGBA8_SRGB)),
        (FullVs, DifferencePs, Replace, Ignored, Plain(R16F)),
        (FullVs, ClosenessPs, Replace, Ignored, Plain(R16F)),
        (FullVs, RimPs, Replace, Ignored, Plain(R32F)),
        // Motion smoothing.
        (FullVs, BrightnessPs, Replace, Ignored, Plain(R16F)),
        (FullVs, PairPs, Replace, Ignored, Plain(RG16F)),
        (FullVs, HalfPs, Replace, Ignored, Plain(RG16F)),
        (FullVs, SearchPs, Replace, Ignored, Plain(RGBA16F)),
        (FullVs, TrustPs, Replace, Ignored, Plain(RG16F)),
        (FullVs, AgreedPs, Replace, Ignored, Plain(RG16F)),
        (MovedVs, MovedPs, Replace, Solid, Deep(RG16F)),
    ]
};

impl Layout {
    /// Bytes from one vertex to the next, and its parts in the order of the
    /// source.
    fn parts(self) -> Option<Vertices<'static>> {
        const TWO: F = F::R32G32_SFLOAT;
        const THREE: F = F::R32G32B32_SFLOAT;
        Some(match self {
            Self::None => return None,
            Self::Boundary => Vertices { stride: 24, parts: &[(TWO, 0), (TWO, 8), (TWO, 16)] },
            Self::Model => Vertices { stride: 44, parts: &[(THREE, 0), (THREE, 12), (TWO, 24), (THREE, 32)] },
            Self::Lens => Vertices { stride: 32, parts: &[(TWO, 0), (TWO, 8), (TWO, 16), (TWO, 24)] },
            Self::Hidden => Vertices { stride: 8, parts: &[(TWO, 0)] },
        })
    }
}

/// The tools.
pub struct Tools {
    /// The device.
    pub gpu: Gpu,
    vertex: Vec<(Program, Layout, Arc<Shader>)>,
    pixel: Vec<(Program, Arc<Shader>)>,
    combined: RefCell<Vec<(Combination, Arc<openvrx_vulkan::Program>)>>,
    smooth: Arc<Sampler>,
    mipped: Arc<Sampler>,
    around: Arc<Sampler>,
    bordered: Arc<Sampler>,
    /// Programs that were compiled beforehand.
    #[cfg(test)]
    prepared: usize,
}

/// The format of distances and marks: what Direct3D has too, or, since not every
/// maker's cards have that, a larger one.  Vulkan promises that one of them works.
fn marks_format(gpu: &Gpu) -> Format {
    let first = F::D24_UNORM_S8_UINT;
    if gpu.device.takes(first, FormatFeatureFlags::DEPTH_STENCIL_ATTACHMENT) {
        first
    } else {
        F::D32_SFLOAT_S8_UINT
    }
}

impl Tools {
    /// Make everything on a device.  May be called from any thread.
    pub fn new(gpu: &Gpu, shaders: &Compiled) -> Result<Self> {
        let shader = |program| Shader::new(&gpu.device, shaders.code(program), shaders.entry(program));
        let sampler = |across, down, anisotropy| Sampler::new(&gpu.device, SamplerRequest { across, down, anisotropy });
        let vertex = VERTEX_PROGRAMS.into_iter().map(|(program, layout)| Ok((program, layout, shader(program)?)));
        let pixel = PIXEL_PROGRAMS.into_iter().map(|program| Ok((program, shader(program)?)));
        #[cfg_attr(not(test), allow(unused_mut))]
        let mut tools = Self {
            vertex: vertex.collect::<Result<_>>()?,
            pixel: pixel.collect::<Result<_>>()?,
            combined: RefCell::default(),
            smooth: sampler(Edge::Same, Edge::Same, 1)?,
            mipped: sampler(Edge::Same, Edge::Same, 8)?,
            around: sampler(Edge::Repeat, Edge::Same, 8)?,
            bordered: sampler(Edge::Black, Edge::Black, 1)?,
            gpu: gpu.clone(),
            #[cfg(test)]
            prepared: 0,
        };
        tools.prepare()?;
        #[cfg(test)]
        {
            tools.prepared = tools.compiled();
        }
        Ok(tools)
    }

    /// Have the driver compile what is known to be needed, on a few threads.
    fn prepare(&self) -> Result<()> {
        let marks = marks_format(&self.gpu);
        let mut jobs = Vec::new();
        for (vertex, pixel, mix, depth, onto) in PREPARED {
            let program = self.combined(Combination { vertex: *vertex, pixel: Some(*pixel), mix: *mix, depth: *depth })?;
            jobs.extend(onto.kinds(marks).into_iter().map(|kind| (Arc::clone(&program), kind)));
        }
        let hidden = self.combined(HIDDEN)?;
        jobs.extend(Onto::Eye.kinds(marks).into_iter().map(|kind| (Arc::clone(&hidden), kind)));
        let threads = std::thread::available_parallelism().map_or(1, |n| n.get()).clamp(1, 8);
        std::thread::scope(|scope| {
            let workers: Vec<_> = jobs
                .chunks(jobs.len().div_ceil(threads))
                .map(|part| scope.spawn(|| part.iter().try_for_each(|(program, kind)| program.prepare(*kind))))
                .collect();
            workers.into_iter().try_for_each(|worker| worker.join().unwrap_or_else(|_| Err(Error::refused("compiling the programs failed"))))
        })
    }

    /// The driver's program for a combination.
    fn combined(&self, what: Combination) -> Result<Arc<openvrx_vulkan::Program>> {
        let mut combined = self.combined.borrow_mut();
        if let Some((_, program)) = combined.iter().find(|(known, _)| *known == what) {
            return Ok(Arc::clone(program));
        }
        let unknown = |program| Error::refused(format!("nobody has loaded the program {program:?}"));
        let (_, layout, vertex) = self.vertex.iter().find(|(p, ..)| *p == what.vertex).ok_or_else(|| unknown(what.vertex))?;
        let pixel = |wanted| self.pixel.iter().find(|(p, _)| *p == wanted).map(|(_, shader)| Arc::clone(shader)).ok_or_else(|| unknown(wanted));
        let marks = if what.pixel.is_none() { Marks::Set } else { Marks::Respected };
        let (depth, marks) = match what.depth {
            Depth::Ignored => (None, Marks::Ignored),
            Depth::Flat => (None, marks),
            Depth::Hides => (Some(CompareOp::ALWAYS), marks),
            Depth::Solid => (Some(CompareOp::LESS_OR_EQUAL), marks),
        };
        let program = self.gpu.context.program(ProgramRequest {
            name: &format!("{:?} {:?} {:?} {:?}", what.vertex, what.pixel, what.mix, what.depth),
            vertex: Arc::clone(vertex),
            pixel: what.pixel.map(pixel).transpose()?,
            blend: match (what.pixel, what.mix) {
                (None, _) => Blend::Nothing,
                (_, Mix::Over) => Blend::Over,
                (_, Mix::Replace) => Blend::Replace,
            },
            depth,
            marks,
            vertices: layout.parts(),
            strip: *layout == Layout::None,
        });
        combined.push((what, Arc::clone(&program)));
        Ok(program)
    }

    /// Set what stays the same for a whole frame.  Others may have used the
    /// context in between.
    pub fn begin(&self) {
        let context = &self.gpu.context;
        context.reset();
        context.sampler(0, &self.smooth);
        context.sampler(1, &self.mipped);
    }

    /// Set the constants of the eye that is drawn.
    pub fn eye<T: Copy>(&self, constants: &T) -> Result<()> {
        self.fill(0, constants)
    }

    /// Set the constants of the next draw call.
    pub fn constants<T: Copy>(&self, constants: &T) -> Result<()> {
        self.fill(1, constants)
    }

    /// Set the colours for programs that show a picture in those of the user.
    pub fn grade<T: Copy>(&self, constants: &T) -> Result<()> {
        self.fill(2, constants)
    }

    fn fill<T: Copy>(&self, slot: usize, value: &T) -> Result<()> {
        const { assert!(size_of::<T>() <= MOST_CONSTANTS && size_of::<T>() % 16 == 0) };
        self.gpu.context.constants(slot, value);
        Ok(())
    }

    /// Choose the programs of the next draw calls.
    pub fn programs(&self, vertex: Program, pixel: Program, mix: Mix, depth: Depth) {
        self.choose(Combination { vertex, pixel: Some(pixel), mix, depth });
    }

    fn choose(&self, what: Combination) {
        match self.combined(what) {
            Ok(program) => self.gpu.context.use_program(&program),
            // Only a program that is in neither list, which every test that
            // draws it finds.
            Err(error) => self.gpu.context.fail(error),
        }
    }

    /// Mark the part of the target no lens shows: nothing but
    /// [`Depth::Ignored`] draws there afterwards.
    pub fn mark_hidden(&self, mesh: &Mesh) {
        self.choose(HIDDEN);
        self.mesh(mesh);
    }

    /// Choose the image the next draw call shows.
    pub fn image(&self, image: &View) {
        self.gpu.context.image(0, Some(image));
    }

    /// Choose three images, or none, so that they can be drawn to.
    pub fn images(&self, images: [Option<&View>; 3]) {
        for (slot, image) in images.into_iter().enumerate() {
            self.gpu.context.image(slot, image);
        }
    }

    /// Choose one more image beside those of [`Self::images`], or none.
    pub fn fourth_image(&self, image: Option<&View>) {
        self.gpu.context.image(3, image);
    }

    /// Choose where the image that [`Self::image`] shows has moved from.
    pub fn shift(&self, shift: Option<&View>) {
        self.gpu.context.image(1, shift);
    }

    /// Choose the second and the third image for vertex programs, or none.
    /// They are those of pixel programs too: here both share them, and the
    /// first sampler.
    pub fn vertex_images(&self, images: [Option<&View>; 2]) {
        for (slot, image) in (1..).zip(images) {
            self.gpu.context.image(slot, image);
        }
    }

    /// Stop reading images, so that they can be drawn to.
    pub fn no_image(&self) {
        self.gpu.context.image(0, None);
    }

    /// What is beyond the edges of the images from now on.
    pub fn beyond(&self, edges: Edges) {
        let sampler = match edges {
            Edges::Repeat => &self.around,
            Edges::Black => &self.bordered,
            Edges::Same => &self.smooth,
        };
        self.gpu.context.sampler(0, sampler);
    }

    /// Draw vertices that the vertex program makes up.
    pub fn draw(&self, count: u32) {
        self.gpu.context.draw(count, 1);
    }

    /// The same for several strips.
    pub fn draw_rows(&self, count: u32, rows: u32) {
        self.gpu.context.draw(count, rows);
    }

    /// Draw a mesh.
    pub fn mesh(&self, mesh: &Mesh) {
        self.gpu.context.draw_vertices(&mesh.vertices, mesh.indices.as_ref(), mesh.count);
    }

    /// Draw to a target from now on, all of it or the rectangle x, y, width,
    /// height.
    pub fn target(&self, color: Option<&View>, depth: Option<&View>, area: [f32; 4]) {
        self.gpu.context.target(color, depth, area);
    }

    /// Draw nowhere, so that what was drawn can be read.
    pub fn no_target(&self) {
        self.gpu.context.no_target();
    }

    /// Fill a target with a colour in linear light.
    pub fn clear(&self, color: &View, value: [f32; 4]) {
        self.gpu.context.clear(color, value);
    }

    /// Forget distances and marks.
    pub fn clear_depth(&self, depth: &View) {
        self.gpu.context.clear_depth(depth);
    }

    /// Make one sample per pixel of several.  Both textures have the same size
    /// and [`RGBA8_IMAGE`](crate::renderer::backend::RGBA8_IMAGE) as their format.
    pub fn resolve(&self, from: &Arc<Image>, into: &Arc<Image>) {
        self.gpu.context.resolve(from, into);
    }

    #[cfg(test)]
    fn compiled(&self) -> usize {
        self.combined.borrow().iter().map(|(_, program)| program.ready_for().len()).sum()
    }

    /// Programs that were compiled in the middle of drawing: they are missing in
    /// [`PREPARED`].
    #[cfg(test)]
    pub fn compiled_late(&self) -> usize {
        self.compiled() - self.prepared
    }
}

/// What marks the part of the images no lens shows.
const HIDDEN: Combination = Combination { vertex: Program::HiddenVs, pixel: None, mix: Mix::Replace, depth: Depth::Flat };

impl Mesh {
    /// Put a mesh on the graphics card.  `None` when it is empty.  May be
    /// called from any thread.
    pub fn new<T: Copy>(gpu: &Gpu, vertices: &[T], indices: Option<&[u32]>) -> Result<Option<Self>> {
        if vertices.is_empty() || indices.is_some_and(<[u32]>::is_empty) {
            return Ok(None);
        }
        let count = u32::try_from(indices.map_or(vertices.len(), <[u32]>::len)).map_err(|_| missing())?;
        Ok(Some(Self {
            vertices: Buffer::with(&gpu.device, vertices, BufferUsageFlags::VERTEX_BUFFER)?,
            indices: indices.map(|i| Buffer::with(&gpu.device, i, BufferUsageFlags::INDEX_BUFFER)).transpose()?,
            count,
        }))
    }
}

/// Allocate a texture of the compositor's own.
pub fn texture(gpu: &Gpu, request: TextureRequest) -> Result<Arc<Image>> {
    // Direct3D copies from and to everything without being told beforehand.
    let copied = if formats::is_depth(request.format) {
        ImageUsageFlags::empty()
    } else {
        ImageUsageFlags::TRANSFER_SRC | ImageUsageFlags::TRANSFER_DST
    };
    Image::new(&gpu.device, &ImageRequest { samples: request.samples, ..ImageRequest::new(request.size, request.format, request.bind | copied) })
}

/// A texture that is only looked at, with all its levels, the largest first.  May
/// be called from any thread; it waits until the card has it.
pub fn filled(gpu: &Gpu, format: Format, levels: &[Level<'_>]) -> Result<Arc<Image>> {
    let Some(first) = levels.first().filter(|_| levels.iter().all(Level::is_whole)) else { return Err(missing()) };
    let usage = ImageUsageFlags::SAMPLED | ImageUsageFlags::TRANSFER_DST;
    let image = Image::new(&gpu.device, &ImageRequest { mips: levels.len() as u32, ..ImageRequest::new(first.size, format, usage) })?;
    gpu.load(|context| {
        for (mip, level) in (0..).zip(levels) {
            context.upload(&image, Place { mip, ..Place::default() }, level.size, level.pixels, level.size[0] as usize * 4);
        }
        context.ready_for(&image, Use::Look);
    })?;
    Ok(image)
}

/// A texture of one level that [`fill`] puts pixels into again and again.
pub fn fillable(gpu: &Gpu, format: Format, size: [u32; 2]) -> Result<Arc<Image>> {
    texture(gpu, TextureRequest { size, format, samples: 1, bind: ImageUsageFlags::SAMPLED })
}

/// Put pixels into all of a texture.  Only for the thread that draws.
pub fn fill(gpu: &Gpu, texture: &Arc<Image>, level: Level<'_>) -> Result<()> {
    if !level.is_whole() {
        return Err(missing());
    }
    gpu.context.upload(texture, Place::default(), level.size, level.pixels, level.size[0] as usize * 4);
    Ok(())
}

/// Copy all of a texture into another one of the same size and format.  Only for
/// the thread that draws.
pub fn copy_all(gpu: &Gpu, from: &Arc<Image>, into: &Arc<Image>) {
    gpu.context.copy(from, Place::default(), into, Place::default(), from.size());
}

/// Distances and marks of a target.
pub fn depth(gpu: &Gpu, size: [u32; 2], samples: u32) -> Result<View> {
    let format = marks_format(gpu);
    let image = texture(gpu, TextureRequest { size, format, samples, bind: ImageUsageFlags::DEPTH_STENCIL_ATTACHMENT })?;
    View::new(&image, &ViewRequest::target(format, 0, 0))
}

/// A view to draw to a texture through.  How many samples it has the texture
/// says itself.
pub fn target_view(_: &Gpu, texture: &Arc<Image>, format: Format, _samples: u32) -> Result<View> {
    View::new(texture, &ViewRequest::target(format, 0, 0))
}

/// A view to read one slice of a texture through, as an array of one.  Only
/// the first `mips` levels are visible.
pub fn slice_view(_: &Gpu, texture: &Arc<Image>, format: Format, slice: u32, mips: u32) -> Result<View> {
    View::new(texture, &ViewRequest::slice(format, slice, mips))
}

/// A view to read a texture of the compositor's own through.
pub fn plain_view(_: &Gpu, texture: &Arc<Image>, format: Format) -> Result<View> {
    View::new(texture, &ViewRequest::plain(texture, format))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gpu::AdapterChoice;
    use crate::renderer::backend::{hand_over, TO_DRAW_AND_LOOK};

    fn software() -> Gpu {
        Gpu::new(AdapterChoice::Software, true).expect("the software renderer")
    }

    /// The first pixel of an image, by way of a target.
    fn shown(tools: &Tools, image: &Arc<Image>, target: &Arc<Image>) -> [u8; 4] {
        let gpu = &tools.gpu;
        let [into, from] = [target, image].map(|image| plain_view(gpu, image, RGBA8_SRGB).expect("a view"));
        tools.begin();
        tools.target(Some(&into), None, [0.0, 0.0, 8.0, 8.0]);
        // `cbuffer Final`: from, into, paint, texels.
        tools.constants(&[[0.0, 0.0, 1.0, 1.0], [0.0, 0.0, 0.125, 0.125], [0.0; 4], [4.0, 4.0, 0.0, 0.0f32]]).expect("constants");
        tools.programs(Program::FullVs, Program::CopyPs, Mix::Replace, Depth::Ignored);
        tools.image(&from);
        tools.draw(3);
        tools.no_target();
        gpu.context.read(target, Place::default(), [1, 1]).expect("a pixel").try_into().expect("four bytes")
    }

    /// Models and backgrounds are loaded while pictures are drawn.
    #[test]
    fn loading_and_drawing_dont_come_between_each_other() {
        let gpu = software();
        let tools = Tools::new(&gpu, &Compiled::get().expect("the programs")).expect("the tools");
        let target = texture(&gpu, TextureRequest { size: [8, 8], format: RGBA8_SRGB, samples: 1, bind: TO_DRAW_AND_LOOK }).expect("a texture");
        let loaded: Vec<_> = std::thread::scope(|scope| {
            let loaders: Vec<_> = (0..4u8)
                .map(|n| {
                    let gpu = &gpu;
                    scope.spawn(move || {
                        let of = |color: u8, texels: usize| [color, n, 0, 255].repeat(texels);
                        let one = |i: u8| {
                            // What goes wrong here is told here.
                            assert!(gpu.load(|context| context.fail(missing())).is_err());
                            let (large, small) = (of(i, 16), of(i + 100, 4));
                            let levels = [Level { size: [4, 4], pixels: &large }, Level { size: [2, 2], pixels: &small }];
                            filled(gpu, RGBA8_SRGB, &levels).expect("it is loaded")
                        };
                        (0..20).map(one).collect::<Vec<_>>()
                    })
                })
                .collect();
            for _ in 0..200 {
                gpu.context.fill(&target, [1.0; 4]);
                hand_over(&gpu).expect("nobody else's mistakes come out here");
            }
            loaders.into_iter().map(|loader| loader.join().expect("it loads")).collect()
        });
        for (n, images) in loaded.iter().enumerate() {
            for (i, image) in images.iter().enumerate() {
                assert_eq!((image.size(), image.request().mips), ([4, 4], 2));
                assert_eq!(shown(&tools, image, &target), [i as u8, n as u8, 0, 255], "picture {i} of thread {n}");
            }
        }
        assert_eq!(gpu.device.instance().complaints().unwrap_or_default(), Vec::<String>::new());
    }

    #[test]
    fn what_isnt_whole_is_refused() {
        let gpu = software();
        let pixels = [0; 64];
        assert!(filled(&gpu, RGBA8_SRGB, &[]).is_err());
        assert!(filled(&gpu, RGBA8_SRGB, &[Level { size: [4, 5], pixels: &pixels }]).is_err());
        assert!(filled(&gpu, RGBA8_SRGB, &[Level { size: [0, 4], pixels: &[] }]).is_err());
        let texture = fillable(&gpu, RGBA8_SRGB, [4, 4]).expect("a texture");
        assert!(fill(&gpu, &texture, Level { size: [4, 4], pixels: &pixels[1..] }).is_err());
        fill(&gpu, &texture, Level { size: [4, 4], pixels: &pixels }).expect("it fits");
        hand_over(&gpu).expect("it goes to the card");
        assert!(Mesh::new::<[f32; 2]>(&gpu, &[], None).expect("nothing is no mistake").is_none());
    }

    /// Each layout is as long as its vertices are, and has no gaps.
    #[test]
    fn vertices_are_described_as_they_are() {
        for (_, layout) in VERTEX_PROGRAMS {
            let Some(Vertices { stride, parts }) = layout.parts() else { continue };
            let end = parts.iter().fold(0, |at, (format, offset)| {
                assert_eq!(at, *offset, "{layout:?}");
                at + if *format == F::R32G32_SFLOAT { 8 } else { 12 }
            });
            assert_eq!(end, stride, "{layout:?}");
        }
        assert_eq!(Layout::Lens.parts().map(|v| v.stride as usize), Some(size_of::<crate::lens::LensVertex>()));
    }
}
