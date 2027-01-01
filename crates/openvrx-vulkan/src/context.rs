//! Drawing, copying and handing it to the card.
//!
//! A [`Context`] is used like Direct3D's immediate context: say what to draw to
//! and what with, draw, and [flush](Context::flush) at the end.  It keeps what
//! was used until the card is done with it, brings images into the state that
//! each step needs, and takes shared images back from the other processes
//! before they are used and gives them back with the flush.
//!
//! Nothing is reported while things are drawn: the first thing that goes wrong
//! is remembered, and [`Context::flush`] returns it.
//!
//! Pixels come back with [`Context::read`], which waits, or into a [`Reading`],
//! which is looked at when it is there.
//!
//! One thread at a time draws.  The calls can come from any thread, but two that
//! draw at once would get their targets and images mixed up.

use std::any::Any;
use std::collections::VecDeque;
use std::ops::Range;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use ash::vk;

use crate::buffer::{Buffer, Reach};
use crate::clock::Clock;
use crate::device::Device;
use crate::error::{Error, Result, Tried};
use crate::formats;
use crate::image::{Image, ImageRequest, State, Use, View, ViewRequest};
use crate::program::{Places, Program, ProgramRequest, Sampler, TargetKind, CONSTANTS, FIRST_IMAGE, FIRST_SAMPLER, IMAGES, SAMPLERS};

/// Most bytes of a set of constants.  Programs always see that many, with zeros
/// after what was given.
pub const MOST_CONSTANTS: usize = 512;
/// Bytes that are allocated at once for constants and small uploads.
const CHUNK: usize = 1 << 18;
/// Sets of bindings that are allocated at once.
const SETS: u32 = 128;
/// How long the card may take for something that is waited for.
const PATIENCE: Duration = Duration::from_secs(10);

/// Semaphores around the work that is handed over.
#[derive(Debug, Clone, Copy, Default)]
pub struct Submit<'a> {
    /// The card waits for these before the given steps, such as for a display to
    /// let go of an image before it is drawn to
    /// (`PipelineStageFlags::COLOR_ATTACHMENT_OUTPUT`).
    pub wait: &'a [(vk::Semaphore, vk::PipelineStageFlags)],
    /// These are signalled when all of it is done.
    pub signal: &'a [vk::Semaphore],
}

/// Pixels on their way back from the card, for whoever can't wait for them.  It
/// can be used again and again.
pub struct Reading {
    device: Arc<Device>,
    buffer: Option<Arc<Buffer>>,
    /// Bytes that were asked for.
    size: usize,
    /// The context that was asked, and the number of that work.
    asked: Option<(usize, u64)>,
}

impl Reading {
    /// Nothing was asked for yet.
    pub fn new(device: &Arc<Device>) -> Self {
        Self { device: Arc::clone(device), buffer: None, size: 0, asked: None }
    }

    /// The pixels, row after row without gaps, once the card has written them.
    /// The context is the one that [`Context::read_later`] was called of.  If the
    /// work was dropped because something in it went wrong, they are whatever
    /// was there.
    pub fn pixels(&self, context: &Context) -> Option<&[u8]> {
        // SAFETY: the card has finished, and gets the buffer again only from
        // `read_later`, which needs this to be borrowed by nobody.
        self.buffer.as_ref().filter(|_| self.is_there(context)).map(|buffer| unsafe { &buffer.read()[..self.size] })
    }

    /// The same for whoever reads them later or on another thread.  The next
    /// reading takes other memory while somebody has this.
    pub fn written(&self, context: &Context) -> Option<Written> {
        let buffer = self.buffer.as_ref().filter(|_| self.is_there(context))?;
        Some(Written { buffer: Arc::clone(buffer), size: self.size })
    }

    fn is_there(&self, context: &Context) -> bool {
        self.asked.is_some_and(|(asked, work)| asked == context.address() && context.submitted() >= work && context.done() >= work)
    }
}

/// Pixels that have come back from the card ([`Reading::written`]).
pub struct Written {
    buffer: Arc<Buffer>,
    size: usize,
}

impl Written {
    /// They, row after row without gaps.
    pub fn bytes(&self) -> &[u8] {
        // SAFETY: the card had finished when this was made, and `read_later` gives
        // it no buffer that somebody else holds.
        unsafe { &self.buffer.read()[..self.size] }
    }
}

/// A place in an image.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Place {
    /// The slice.
    pub layer: u32,
    /// The mip level.
    pub mip: u32,
    /// Pixels from the left and from the top.
    pub at: [u32; 2],
}

impl Place {
    /// The corner of the first level of a slice.
    pub fn layer(layer: u32) -> Self {
        Self { layer, ..Self::default() }
    }

    fn part(self, aspect_mask: vk::ImageAspectFlags) -> vk::ImageSubresourceLayers {
        vk::ImageSubresourceLayers { aspect_mask, mip_level: self.mip, base_array_layer: self.layer, layer_count: 1 }
    }

    fn offset(self) -> vk::Offset3D {
        vk::Offset3D { x: self.at[0] as i32, y: self.at[1] as i32, z: 0 }
    }

    /// Whether a rectangle that begins here lies within the image.
    fn holds(self, image: &Image, size: [u32; 2]) -> bool {
        let request = image.request();
        let side = |n: usize| (request.size[n] >> self.mip.min(31)).max(1);
        self.layer < request.layers
            && self.mip < request.mips
            && (0..2).all(|n| size[n] > 0 && self.at[n].checked_add(size[n]).is_some_and(|end| end <= side(n)))
    }
}

type Kept = Arc<dyn Any + Send + Sync>;

/// Work for the card with everything it uses.
struct Batch {
    pool: vk::CommandPool,
    commands: vk::CommandBuffer,
    fence: vk::Fence,
    /// Everybody who waits for the fence holds this too: meanwhile it can be
    /// neither used again nor destroyed.
    awaited: Arc<()>,
    sets: Vec<vk::DescriptorPool>,
    /// Sets that were taken of the last pool.
    taken: u32,
    /// Memory for constants and uploads, and how much of the last one is used.
    chunks: Vec<Arc<Buffer>>,
    used: usize,
    kept: Vec<Kept>,
    /// Shared images that were taken back.
    borrowed: Vec<Arc<Image>>,
    /// Every image this work uses, and what it was like before.
    before: Vec<(Arc<Image>, State)>,
    number: u64,
}

/// One set of constants.
struct Constants {
    data: [u8; MOST_CONSTANTS],
    /// Where the card finds it, within the current work.
    placed: Option<(vk::Buffer, u64)>,
}

/// Where the next things are drawn.
#[derive(Default, Clone)]
struct Target {
    color: Option<View>,
    depth: Option<View>,
}

#[derive(Default)]
struct Recorder {
    current: Option<Batch>,
    /// Handed over, in this order.
    running: VecDeque<Batch>,
    free: Vec<Batch>,
    /// Number of the last work handed over.
    submitted: u64,
    failed: Option<Error>,
    /// What the next work that is handed over waits for, and what it signals.
    waits: Vec<(vk::Semaphore, vk::PipelineStageFlags)>,
    signals: Vec<vk::Semaphore>,

    target: Target,
    area: [f32; 4],
    /// Left, top, right and bottom of what may be drawn; all of the target if
    /// there is none.
    clip: Option<[u32; 4]>,
    /// The target is to be filled with this before anything is drawn.
    clear_color: Option<[f32; 4]>,
    clear_depth: bool,
    program: Option<Arc<Program>>,
    constants: [Constants; CONSTANTS],
    images: [Option<View>; IMAGES],
    samplers: [Option<Arc<Sampler>>; SAMPLERS],

    /// Between `vkCmdBeginRendering` and `vkCmdEndRendering`.
    drawing: bool,
    /// What the command buffer has already been told: the program for targets of
    /// this kind, and so on.
    bound_program: Option<TargetKind>,
    bound_things: bool,
    bound_area: bool,
}

impl Default for Constants {
    fn default() -> Self {
        Self { data: [0; MOST_CONSTANTS], placed: None }
    }
}

/// What draws.  See the [module](self).
pub struct Context {
    device: Arc<Device>,
    places: Arc<Places>,
    /// Stand where a program looks at an image and there is none: a plain one
    /// and an array, both transparent black, as Direct3D has it.
    nothing: Option<[View; 2]>,
    plain_sampler: Arc<Sampler>,
    recorder: Mutex<Recorder>,
}

impl Context {
    /// Make one.
    pub fn new(device: &Arc<Device>) -> Result<Arc<Self>> {
        use crate::program::{Edge, SamplerRequest};
        let mut context = Self {
            device: Arc::clone(device),
            places: Places::new(device)?,
            nothing: None,
            plain_sampler: Sampler::new(device, SamplerRequest { across: Edge::Same, down: Edge::Same, anisotropy: 1 })?,
            recorder: Mutex::default(),
        };
        if device.can_draw() {
            let usage = vk::ImageUsageFlags::SAMPLED | vk::ImageUsageFlags::TRANSFER_DST;
            let image = Image::new(device, &ImageRequest::new([1, 1], vk::Format::R8G8B8A8_UNORM, usage))?;
            device.name(image.raw(), "no image");
            context.fill(&image, [0.0; 4]);
            let view = |array| View::new(&image, &ViewRequest { array, ..ViewRequest::plain(&image, vk::Format::R8G8B8A8_UNORM) });
            context.nothing = Some([view(false)?, view(true)?]);
        }
        Ok(Arc::new(context))
    }

    /// Its device.
    pub fn device(&self) -> &Arc<Device> {
        &self.device
    }

    fn recorder(&self) -> MutexGuard<'_, Recorder> {
        self.recorder.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Do something with the current work, and remember when it fails.
    fn record(&self, what: impl FnOnce(&mut Recorder, &Self) -> Result<()>) {
        let mut recorder = self.recorder();
        if recorder.failed.is_some() {
            return;
        }
        if let Err(error) = recorder.start(&self.device).and_then(|()| what(&mut recorder, self)) {
            recorder.failed = Some(error);
        }
    }

    /// Make a program that this context can draw with.
    pub fn program(&self, request: ProgramRequest<'_>) -> Arc<Program> {
        Program::new(&self.places, request)
    }

    // ----- what to draw with ---------------------------------------------

    /// Forget targets, programs, images and constants.  Others may have used the
    /// context meanwhile.
    pub fn reset(&self) {
        self.record(|recorder, context| {
            recorder.settle(context)?;
            recorder.forget_choices();
            Ok(())
        });
    }

    /// Draw to these from now on, into the rectangle x, y, width, height.
    pub fn target(&self, color: Option<&View>, depth: Option<&View>, area: [f32; 4]) {
        self.record(|recorder, context| {
            let same = |a: &Option<View>, b: Option<&View>| match (a, b) {
                (Some(a), Some(b)) => a.is(b),
                (None, None) => true,
                _ => false,
            };
            if !same(&recorder.target.color, color) || !same(&recorder.target.depth, depth) {
                recorder.settle(context)?;
                recorder.target = Target { color: color.cloned(), depth: depth.cloned() };
                recorder.unbind_targets();
            }
            recorder.area = area;
            recorder.clip = None;
            recorder.bound_area = false;
            Ok(())
        });
    }

    /// Draw only within this part of the target from now on: left, top, right and
    /// bottom in pixels.  Clearing doesn't care.  The next target has none.
    pub fn clip(&self, part: Option<[u32; 4]>) {
        self.record(|recorder, _| {
            if recorder.clip != part {
                recorder.clip = part;
                recorder.bound_area = false;
            }
            Ok(())
        });
    }

    /// Draw nowhere.
    pub fn no_target(&self) {
        self.target(None, None, [0.0; 4]);
    }

    /// Fill what a view shows with a colour, in linear light when the view
    /// encodes it.
    pub fn clear(&self, view: &View, color: [f32; 4]) {
        self.record(|recorder, context| recorder.clear(context, view, Some(color)));
    }

    /// Forget distances and marks.
    pub fn clear_depth(&self, view: &View) {
        self.record(|recorder, context| recorder.clear(context, view, None));
    }

    /// Draw with this program from now on.
    pub fn use_program(&self, program: &Arc<Program>) {
        self.record(|recorder, _| {
            if !recorder.program.as_ref().is_some_and(|known| Arc::ptr_eq(known, program)) {
                recorder.program = Some(Arc::clone(program));
                recorder.bound_program = None;
                // It may use other things.
                recorder.bound_things = false;
            }
            Ok(())
        });
    }

    /// Set constants (`b0` or `b1`) for what is drawn from now on.
    pub fn constants<T: Copy>(&self, slot: usize, value: &T) {
        const { assert!(size_of::<T>() <= MOST_CONSTANTS) };
        self.record(|recorder, _| {
            let constants = &mut recorder.constants[slot];
            constants.data = [0; MOST_CONSTANTS];
            // SAFETY: the array has room for a `T`, whose bytes only the card
            // will look at.
            unsafe { std::ptr::copy_nonoverlapping(std::ptr::from_ref(value).cast::<u8>(), constants.data.as_mut_ptr(), size_of::<T>()) };
            constants.placed = None;
            recorder.bound_things = false;
            Ok(())
        });
    }

    /// Look at an image (`t0` to `t3`) from now on, or at none.  One that is the
    /// target counts as none.
    pub fn image(&self, slot: usize, view: Option<&View>) {
        self.record(|recorder, _| {
            recorder.images[slot] = view.filter(|view| !recorder.target.has(view.image())).cloned();
            recorder.bound_things = false;
            Ok(())
        });
    }

    /// How images are looked at (`s0` or `s1`) from now on.
    pub fn sampler(&self, slot: usize, sampler: &Arc<Sampler>) {
        self.record(|recorder, _| {
            recorder.samplers[slot] = Some(Arc::clone(sampler));
            recorder.bound_things = false;
            Ok(())
        });
    }

    // ----- drawing --------------------------------------------------------

    /// Draw `count` vertices that the program makes up, `rows` times.
    pub fn draw(&self, count: u32, rows: u32) {
        self.record(|recorder, context| {
            if let Some(commands) = recorder.ready(context)? {
                // SAFETY: `ready` has set everything the program needs.
                unsafe { context.device.raw().cmd_draw(commands, count, rows, 0, 0) };
            }
            Ok(())
        });
    }

    /// Draw the first `count` vertices of a buffer, or as many as its indices
    /// (`u32`) name.
    pub fn draw_vertices(&self, vertices: &Arc<Buffer>, indices: Option<&Arc<Buffer>>, count: u32) {
        self.record(|recorder, context| {
            let stride = recorder.program.as_ref().map_or(0, |program| program.stride()) as usize;
            let enough = match indices {
                Some(indices) => count as usize * size_of::<u32>() <= indices.size(),
                None => count as usize * stride <= vertices.size(),
            };
            if !enough {
                return Err(Error::refused(format!("a mesh has fewer than the {count} vertices or indices that are to be drawn")));
            }
            let Some(commands) = recorder.ready(context)? else { return Ok(()) };
            let calls = context.device.raw();
            // SAFETY: `ready` has set everything else the program needs, and the
            // buffers are kept.
            unsafe {
                calls.cmd_bind_vertex_buffers(commands, 0, &[vertices.raw()], &[0]);
                match indices {
                    Some(indices) => {
                        calls.cmd_bind_index_buffer(commands, indices.raw(), 0, vk::IndexType::UINT32);
                        calls.cmd_draw_indexed(commands, count, 1, 0, 0, 0);
                    }
                    None => calls.cmd_draw(commands, count, 1, 0, 0),
                }
            }
            recorder.keep(Arc::clone(vertices) as Kept);
            if let Some(indices) = indices {
                recorder.keep(Arc::clone(indices) as Kept);
            }
            Ok(())
        });
    }

    /// Draw the triangles of some of the indices (`u32`), which count from
    /// `first_vertex` on: several meshes can lie in the same buffers one after the
    /// other.
    pub fn draw_part(&self, vertices: &Arc<Buffer>, first_vertex: u32, indices: &Arc<Buffer>, part: Range<u32>) {
        self.record(|recorder, context| {
            let stride = recorder.program.as_ref().map_or(0, |program| program.stride()) as usize;
            let there = part.end as usize * size_of::<u32>() <= indices.size() && first_vertex as usize * stride < vertices.size();
            let Some(first_vertex) = i32::try_from(first_vertex).ok().filter(|_| there) else {
                return Err(Error::refused(format!("a buffer has no mesh with the indices {part:?} from vertex {first_vertex} on")));
            };
            let Some(commands) = recorder.ready(context)? else { return Ok(()) };
            let calls = context.device.raw();
            // SAFETY: `ready` has set everything else the program needs, and the
            // buffers are kept.
            unsafe {
                calls.cmd_bind_vertex_buffers(commands, 0, &[vertices.raw()], &[0]);
                calls.cmd_bind_index_buffer(commands, indices.raw(), 0, vk::IndexType::UINT32);
                calls.cmd_draw_indexed(commands, part.len() as u32, 1, part.start, first_vertex, 0);
            }
            recorder.keep(Arc::clone(vertices) as Kept);
            recorder.keep(Arc::clone(indices) as Kept);
            Ok(())
        });
    }

    // ----- copying --------------------------------------------------------

    /// Fill all of an image with numbers as they are: nothing is encoded.  An
    /// image of distances gets the first one.
    pub fn fill(&self, image: &Arc<Image>, value: [f32; 4]) {
        self.record(|recorder, context| {
            let commands = recorder.prepare(context, &[(image, Use::CopyTo)])?;
            let (calls, whole) = (context.device.raw(), [image.whole()]);
            let layout = Use::CopyTo.layout();
            // SAFETY: the image is ready to be written, and is kept.
            unsafe {
                if formats::is_depth(image.request().format) {
                    let value = vk::ClearDepthStencilValue { depth: value[0], stencil: 0 };
                    calls.cmd_clear_depth_stencil_image(commands, image.raw(), layout, &value, &whole);
                } else {
                    calls.cmd_clear_color_image(commands, image.raw(), layout, &vk::ClearColorValue { float32: value }, &whole);
                }
            }
            Ok(())
        });
    }

    /// Copy a rectangle.  Both images need formats of the same size; nothing is
    /// converted.
    pub fn copy(&self, from: &Arc<Image>, there: Place, into: &Arc<Image>, here: Place, size: [u32; 2]) {
        self.record(|recorder, context| {
            if !there.holds(from, size) || !here.holds(into, size) || Arc::ptr_eq(from, into) {
                return Err(Error::refused(format!("{size:?} pixels can't be copied from {there:?} of {from:?} to {here:?} of {into:?}")));
            }
            let commands = recorder.prepare(context, &[(from, Use::CopyFrom), (into, Use::CopyTo)])?;
            let region = vk::ImageCopy {
                src_subresource: there.part(formats::aspects(from.request().format)),
                src_offset: there.offset(),
                dst_subresource: here.part(formats::aspects(into.request().format)),
                dst_offset: here.offset(),
                extent: vk::Extent3D { width: size[0], height: size[1], depth: 1 },
            };
            let (reading, writing) = (Use::CopyFrom.layout(), Use::CopyTo.layout());
            // SAFETY: both images are ready, have these rectangles, and are kept.
            unsafe { context.device.raw().cmd_copy_image(commands, from.raw(), reading, into.raw(), writing, &[region]) };
            Ok(())
        });
    }

    /// Make one sample per pixel of several.  Both images have the same size and
    /// the same format, whose gamma is undone meanwhile.
    pub fn resolve(&self, from: &Arc<Image>, into: &Arc<Image>) {
        self.record(|recorder, context| {
            if from.size() != into.size() || from.request().format != into.request().format {
                return Err(Error::refused(format!("{from:?} can't be resolved to {into:?}")));
            }
            let commands = recorder.prepare(context, &[(from, Use::CopyFrom), (into, Use::CopyTo)])?;
            let part = Place::default().part(vk::ImageAspectFlags::COLOR);
            let [width, height] = from.size();
            let region = vk::ImageResolve {
                src_subresource: part,
                dst_subresource: part,
                extent: vk::Extent3D { width, height, depth: 1 },
                ..Default::default()
            };
            let (reading, writing) = (Use::CopyFrom.layout(), Use::CopyTo.layout());
            // SAFETY: as in `copy`.
            unsafe { context.device.raw().cmd_resolve_image(commands, from.raw(), reading, into.raw(), writing, &[region]) };
            Ok(())
        });
    }

    /// Make the smaller levels from the first one, for every slice.  The gamma
    /// is undone meanwhile only if the image itself (not just a view of it) has a
    /// format that says so.
    pub fn make_mips(&self, image: &Arc<Image>) {
        self.record(|recorder, context| {
            let request = *image.request();
            if request.mips == 1 {
                return Ok(());
            }
            let commands = recorder.prepare(context, &[(image, Use::CopyTo)])?;
            let calls = context.device.raw();
            let corner = |mip: u32| vk::Offset3D {
                x: (request.size[0] >> mip).max(1) as i32,
                y: (request.size[1] >> mip).max(1) as i32,
                z: 1,
            };
            let part = |mip_level| vk::ImageSubresourceLayers {
                aspect_mask: vk::ImageAspectFlags::COLOR,
                mip_level,
                base_array_layer: 0,
                layer_count: request.layers,
            };
            // One level after the other is written and then read; at the end all
            // lie the same way again.
            let step = |mip: u32, from: Use, to: Use| {
                let (before, after) = (from.touches(), to.touches());
                let barrier = vk::ImageMemoryBarrier::default()
                    .src_access_mask(before.1)
                    .dst_access_mask(after.1)
                    .old_layout(from.layout())
                    .new_layout(to.layout())
                    .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                    .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                    .image(image.raw())
                    .subresource_range(vk::ImageSubresourceRange { base_mip_level: mip, level_count: 1, ..image.whole() });
                // SAFETY: the image is kept and has this level.
                unsafe { calls.cmd_pipeline_barrier(commands, before.0, after.0, vk::DependencyFlags::empty(), &[], &[], &[barrier]) };
            };
            for mip in 1..request.mips {
                step(mip - 1, Use::CopyTo, Use::CopyFrom);
                let region = vk::ImageBlit {
                    src_subresource: part(mip - 1),
                    src_offsets: [vk::Offset3D::default(), corner(mip - 1)],
                    dst_subresource: part(mip),
                    dst_offsets: [vk::Offset3D::default(), corner(mip)],
                };
                let (reading, writing) = (Use::CopyFrom.layout(), Use::CopyTo.layout());
                // SAFETY: as above; both levels were made ready.
                unsafe { calls.cmd_blit_image(commands, image.raw(), reading, image.raw(), writing, &[region], vk::Filter::LINEAR) };
                step(mip - 1, Use::CopyFrom, Use::CopyTo);
            }
            Ok(())
        });
    }

    /// Put pixels into an image.  `row` is the number of bytes from one row to
    /// the next.
    pub fn upload(&self, image: &Arc<Image>, place: Place, size: [u32; 2], pixels: &[u8], row: usize) {
        self.record(|recorder, context| {
            let request = image.request();
            let bytes = formats::bytes(request.format).ok_or_else(|| Error::refused(format!("pixels in {:?} can't be uploaded", request.format)))? as usize;
            let (width, height) = (size[0] as usize * bytes, size[1] as usize);
            if !place.holds(image, size) || row < width || pixels.len() < row * (height - 1) + width {
                return Err(Error::refused(format!("{} bytes in rows of {row} aren't {size:?} pixels for {place:?} of {image:?}", pixels.len())));
            }
            let (buffer, at) = recorder.space(&context.device, width * height, bytes.max(4))?;
            for (n, line) in pixels.chunks(row).take(height).enumerate() {
                // SAFETY: this part of the buffer was just set aside, and the
                // card doesn't look at it before the flush.
                unsafe { buffer.write(at + n * width, &line[..width]) };
            }
            let commands = recorder.prepare(context, &[(image, Use::CopyTo)])?;
            let region = vk::BufferImageCopy {
                buffer_offset: at as u64,
                image_subresource: place.part(formats::aspects(request.format)),
                image_offset: place.offset(),
                image_extent: vk::Extent3D { width: size[0], height: size[1], depth: 1 },
                ..Default::default()
            };
            // SAFETY: the buffer holds that many pixels, and both are kept.
            unsafe { context.device.raw().cmd_copy_buffer_to_image(commands, buffer.raw(), image.raw(), Use::CopyTo.layout(), &[region]) };
            Ok(())
        });
    }

    /// Read pixels back, row after row without gaps.  Hands over everything so
    /// far and waits for it.
    pub fn read(&self, image: &Arc<Image>, place: Place, size: [u32; 2]) -> Result<Vec<u8>> {
        let format = image.request().format;
        let bytes = formats::bytes(format).ok_or_else(|| Error::refused(format!("pixels in {format:?} can't be read")))? as usize;
        if !place.holds(image, size) {
            return Err(Error::refused(format!("{image:?} has no {size:?} pixels at {place:?}")));
        }
        let bytes = size[0] as usize * size[1] as usize * bytes;
        let buffer = Arc::new(Buffer::new(&self.device, bytes, vk::BufferUsageFlags::TRANSFER_DST, Reach::FromCard)?);
        self.copy_back(image, place, size, &buffer);
        self.finish()?;
        // SAFETY: the card has finished.
        Ok(unsafe { buffer.read() }.to_vec())
    }

    /// Have the pixels read back with the next flush.  [`Reading::pixels`] has
    /// them once the card is done with that.  Whatever it had before is gone.
    pub fn read_later(&self, image: &Arc<Image>, place: Place, size: [u32; 2], into: &mut Reading) -> Result<()> {
        into.asked = None;
        let format = image.request().format;
        let bytes = formats::bytes(format).ok_or_else(|| Error::refused(format!("pixels in {format:?} can't be read")))? as usize;
        if !place.holds(image, size) {
            return Err(Error::refused(format!("{image:?} has no {size:?} pixels at {place:?}")));
        }
        into.size = size[0] as usize * size[1] as usize * bytes;
        // One that the card may still write to belongs to that work.
        let reused = into.buffer.take().filter(|buffer| buffer.size() >= into.size && Arc::strong_count(buffer) == 1);
        let buffer = match reused {
            Some(buffer) => buffer,
            None => Arc::new(Buffer::new(&into.device, into.size, vk::BufferUsageFlags::TRANSFER_DST, Reach::FromCard)?),
        };
        self.copy_back(image, place, size, &buffer);
        into.buffer = Some(buffer);
        into.asked = Some((self.address(), self.submitted() + 1));
        Ok(())
    }

    /// Tells it from others.
    fn address(&self) -> usize {
        std::ptr::from_ref(self) as usize
    }

    fn copy_back(&self, image: &Arc<Image>, place: Place, size: [u32; 2], buffer: &Arc<Buffer>) {
        let format = image.request().format;
        self.record(|recorder, context| {
            let commands = recorder.prepare(context, &[(image, Use::CopyFrom)])?;
            let region = vk::BufferImageCopy {
                image_subresource: place.part(formats::aspects(format)),
                image_offset: place.offset(),
                image_extent: vk::Extent3D { width: size[0], height: size[1], depth: 1 },
                ..Default::default()
            };
            let seen = vk::BufferMemoryBarrier::default()
                .src_access_mask(vk::AccessFlags::TRANSFER_WRITE)
                .dst_access_mask(vk::AccessFlags::HOST_READ)
                .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                .buffer(buffer.raw())
                .size(vk::WHOLE_SIZE);
            let calls = context.device.raw();
            // SAFETY: the buffer has room for these pixels, and both are kept.
            unsafe {
                calls.cmd_copy_image_to_buffer(commands, image.raw(), Use::CopyFrom.layout(), buffer.raw(), &[region]);
                let (before, after) = (vk::PipelineStageFlags::TRANSFER, vk::PipelineStageFlags::HOST);
                calls.cmd_pipeline_barrier(commands, before, after, vk::DependencyFlags::empty(), &[], &[seen], &[]);
            }
            recorder.keep(Arc::clone(buffer) as Kept);
            Ok(())
        });
    }

    // ----- images of others ----------------------------------------------

    /// Bring an image into the state for something this crate doesn't do, such
    /// as showing it on a display ([`Use::Present`]) or work of the program it
    /// belongs to.  Takes effect with the next flush.  A shared image is the
    /// caller's until [`Context::give_back`].
    pub fn ready_for(&self, image: &Arc<Image>, used: Use) {
        self.record(|recorder, context| {
            recorder.prepare(context, &[(image, used)])?;
            if let Some(batch) = &mut recorder.current {
                batch.borrowed.retain(|borrowed| !Arc::ptr_eq(borrowed, image));
            }
            Ok(())
        });
    }

    /// Give a shared image back to the other processes with the next flush.  It
    /// was last used like this.
    pub fn give_back(&self, image: &Arc<Image>, used: Use) {
        self.record(|recorder, _| {
            image.left_as(used);
            let state = *image.state();
            recorder.remember(image, state);
            recorder.borrow(image);
            recorder.keep(Arc::clone(image) as Kept);
            Ok(())
        });
    }

    /// Have the card write down the time when it has done everything so far.
    pub fn stamp(&self, clock: &Arc<Clock>, stamp: u32) {
        self.record(|recorder, context| {
            recorder.settle(context)?;
            let commands = recorder.commands()?;
            clock.write(commands, stamp)?;
            recorder.keep(Arc::clone(clock) as Kept);
            Ok(())
        });
    }

    /// Record something this crate doesn't do.  Nothing is being drawn while
    /// `what` runs.  Images it uses go through [`Context::ready_for`] before.
    ///
    /// # Safety
    /// `what` only records commands that are valid there, and what they use
    /// stays until the work is done.
    pub unsafe fn with_commands(&self, what: impl FnOnce(&ash::Device, vk::CommandBuffer)) {
        self.record(|recorder, context| {
            recorder.settle(context)?;
            what(context.device.raw(), recorder.commands()?);
            // It may have told the command buffer anything.
            recorder.forget_bound();
            Ok(())
        });
    }

    // ----- handing over ---------------------------------------------------

    /// Something else went wrong that belongs to this work: the next flush drops
    /// it and returns this, unless something went wrong before.
    pub fn fail(&self, error: Error) {
        self.record(|_, _| Err(error));
    }

    /// Hand everything so far to the card.  Returns its number, which
    /// [`Context::done`] reaches when the card has finished it; without any new
    /// work that is the last one's.  Returns the first thing that went wrong
    /// since the last flush, and drops all of that work.
    pub fn flush(&self) -> Result<u64> {
        self.flush_with(Submit::default())
    }

    /// The same with semaphores around it.
    pub fn flush_with(&self, submit: Submit<'_>) -> Result<u64> {
        let mut recorder = self.recorder();
        if !submit.wait.is_empty() || !submit.signal.is_empty() {
            // Then there has to be something to hand over.
            if let Err(error) = recorder.start(&self.device) {
                recorder.failed.get_or_insert(error);
            }
        }
        let result = recorder.hand_over(self, submit);
        if result.is_err() {
            recorder.abandon(&self.device);
        }
        result
    }

    /// Put semaphores around the next work that is handed over, whoever flushes
    /// it: a display's, for example, whose image is drawn to in the middle of
    /// other things.  If that work is dropped because something in it went wrong,
    /// what is waited for is waited for by the work after it, and nothing is
    /// signalled.
    pub fn around_next(&self, submit: Submit<'_>) {
        {
            // Also when something has gone wrong already: whoever calls this
            // doesn't know, and won't say it again.
            let mut recorder = self.recorder();
            recorder.waits.extend_from_slice(submit.wait);
            recorder.signals.extend_from_slice(submit.signal);
        }
        // There has to be something to hand over.
        self.record(|_, _| Ok(()));
    }

    /// These semaphores are about to go: no later work may wait for them or signal
    /// them.
    pub fn forget(&self, semaphores: &[vk::Semaphore]) {
        let mut recorder = self.recorder();
        recorder.waits.retain(|(semaphore, _)| !semaphores.contains(semaphore));
        recorder.signals.retain(|semaphore| !semaphores.contains(semaphore));
    }

    /// Number of the last work handed over.
    pub fn submitted(&self) -> u64 {
        self.recorder().submitted
    }

    /// Number up to which the card has finished.
    pub fn done(&self) -> u64 {
        let mut recorder = self.recorder();
        recorder.collect(&self.device);
        recorder.running.front().map_or(recorder.submitted, |batch| batch.number - 1)
    }

    /// Wait until the card has finished work, or for `longest`.  Returns whether
    /// it has.
    pub fn wait(&self, work: u64, longest: Duration) -> Result<bool> {
        let fence = {
            let mut recorder = self.recorder();
            recorder.collect(&self.device);
            recorder.running.iter().find(|batch| batch.number >= work).map(|batch| (batch.fence, Arc::clone(&batch.awaited)))
        };
        let Some((fence, _awaited)) = fence else { return Ok(work <= self.submitted()) };
        let longest = longest.as_nanos().min(u128::from(u64::MAX - 1)) as u64;
        // SAFETY: the fence stays and isn't used again while this holds
        // `_awaited`.
        match self.device.noted(unsafe { self.device.raw().wait_for_fences(&[fence], true, longest) }) {
            Ok(()) => Ok(true),
            Err(vk::Result::TIMEOUT) => Ok(self.done() >= work),
            Err(error) => Err(error).tried("waiting for the graphics card"),
        }
    }

    /// Hand over everything and wait until the card has finished it.
    pub fn finish(&self) -> Result<()> {
        let work = self.flush()?;
        if self.wait(work, PATIENCE)? {
            // Now nothing is kept any more.
            self.done();
            return Ok(());
        }
        Err(vk::Result::TIMEOUT).tried("waiting for the graphics card")
    }
}

impl Target {
    fn has(&self, image: &Arc<Image>) -> bool {
        [&self.color, &self.depth].into_iter().flatten().any(|view| Arc::ptr_eq(view.image(), image))
    }

    fn kind(&self) -> TargetKind {
        let format = |view: &Option<View>| view.as_ref().map(|view| view.request().format);
        let samples = self.color.as_ref().or(self.depth.as_ref()).map_or(1, |view| view.image().request().samples);
        TargetKind { color: format(&self.color), depth: format(&self.depth), samples }
    }

    /// The part both have.
    fn size(&self) -> [u32; 2] {
        let sizes = [&self.color, &self.depth].into_iter().flatten().map(View::size);
        sizes.reduce(|a, b| [a[0].min(b[0]), a[1].min(b[1])]).unwrap_or_default()
    }
}

impl Recorder {
    /// See to it that there is work to add to.
    fn start(&mut self, device: &Arc<Device>) -> Result<()> {
        if self.current.is_some() {
            return Ok(());
        }
        self.collect(device);
        let batch = match self.free.iter_mut().position(|batch| Arc::get_mut(&mut batch.awaited).is_some()).map(|place| self.free.swap_remove(place)) {
            Some(mut batch) => match batch.renew(device) {
                Ok(()) => batch,
                Err(error) => {
                    tracing::warn!(%error, "work for the graphics card can't be used again");
                    batch.destroy(device);
                    Batch::new(device)?
                }
            },
            None => Batch::new(device)?,
        };
        let begin = vk::CommandBufferBeginInfo::default().flags(vk::CommandBufferUsageFlags::ONE_TIME_SUBMIT);
        // SAFETY: the card is done with it, and nobody else has it.
        let begun = device.noted(unsafe { device.raw().begin_command_buffer(batch.commands, &begin) });
        if let Err(error) = begun {
            batch.destroy(device);
            return Err(error).tried("beginning work for the graphics card");
        }
        self.current = Some(batch);
        self.forget_bound();
        Ok(())
    }

    fn batch(&mut self) -> Result<&mut Batch> {
        self.current.as_mut().ok_or_else(|| Error::refused("no work was begun"))
    }

    fn commands(&mut self) -> Result<vk::CommandBuffer> {
        Ok(self.batch()?.commands)
    }

    fn keep(&mut self, thing: Kept) {
        if let Some(batch) = &mut self.current {
            // The same few things come again and again.
            let known = batch.kept.iter().rev().take(8).any(|known| std::ptr::addr_eq(Arc::as_ptr(known), Arc::as_ptr(&thing)));
            if !known {
                batch.kept.push(thing);
            }
        }
    }

    /// The command buffer doesn't know anything any more.
    fn forget_bound(&mut self) {
        (self.bound_program, self.bound_things, self.bound_area) = (None, false, false);
        for constants in &mut self.constants {
            constants.placed = None;
        }
    }

    fn forget_choices(&mut self) {
        self.target = Target::default();
        self.clip = None;
        self.program = None;
        self.images = Default::default();
        self.samplers = Default::default();
        self.constants = Default::default();
        self.forget_bound();
    }

    /// An image can't be drawn to and looked at.
    fn unbind_targets(&mut self) {
        for slot in &mut self.images {
            if slot.as_ref().is_some_and(|view| self.target.has(view.image())) {
                *slot = None;
                self.bound_things = false;
            }
        }
    }

    /// Set aside room in memory that the card reads.
    fn space(&mut self, device: &Arc<Device>, size: usize, step: usize) -> Result<(Arc<Buffer>, usize)> {
        let batch = self.batch()?;
        let at = batch.used.next_multiple_of(step);
        if let Some(chunk) = batch.chunks.last().filter(|chunk| at + size <= chunk.size()) {
            batch.used = at + size;
            return Ok((Arc::clone(chunk), at));
        }
        let usage = vk::BufferUsageFlags::UNIFORM_BUFFER | vk::BufferUsageFlags::TRANSFER_SRC;
        let chunk = Arc::new(Buffer::new(device, size.max(CHUNK), usage, Reach::ToCard)?);
        batch.chunks.push(Arc::clone(&chunk));
        batch.used = size;
        Ok((chunk, 0))
    }

    /// A shared image has to go back with this work.
    fn borrow(&mut self, image: &Arc<Image>) {
        if let Some(batch) = &mut self.current {
            if image.is_shared() && !batch.borrowed.iter().any(|known| Arc::ptr_eq(known, image)) {
                batch.borrowed.push(Arc::clone(image));
            }
        }
    }

    /// Should this work never reach the card, the image is what it was.
    fn remember(&mut self, image: &Arc<Image>, state: State) {
        if let Some(batch) = &mut self.current {
            if !batch.before.iter().any(|(known, _)| Arc::ptr_eq(known, image)) {
                batch.before.push((Arc::clone(image), state));
            }
        }
    }

    /// Bring images into the state for their next use, outside of any drawing.
    fn change(&mut self, device: &Device, images: &[(&Arc<Image>, Use)]) -> Result<()> {
        let commands = self.commands()?;
        for (image, wanted) in images {
            self.keep(Arc::clone(image) as Kept);
            let mut state = image.state();
            self.remember(image, *state);
            if state.given_away {
                // The way it lies must not change in the same step.
                let stage = vk::PipelineStageFlags::ALL_COMMANDS;
                let access = vk::AccessFlags::MEMORY_READ | vk::AccessFlags::MEMORY_WRITE;
                let family = [vk::QUEUE_FAMILY_EXTERNAL, device.queue_family()];
                barrier(device, commands, image, [Use::Look; 2], (vk::PipelineStageFlags::TOP_OF_PIPE, vk::AccessFlags::empty()), (stage, access), family);
                state.given_away = false;
                state.used = Use::Look;
                self.borrow(image);
                if *wanted != Use::Look {
                    let same = [vk::QUEUE_FAMILY_IGNORED; 2];
                    barrier(device, commands, image, [Use::Look, *wanted], (stage, access), wanted.touches(), same);
                }
            } else if state.used != *wanted || !wanted.only_reads() {
                let same = [vk::QUEUE_FAMILY_IGNORED; 2];
                barrier(device, commands, image, [state.used, *wanted], state.used.touches(), wanted.touches(), same);
            }
            state.used = *wanted;
        }
        Ok(())
    }

    /// Get ready for something that isn't drawn.
    fn prepare(&mut self, context: &Context, images: &[(&Arc<Image>, Use)]) -> Result<vk::CommandBuffer> {
        self.settle(context)?;
        self.change(&context.device, images)?;
        self.commands()
    }

    /// Finish drawing to the target, and clear it if nothing was drawn.
    fn settle(&mut self, context: &Context) -> Result<()> {
        if !self.drawing && (self.clear_color.is_some() || self.clear_depth) {
            self.draw_begins(context)?;
        }
        if self.drawing {
            let commands = self.commands()?;
            // SAFETY: drawing has begun in this command buffer.
            unsafe { context.device.end_rendering(commands) };
            self.drawing = false;
        }
        Ok(())
    }

    fn draw_begins(&mut self, context: &Context) -> Result<()> {
        if !context.device.can_draw() {
            return Err(Error::refused("nothing can be drawn with the program's own Vulkan device, only copied"));
        }
        let target = self.target.clone();
        let mut images = Vec::new();
        images.extend(target.color.as_ref().map(|view| (view.image(), Use::Target)));
        images.extend(target.depth.as_ref().map(|view| (view.image(), Use::Depth)));
        self.change(&context.device, &images)?;
        let load = |clear: bool| if clear { vk::AttachmentLoadOp::CLEAR } else { vk::AttachmentLoadOp::LOAD };
        let attachment = |view: &View, used: Use, clear: Option<vk::ClearValue>| {
            vk::RenderingAttachmentInfo::default()
                .image_view(view.raw())
                .image_layout(used.layout())
                .load_op(load(clear.is_some()))
                .store_op(vk::AttachmentStoreOp::STORE)
                .clear_value(clear.unwrap_or_default())
        };
        let color = self.clear_color.take().map(|float32| vk::ClearValue { color: vk::ClearColorValue { float32 } });
        let depth = std::mem::take(&mut self.clear_depth).then_some(NO_DISTANCE);
        let colors: Vec<_> = target.color.iter().map(|view| attachment(view, Use::Target, color)).collect();
        let depths = target.depth.as_ref().map(|view| attachment(view, Use::Depth, depth));
        let [width, height] = target.size();
        let mut how = vk::RenderingInfo::default()
            .render_area(vk::Rect2D { offset: vk::Offset2D::default(), extent: vk::Extent2D { width, height } })
            .layer_count(1)
            .color_attachments(&colors);
        if let (Some(depths), Some(view)) = (&depths, &target.depth) {
            how = how.depth_attachment(depths);
            if formats::aspects(view.request().format).contains(vk::ImageAspectFlags::STENCIL) {
                how = how.stencil_attachment(depths);
            }
        }
        let commands = self.commands()?;
        // SAFETY: the views are kept below, and their images are ready.
        unsafe { context.device.begin_rendering(commands, &how) };
        self.drawing = true;
        for view in [target.color, target.depth].into_iter().flatten() {
            self.keep(view.hold());
        }
        Ok(())
    }

    fn clear(&mut self, context: &Context, view: &View, color: Option<[f32; 4]>) -> Result<()> {
        let current = if color.is_some() { &self.target.color } else { &self.target.depth };
        if !current.as_ref().is_some_and(|current| current.is(view)) {
            // Another one than the target: draw there for a moment.
            self.settle(context)?;
            let there = if color.is_some() { Target { color: Some(view.clone()), depth: None } } else { Target { color: None, depth: Some(view.clone()) } };
            let target = std::mem::replace(&mut self.target, there);
            (self.clear_color, self.clear_depth) = (color, color.is_none());
            let cleared = self.settle(context);
            self.target = target;
            return cleared;
        }
        if !self.drawing {
            match color {
                Some(color) => self.clear_color = Some(color),
                None => self.clear_depth = true,
            }
            return Ok(());
        }
        let commands = self.commands()?;
        let [width, height] = view.size();
        let rect = vk::Rect2D { offset: vk::Offset2D::default(), extent: vk::Extent2D { width, height } };
        let what = match color {
            Some(float32) => vk::ClearAttachment {
                aspect_mask: vk::ImageAspectFlags::COLOR,
                color_attachment: 0,
                clear_value: vk::ClearValue { color: vk::ClearColorValue { float32 } },
            },
            None => vk::ClearAttachment { aspect_mask: formats::aspects(view.request().format), color_attachment: 0, clear_value: NO_DISTANCE },
        };
        let all = vk::ClearRect { rect, base_array_layer: 0, layer_count: 1 };
        // SAFETY: drawing to this view has begun.
        unsafe { context.device.raw().cmd_clear_attachments(commands, &[what], &[all]) };
        Ok(())
    }

    /// Tell the command buffer everything the next draw call needs.  `None` when
    /// it wouldn't draw anything.
    fn ready(&mut self, context: &Context) -> Result<Option<vk::CommandBuffer>> {
        let size = self.target.size();
        let [x, y, width, height] = self.area;
        // Also when one of them isn't a number.
        let [left, top, right, bottom] = self.clip.unwrap_or([0, 0, size[0], size[1]]);
        let (right, bottom) = (right.min(size[0]), bottom.min(size[1]));
        let visible = width > 0.0 && height > 0.0 && left < right && top < bottom;
        let Some(program) = self.program.clone().filter(|_| visible) else { return Ok(None) };
        let (device, calls) = (&context.device, context.device.raw());

        // What the program looks at, or something empty of the kind it wants.
        let empty = context.nothing.as_ref().ok_or_else(|| Error::refused("nothing can be drawn with the program's own Vulkan device"))?;
        let looked: [Option<View>; IMAGES] = std::array::from_fn(|slot| {
            let array = program.slots.images[slot]?;
            let view = self.images[slot].as_ref();
            Some(view.filter(|view| view.request().array == array).unwrap_or(&empty[usize::from(array)]).clone())
        });
        let waiting: Vec<_> = looked
            .iter()
            .flatten()
            .map(|view| (view.image(), Use::Look))
            .filter(|(image, _)| {
                let state = image.state();
                state.given_away || state.used != Use::Look
            })
            .collect();
        if !waiting.is_empty() {
            self.settle(context)?;
            self.change(device, &waiting)?;
        }
        if !self.drawing {
            self.draw_begins(context)?;
        }

        let commands = self.commands()?;
        // The same program is compiled once more for another kind of target.
        let kind = self.target.kind();
        if self.bound_program != Some(kind) {
            let pipeline = program.pipeline(kind)?;
            // SAFETY: the pipeline was made for these targets, and is kept.
            unsafe { calls.cmd_bind_pipeline(commands, vk::PipelineBindPoint::GRAPHICS, pipeline) };
            self.bound_program = Some(kind);
            self.keep(Arc::clone(&program) as Kept);
        }
        if !self.bound_area {
            let viewport = vk::Viewport { x, y, width, height, min_depth: 0.0, max_depth: 1.0 };
            let scissor = vk::Rect2D {
                offset: vk::Offset2D { x: left as i32, y: top as i32 },
                extent: vk::Extent2D { width: right - left, height: bottom - top },
            };
            // SAFETY: plain commands.
            unsafe {
                calls.cmd_set_viewport(commands, 0, &[viewport]);
                calls.cmd_set_scissor(commands, 0, &[scissor]);
            }
            self.bound_area = true;
        }
        if !self.bound_things {
            self.bind_things(context, &program, looked)?;
        }
        Ok(Some(commands))
    }

    fn bind_things(&mut self, context: &Context, program: &Program, looked: [Option<View>; IMAGES]) -> Result<()> {
        let (device, calls) = (&context.device, context.device.raw());
        let step = (device.limits().min_uniform_buffer_offset_alignment as usize).max(16);
        let mut places = Vec::new();
        for slot in (0..CONSTANTS).filter(|slot| program.slots.constants[*slot]) {
            if self.constants[slot].placed.is_none() {
                let (buffer, at) = self.space(device, MOST_CONSTANTS, step)?;
                // SAFETY: this part of the buffer was just set aside, and the
                // card doesn't look at it before the flush.
                unsafe { buffer.write(at, &self.constants[slot].data) };
                self.constants[slot].placed = Some((buffer.raw(), at as u64));
            }
            places.extend(
                self.constants[slot].placed.map(|(buffer, offset)| (slot, [vk::DescriptorBufferInfo { buffer, offset, range: MOST_CONSTANTS as u64 }])),
            );
        }
        let images: Vec<_> = (0..)
            .zip(&looked)
            .filter_map(|(slot, view)| view.as_ref().map(|view| (slot, view)))
            .map(|(slot, view)| {
                (slot, [vk::DescriptorImageInfo { image_view: view.raw(), image_layout: Use::Look.layout(), sampler: vk::Sampler::null() }])
            })
            .collect::<Vec<(u32, _)>>();
        let used: Vec<_> = (0..SAMPLERS)
            .filter(|slot| program.slots.samplers[*slot])
            .map(|slot| (slot as u32, Arc::clone(self.samplers[slot].as_ref().unwrap_or(&context.plain_sampler))))
            .collect();
        let samplers: Vec<_> =
            used.iter().map(|(slot, sampler)| (*slot, [vk::DescriptorImageInfo { sampler: sampler.raw, ..Default::default() }])).collect();

        let set = self.batch()?.set(device, context.places.set)?;
        let write = |binding: u32, kind| vk::WriteDescriptorSet::default().dst_set(set).dst_binding(binding).descriptor_type(kind);
        let mut writes = Vec::new();
        writes.extend(places.iter().map(|(slot, info)| write(*slot as u32, vk::DescriptorType::UNIFORM_BUFFER).buffer_info(info)));
        writes.extend(images.iter().map(|(slot, info)| write(FIRST_IMAGE + slot, vk::DescriptorType::SAMPLED_IMAGE).image_info(info)));
        writes.extend(samplers.iter().map(|(slot, info)| write(FIRST_SAMPLER + slot, vk::DescriptorType::SAMPLER).image_info(info)));
        let commands = self.commands()?;
        // SAFETY: the set is new and belongs to this work, like everything it
        // names.
        unsafe {
            calls.update_descriptor_sets(&writes, &[]);
            calls.cmd_bind_descriptor_sets(commands, vk::PipelineBindPoint::GRAPHICS, context.places.all, 0, &[set], &[]);
        }
        for view in looked.into_iter().flatten() {
            self.keep(view.hold());
        }
        for (_, sampler) in used {
            self.keep(sampler as Kept);
        }
        self.bound_things = true;
        Ok(())
    }

    fn hand_over(&mut self, context: &Context, submit: Submit<'_>) -> Result<u64> {
        if let Some(error) = self.failed.take() {
            return Err(error);
        }
        if self.current.is_none() {
            return Ok(self.submitted);
        }
        self.settle(context)?;
        let (device, calls) = (&context.device, context.device.raw());
        let borrowed = std::mem::take(&mut self.batch()?.borrowed);
        let resting: Vec<_> = borrowed.iter().map(|image| (image, Use::Look)).collect();
        self.change(device, &resting)?;
        let commands = self.commands()?;
        for image in &borrowed {
            let family = [device.queue_family(), vk::QUEUE_FAMILY_EXTERNAL];
            let after = (vk::PipelineStageFlags::BOTTOM_OF_PIPE, vk::AccessFlags::empty());
            let before = (vk::PipelineStageFlags::ALL_COMMANDS, vk::AccessFlags::MEMORY_READ | vk::AccessFlags::MEMORY_WRITE);
            barrier(device, commands, image, [Use::Look; 2], before, after, family);
        }
        let batch = self.batch()?;
        let (fence, buffers) = (batch.fence, [batch.commands]);
        let (waits, stages): (Vec<_>, Vec<_>) = submit.wait.iter().chain(&self.waits).copied().unzip();
        let signals = [submit.signal, &self.signals].concat();
        let work = vk::SubmitInfo::default().wait_semaphores(&waits).wait_dst_stage_mask(&stages).command_buffers(&buffers).signal_semaphores(&signals);
        // SAFETY: the command buffer is complete and everything it uses is kept.
        // The fence is new or was reset.
        unsafe {
            device.noted(calls.end_command_buffer(commands)).tried("ending work for the graphics card")?;
            let queue = device.queue();
            device.noted(calls.queue_submit(*queue, &[work], fence)).tried("handing work to the graphics card")?;
        }
        for image in &borrowed {
            image.state().given_away = true;
        }
        (self.waits, self.signals) = Default::default();
        self.submitted += 1;
        if let Some(mut batch) = self.current.take() {
            batch.number = self.submitted;
            self.running.push_back(batch);
        }
        self.forget_bound();
        Ok(self.submitted)
    }

    /// Drop the current work after something went wrong.
    fn abandon(&mut self, device: &Device) {
        if let Some(batch) = self.current.take() {
            for (image, state) in &batch.before {
                *image.state() = *state;
            }
            batch.destroy(device);
        }
        (self.drawing, self.clear_color, self.clear_depth, self.failed) = (false, None, false, None);
        self.signals.clear();
        self.forget_choices();
    }

    /// Take back what the card has finished.
    fn collect(&mut self, device: &Device) {
        while let Some(batch) = self.running.front() {
            // SAFETY: the fence belongs to work that was handed over.
            match device.noted(unsafe { device.raw().get_fence_status(batch.fence) }) {
                Ok(true) => {}
                // A lost device finishes nothing any more, and says so where
                // something is asked of it.
                Ok(false) | Err(_) => return,
            }
            let Some(mut batch) = self.running.pop_front() else { return };
            batch.let_go();
            self.free.push(batch);
        }
    }
}

const NO_DISTANCE: vk::ClearValue = vk::ClearValue { depth_stencil: vk::ClearDepthStencilValue { depth: 1.0, stencil: 0 } };

/// Finish one use of an image before another.
fn barrier(
    device: &Device,
    commands: vk::CommandBuffer,
    image: &Image,
    [from, to]: [Use; 2],
    before: (vk::PipelineStageFlags, vk::AccessFlags),
    after: (vk::PipelineStageFlags, vk::AccessFlags),
    [owner, next]: [u32; 2],
) {
    let change = vk::ImageMemoryBarrier::default()
        .src_access_mask(before.1)
        .dst_access_mask(after.1)
        .old_layout(from.layout())
        .new_layout(to.layout())
        .src_queue_family_index(owner)
        .dst_queue_family_index(next)
        .image(image.raw())
        .subresource_range(image.whole());
    // SAFETY: the callers keep the image, and nothing is being drawn.
    unsafe { device.raw().cmd_pipeline_barrier(commands, before.0, after.0, vk::DependencyFlags::empty(), &[], &[], &[change]) };
}

impl Batch {
    fn new(device: &Device) -> Result<Self> {
        let calls = device.raw();
        // SAFETY: the descriptions outlive the calls; what was made is destroyed
        // when something after it fails.
        unsafe {
            let about = vk::CommandPoolCreateInfo::default().queue_family_index(device.queue_family()).flags(vk::CommandPoolCreateFlags::TRANSIENT);
            let pool = device.noted(calls.create_command_pool(&about, None)).tried("making room for the graphics card's work")?;
            let one = vk::CommandBufferAllocateInfo::default().command_pool(pool).level(vk::CommandBufferLevel::PRIMARY).command_buffer_count(1);
            let made = calls
                .allocate_command_buffers(&one)
                .and_then(|commands| calls.create_fence(&vk::FenceCreateInfo::default(), None).map(|fence| (commands[0], fence)));
            match device.noted(made) {
                Ok((commands, fence)) => Ok(Self {
                    pool,
                    commands,
                    fence,
                    awaited: Arc::default(),
                    sets: Vec::new(),
                    taken: 0,
                    chunks: Vec::new(),
                    used: 0,
                    kept: Vec::new(),
                    borrowed: Vec::new(),
                    before: Vec::new(),
                    number: 0,
                }),
                Err(error) => {
                    calls.destroy_command_pool(pool, None);
                    Err(error).tried("making room for the graphics card's work")
                }
            }
        }
    }

    /// A new set of bindings.
    fn set(&mut self, device: &Device, layout: vk::DescriptorSetLayout) -> Result<vk::DescriptorSet> {
        let calls = device.raw();
        if self.sets.is_empty() || self.taken == SETS {
            let room = |kind, each: usize| vk::DescriptorPoolSize { ty: kind, descriptor_count: SETS * each as u32 };
            let sizes = [
                room(vk::DescriptorType::UNIFORM_BUFFER, CONSTANTS),
                room(vk::DescriptorType::SAMPLED_IMAGE, IMAGES),
                room(vk::DescriptorType::SAMPLER, SAMPLERS),
            ];
            let about = vk::DescriptorPoolCreateInfo::default().max_sets(SETS).pool_sizes(&sizes);
            // SAFETY: the description outlives the call.
            let pool = device.noted(unsafe { calls.create_descriptor_pool(&about, None) }).tried("making room for bindings")?;
            self.sets.push(pool);
            self.taken = 0;
        }
        let layouts = [layout];
        let about = vk::DescriptorSetAllocateInfo::default().descriptor_pool(self.sets[self.sets.len() - 1]).set_layouts(&layouts);
        // SAFETY: the pool has room for `SETS` of them.
        let set = device.noted(unsafe { calls.allocate_descriptor_sets(&about) }).tried("making a set of bindings")?;
        self.taken += 1;
        Ok(set[0])
    }

    /// The card is done with it, and nothing has to be kept for it any more.
    fn let_go(&mut self) {
        self.kept.clear();
        self.borrowed.clear();
        self.before.clear();
        self.chunks.retain(|chunk| chunk.size() == CHUNK);
        self.chunks.truncate(1);
    }

    /// Be ready for new work after [`Self::let_go`], once nobody waits for the
    /// last one.
    fn renew(&mut self, device: &Device) -> Result<()> {
        let calls = device.raw();
        // SAFETY: the card is done with all of it, and nobody looks at the fence.
        unsafe {
            // Usually there is only one.
            for pool in self.sets.drain(self.sets.len().min(1)..) {
                calls.destroy_descriptor_pool(pool, None);
            }
            let reset = self.sets.iter().try_for_each(|pool| calls.reset_descriptor_pool(*pool, vk::DescriptorPoolResetFlags::empty()));
            let reset = reset.and_then(|()| calls.reset_command_pool(self.pool, vk::CommandPoolResetFlags::empty()));
            device.noted(reset.and_then(|()| calls.reset_fences(&[self.fence]))).tried("reusing work for the graphics card")?;
        }
        (self.taken, self.used) = (0, 0);
        Ok(())
    }

    /// The card is done with it, or never got it, or is lost.
    fn destroy(self, device: &Device) {
        let calls = device.raw();
        // SAFETY: as said above.
        unsafe {
            for pool in &self.sets {
                calls.destroy_descriptor_pool(*pool, None);
            }
            calls.destroy_fence(self.fence, None);
            calls.destroy_command_pool(self.pool, None);
        }
    }
}

impl Drop for Context {
    fn drop(&mut self) {
        let recorder = self.recorder.get_mut().unwrap_or_else(PoisonError::into_inner);
        let fences: Vec<_> = recorder.running.iter().map(|batch| batch.fence).collect();
        if !fences.is_empty() {
            // SAFETY: the fences belong to work that was handed over.  A lost
            // device returns at once.
            let waited = self.device.noted(unsafe { self.device.raw().wait_for_fences(&fences, true, u64::MAX) });
            if let Err(error) = waited {
                tracing::warn!(?error, "the graphics card's work ended early");
            }
        }
        let recorder = std::mem::take(recorder);
        for batch in recorder.current.into_iter().chain(recorder.running).chain(recorder.free) {
            batch.destroy(&self.device);
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::card::CardChoice;
    use crate::device::DeviceRequest;
    use crate::instance::{Instance, InstanceRequest};

    /// `None` without any Vulkan, which there has to be on Linux.
    pub fn context() -> Option<Arc<Context>> {
        #[cfg(windows)]
        std::env::set_var("VK_LOADER_LAYERS_DISABLE", "~implicit~");
        let choice = if cfg!(target_os = "linux") { CardChoice::Software } else { CardChoice::First };
        let instance = Instance::new(&InstanceRequest { name: c"openvrx test", debug: true, ..Default::default() });
        match instance.and_then(|instance| Device::open(&instance, choice, &DeviceRequest::default())) {
            Ok(device) => Some(Context::new(&device).expect("a context")),
            Err(error) if cfg!(target_os = "linux") => panic!("{error}"),
            Err(error) => {
                println!("skipped: {error}");
                None
            }
        }
    }

    #[test]
    fn waiting_survives_work_that_is_dropped() {
        let Some(context) = context() else { return };
        let about = vk::SemaphoreCreateInfo::default();
        // SAFETY: plain call; it is destroyed below.
        let semaphore = unsafe { context.device.raw().create_semaphore(&about, None) }.unwrap();
        let wait = [(semaphore, vk::PipelineStageFlags::ALL_COMMANDS)];
        context.flush_with(Submit { wait: &[], signal: &[semaphore] }).unwrap();
        // Something goes wrong, and whoever draws next doesn't know it yet.
        context.fail(Error::refused("a test"));
        context.around_next(Submit { wait: &wait, signal: &[semaphore] });
        assert!(context.flush().is_err());
        let left = context.recorder();
        assert_eq!((left.waits.as_slice(), left.signals.len()), (&wait[..], 0));
        drop(left);
        context.around_next(Submit::default());
        context.finish().unwrap();
        assert!(context.recorder().waits.is_empty(), "the work after it has waited");

        // One that goes is waited for by nobody.
        context.around_next(Submit { wait: &wait, signal: &[semaphore] });
        context.forget(&[semaphore]);
        // SAFETY: the card is done with it, and nobody will name it again.
        unsafe { context.device.raw().destroy_semaphore(semaphore, None) };
        context.finish().unwrap();
        assert_eq!(context.device.instance().complaints().unwrap_or_default(), Vec::<String>::new());
    }

    #[test]
    fn a_fence_is_left_alone_while_somebody_waits_for_it() {
        let Some(context) = context() else { return };
        let begin = || context.around_next(Submit::default());
        begin();
        context.flush().unwrap();
        // What `wait` holds on another thread.
        let (fence, awaited) = context.recorder().running.back().map(|batch| (batch.fence, Arc::clone(&batch.awaited))).unwrap();
        context.finish().unwrap();
        let current = || context.recorder().current.as_ref().map(|batch| batch.fence);
        begin();
        assert_ne!(current(), Some(fence), "the new work has another one");
        // SAFETY: plain call; the fence still exists.
        assert!(unsafe { context.device.raw().get_fence_status(fence) }.unwrap(), "it stays reached");
        drop(awaited);
        context.finish().unwrap();
        let mut used = Vec::new();
        for _ in 0..3 {
            begin();
            used.extend(current());
            context.finish().unwrap();
        }
        assert!(used.contains(&fence) && context.recorder().free.len() == 2, "both are used again, and no third one is made");
    }
}
