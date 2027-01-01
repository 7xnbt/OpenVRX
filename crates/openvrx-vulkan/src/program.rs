//! Shader programs, and what the card has to know to run them.
//!
//! Every program finds its things at the same places, which follow from the
//! registers of the HLSL source:
//!
//! | HLSL        | binding of set 0 | what                                  |
//! |-------------|------------------|---------------------------------------|
//! | `b0`...`b2` | 0...2            | constants, 512 bytes each at most     |
//! | `t0`...`t3` | 10...13          | images                                |
//! | `s0`, `s1`  | 20, 21           | samplers                              |
//!
//! Vertex and pixel programs share them: `t1` of the one is `t1` of the other.
//! Vertices come in the order of the source, from location 0 on.
//!
//! Which of them a program really uses, and whether it wants an image as an
//! array, is read from its code: Vulkan leaves it undefined what happens when
//! something is missing there.

use std::ffi::CString;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Instant;

use ash::vk;

use crate::device::Device;
use crate::error::{Error, Result, Tried};

/// Sets of constants.
pub const CONSTANTS: usize = 3;
/// Images.
pub const IMAGES: usize = 4;
/// Samplers.
pub const SAMPLERS: usize = 2;
/// Binding of the first image.
pub const FIRST_IMAGE: u32 = 10;
/// Binding of the first sampler.
pub const FIRST_SAMPLER: u32 = 20;

/// What a program uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct Slots {
    pub constants: [bool; CONSTANTS],
    /// With whether it is seen as an array.
    pub images: [Option<bool>; IMAGES],
    pub samplers: [bool; SAMPLERS],
}

impl Slots {
    fn and(self, other: Self) -> Self {
        Self {
            constants: std::array::from_fn(|i| self.constants[i] || other.constants[i]),
            images: std::array::from_fn(|i| self.images[i].or(other.images[i])),
            samplers: std::array::from_fn(|i| self.samplers[i] || other.samplers[i]),
        }
    }
}

/// Read from SPIR-V which bindings a program uses.
fn slots(code: &[u32]) -> std::result::Result<Slots, String> {
    const HEADER: usize = 5;
    const TYPE_IMAGE: u32 = 25;
    const TYPE_SAMPLER: u32 = 26;
    const TYPE_POINTER: u32 = 32;
    const VARIABLE: u32 = 59;
    const DECORATE: u32 = 71;
    const BINDING: u32 = 33;
    const SET: u32 = 34;
    if code.first() != Some(&0x0723_0203) || code.len() < HEADER {
        return Err("it isn't SPIR-V".into());
    }
    let (mut bindings, mut arrays, mut samplers, mut pointers, mut variables) = (Vec::new(), Vec::new(), Vec::new(), Vec::new(), Vec::new());
    let mut rest = &code[HEADER..];
    while let Some(first) = rest.first() {
        let (length, operation) = ((first >> 16) as usize, first & 0xFFFF);
        let words = rest.get(1..length).filter(|_| length > 0).ok_or("it ends in the middle")?;
        match (operation, words) {
            (DECORATE, [target, BINDING, number]) => bindings.push((*target, *number)),
            (DECORATE, [_, SET, set]) if *set != 0 => return Err(format!("it wants a descriptor set {set}")),
            (TYPE_IMAGE, [id, _, _, _, array, ..]) => arrays.push((*id, *array != 0)),
            (TYPE_SAMPLER, [id]) => samplers.push(*id),
            (TYPE_POINTER, [id, _, to]) => pointers.push((*id, *to)),
            (VARIABLE, [pointer, id, ..]) => variables.push((*id, *pointer)),
            _ => {}
        }
        rest = &rest[length..];
    }
    let mut slots = Slots::default();
    for (variable, binding) in bindings {
        let look = |list: &[(u32, u32)], id| list.iter().find(|(from, _)| *from == id).map(|(_, to)| *to);
        let kind = look(&variables, variable).and_then(|pointer| look(&pointers, pointer)).ok_or("a binding belongs to nothing")?;
        let array = arrays.iter().find(|(id, _)| *id == kind).map(|(_, array)| *array);
        let place = |first: u32| binding.checked_sub(first).map(|n| n as usize);
        let taken = match (array, samplers.contains(&kind)) {
            (Some(array), _) => place(FIRST_IMAGE).and_then(|n| slots.images.get_mut(n)).map(|slot| *slot = Some(array)),
            (None, true) => place(FIRST_SAMPLER).and_then(|n| slots.samplers.get_mut(n)).map(|slot| *slot = true),
            (None, false) => place(0).and_then(|n| slots.constants.get_mut(n)).map(|slot| *slot = true),
        };
        taken.ok_or_else(|| format!("it uses binding {binding}, which has no such thing"))?;
    }
    Ok(slots)
}

/// One function of a shader program.
pub struct Shader {
    device: Arc<Device>,
    raw: vk::ShaderModule,
    entry: CString,
    slots: Slots,
}

impl Shader {
    /// Take SPIR-V code, as the `.spv` files have it, whose function is called
    /// `entry`.
    pub fn new(device: &Arc<Device>, code: &[u8], entry: &str) -> Result<Arc<Self>> {
        let wrong = |why: String| Error::refused(format!("the program {entry} is damaged: {why}"));
        if !code.len().is_multiple_of(4) {
            return Err(wrong(format!("it has {} bytes", code.len())));
        }
        let words: Vec<u32> = code.chunks_exact(4).map(|word| u32::from_le_bytes([word[0], word[1], word[2], word[3]])).collect();
        let slots = slots(&words).map_err(wrong)?;
        let name = CString::new(entry).map_err(|_| wrong("its name has a zero byte".into()))?;
        // SAFETY: the code comes from the compiler; its frame was just walked.
        let raw = device.noted(unsafe { device.raw().create_shader_module(&vk::ShaderModuleCreateInfo::default().code(&words), None) });
        let raw = raw.tried("handing a program to the driver")?;
        device.name(raw, entry);
        Ok(Arc::new(Self { device: Arc::clone(device), raw, entry: name, slots }))
    }
}

impl Drop for Shader {
    fn drop(&mut self) {
        // SAFETY: pipelines don't need it once they are made.
        unsafe { self.device.raw().destroy_shader_module(self.raw, None) };
    }
}

/// How what is drawn combines with what is there.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Blend {
    /// It replaces it.
    Replace,
    /// It lies over it.  Its colours are multiplied by its alpha already.
    Over,
    /// No colour is written.
    Nothing,
}

/// What is done with the marks (stencil) of the target.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Marks {
    /// Nothing.
    Ignored,
    /// It is drawn only where there is no mark.
    Respected,
    /// Where it is drawn there is a mark afterwards.
    Set,
}

/// The vertices a program takes from memory.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Vertices<'a> {
    /// Bytes from one to the next.
    pub stride: u32,
    /// Format and place of each part, from location 0 on.
    pub parts: &'a [(vk::Format, u32)],
}

/// A vertex and a pixel program with everything the card has to know.
#[derive(Clone)]
pub struct ProgramRequest<'a> {
    /// Name for debuggers.
    pub name: &'a str,
    /// The vertex program.
    pub vertex: Arc<Shader>,
    /// The pixel program; none when only marks or distances are written.
    pub pixel: Option<Arc<Shader>>,
    /// How colours combine.
    pub blend: Blend,
    /// How distances are compared; they are written then as well.  None leaves
    /// them alone.
    pub depth: Option<vk::CompareOp>,
    /// What becomes of the marks.
    pub marks: Marks,
    /// None when the vertex program makes its vertices up.
    pub vertices: Option<Vertices<'a>>,
    /// Every vertex makes a triangle with the two before it.
    pub strip: bool,
}

/// The targets a program draws to.  Vulkan has to know them beforehand.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TargetKind {
    /// Format of the colours.
    pub color: Option<vk::Format>,
    /// Format of distances and marks.
    pub depth: Option<vk::Format>,
    /// Samples per pixel.
    pub samples: u32,
}

/// The places every program has.
pub(crate) struct Places {
    device: Arc<Device>,
    pub set: vk::DescriptorSetLayout,
    pub all: vk::PipelineLayout,
}

impl Places {
    pub(crate) fn new(device: &Arc<Device>) -> Result<Arc<Self>> {
        let binding = |binding: usize, kind| {
            vk::DescriptorSetLayoutBinding::default()
                .binding(binding as u32)
                .descriptor_type(kind)
                .descriptor_count(1)
                .stage_flags(vk::ShaderStageFlags::VERTEX | vk::ShaderStageFlags::FRAGMENT)
        };
        let bindings: Vec<_> = (0..CONSTANTS)
            .map(|n| binding(n, vk::DescriptorType::UNIFORM_BUFFER))
            .chain((0..IMAGES).map(|n| binding(FIRST_IMAGE as usize + n, vk::DescriptorType::SAMPLED_IMAGE)))
            .chain((0..SAMPLERS).map(|n| binding(FIRST_SAMPLER as usize + n, vk::DescriptorType::SAMPLER)))
            .collect();
        // SAFETY: the descriptions outlive the calls.
        unsafe {
            let calls = device.raw();
            let set = calls.create_descriptor_set_layout(&vk::DescriptorSetLayoutCreateInfo::default().bindings(&bindings), None);
            let set = device.noted(set).tried("describing what programs use")?;
            let sets = [set];
            match device.noted(calls.create_pipeline_layout(&vk::PipelineLayoutCreateInfo::default().set_layouts(&sets), None)) {
                Ok(all) => Ok(Arc::new(Self { device: Arc::clone(device), set, all })),
                Err(error) => {
                    calls.destroy_descriptor_set_layout(set, None);
                    Err(error).tried("describing what programs use")
                }
            }
        }
    }
}

impl Drop for Places {
    fn drop(&mut self) {
        // SAFETY: programs and the work of the card hold on to it.
        unsafe {
            self.device.raw().destroy_pipeline_layout(self.all, None);
            self.device.raw().destroy_descriptor_set_layout(self.set, None);
        }
    }
}

fn stage(stage: vk::ShaderStageFlags, shader: &Shader) -> vk::PipelineShaderStageCreateInfo<'_> {
    vk::PipelineShaderStageCreateInfo::default().stage(stage).module(shader.raw).name(&shader.entry)
}

/// A program that can draw.  For every kind of target the driver compiles it
/// once, when it is first drawn there or by [`Program::prepare`].
pub struct Program {
    places: Arc<Places>,
    name: String,
    vertex: Arc<Shader>,
    pixel: Option<Arc<Shader>>,
    blend: Blend,
    depth: Option<vk::CompareOp>,
    marks: Marks,
    stride: u32,
    parts: Vec<(vk::Format, u32)>,
    strip: bool,
    pub(crate) slots: Slots,
    made: Mutex<Vec<(TargetKind, vk::Pipeline)>>,
}

impl Program {
    pub(crate) fn new(places: &Arc<Places>, request: ProgramRequest<'_>) -> Arc<Self> {
        let slots = request.pixel.as_ref().map_or(request.vertex.slots, |pixel| pixel.slots.and(request.vertex.slots));
        Arc::new(Self {
            places: Arc::clone(places),
            name: request.name.to_owned(),
            vertex: request.vertex,
            pixel: request.pixel,
            blend: request.blend,
            depth: request.depth,
            marks: request.marks,
            stride: request.vertices.map_or(0, |vertices| vertices.stride),
            parts: request.vertices.map_or(Vec::new(), |vertices| vertices.parts.to_vec()),
            strip: request.strip,
            slots,
            made: Mutex::default(),
        })
    }

    /// Bytes from one vertex to the next; 0 when it takes none from memory.
    pub fn stride(&self) -> u32 {
        self.stride
    }

    /// Have it ready for targets of this kind.  May be called from any thread.
    pub fn prepare(&self, kind: TargetKind) -> Result<()> {
        self.made(kind).map(|_| ())
    }

    /// The kinds of targets it is ready for, so that tests can tell what was
    /// compiled only when it was needed.
    pub fn ready_for(&self) -> Vec<TargetKind> {
        self.made.lock().unwrap_or_else(PoisonError::into_inner).iter().map(|(kind, _)| *kind).collect()
    }

    /// For drawing.  Compiling takes long enough to miss a refresh, so the log
    /// tells what nobody had prepared.
    pub(crate) fn pipeline(&self, kind: TargetKind) -> Result<vk::Pipeline> {
        let start = Instant::now();
        let (pipeline, new) = self.made(kind)?;
        if new {
            tracing::debug!(name = self.name, ?kind, took = ?start.elapsed(), "a program was compiled while drawing");
        }
        Ok(pipeline)
    }

    /// The program for these targets, and whether it had to be compiled.
    fn made(&self, kind: TargetKind) -> Result<(vk::Pipeline, bool)> {
        let mut made = self.made.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some((_, pipeline)) = made.iter().find(|(known, _)| *known == kind) {
            return Ok((*pipeline, false));
        }
        let pipeline = self.make(kind)?;
        made.push((kind, pipeline));
        Ok((pipeline, true))
    }

    fn make(&self, kind: TargetKind) -> Result<vk::Pipeline> {
        let device = &self.places.device;
        let mut stages = vec![stage(vk::ShaderStageFlags::VERTEX, &self.vertex)];
        stages.extend(self.pixel.as_ref().map(|pixel| stage(vk::ShaderStageFlags::FRAGMENT, pixel)));

        let streams = [vk::VertexInputBindingDescription { binding: 0, stride: self.stride, input_rate: vk::VertexInputRate::VERTEX }];
        let parts: Vec<_> = (0..)
            .zip(&self.parts)
            .map(|(location, (format, offset))| vk::VertexInputAttributeDescription { location, binding: 0, format: *format, offset: *offset })
            .collect();
        let mut vertices = vk::PipelineVertexInputStateCreateInfo::default().vertex_attribute_descriptions(&parts);
        if !parts.is_empty() {
            vertices = vertices.vertex_binding_descriptions(&streams);
        }
        let assembly = vk::PipelineInputAssemblyStateCreateInfo::default()
            .topology(if self.strip { vk::PrimitiveTopology::TRIANGLE_STRIP } else { vk::PrimitiveTopology::TRIANGLE_LIST });
        let area = vk::PipelineViewportStateCreateInfo::default().viewport_count(1).scissor_count(1);
        let raster = vk::PipelineRasterizationStateCreateInfo::default()
            .polygon_mode(vk::PolygonMode::FILL)
            // Panels can be seen from both sides, and not every render model has
            // its triangles the right way round.
            .cull_mode(vk::CullModeFlags::NONE)
            // As Direct3D has it.  The programs turn the picture over, so on the
            // target everything goes round the same way.
            .front_face(vk::FrontFace::CLOCKWISE)
            .line_width(1.0);
        let samples = vk::PipelineMultisampleStateCreateInfo::default().rasterization_samples(vk::SampleCountFlags::from_raw(kind.samples));
        let face = vk::StencilOpState {
            fail_op: vk::StencilOp::KEEP,
            depth_fail_op: vk::StencilOp::KEEP,
            pass_op: if self.marks == Marks::Set { vk::StencilOp::REPLACE } else { vk::StencilOp::KEEP },
            compare_op: if self.marks == Marks::Set { vk::CompareOp::ALWAYS } else { vk::CompareOp::EQUAL },
            compare_mask: 0xFF,
            write_mask: if self.marks == Marks::Set { 0xFF } else { 0 },
            reference: u32::from(self.marks == Marks::Set),
        };
        let depth = vk::PipelineDepthStencilStateCreateInfo::default()
            .depth_test_enable(self.depth.is_some())
            .depth_write_enable(self.depth.is_some())
            .depth_compare_op(self.depth.unwrap_or(vk::CompareOp::ALWAYS))
            .stencil_test_enable(self.marks != Marks::Ignored)
            .front(face)
            .back(face);
        let blends = [vk::PipelineColorBlendAttachmentState::default()
            .blend_enable(self.blend == Blend::Over)
            .src_color_blend_factor(vk::BlendFactor::ONE)
            .dst_color_blend_factor(vk::BlendFactor::ONE_MINUS_SRC_ALPHA)
            .color_blend_op(vk::BlendOp::ADD)
            .src_alpha_blend_factor(vk::BlendFactor::ONE)
            .dst_alpha_blend_factor(vk::BlendFactor::ONE_MINUS_SRC_ALPHA)
            .alpha_blend_op(vk::BlendOp::ADD)
            .color_write_mask(if self.blend == Blend::Nothing { vk::ColorComponentFlags::empty() } else { vk::ColorComponentFlags::RGBA })];
        let colors: Vec<_> = kind.color.into_iter().collect();
        let blend = vk::PipelineColorBlendStateCreateInfo::default().attachments(&blends[..colors.len()]);
        let dynamic = vk::PipelineDynamicStateCreateInfo::default().dynamic_states(&[vk::DynamicState::VIEWPORT, vk::DynamicState::SCISSOR]);
        let depth_format = kind.depth.unwrap_or(vk::Format::UNDEFINED);
        let has_marks = kind.depth.is_some_and(|format| crate::formats::aspects(format).contains(vk::ImageAspectFlags::STENCIL));
        let mut targets = vk::PipelineRenderingCreateInfo::default()
            .color_attachment_formats(&colors)
            .depth_attachment_format(depth_format)
            .stencil_attachment_format(if has_marks { depth_format } else { vk::Format::UNDEFINED });
        let about = vk::GraphicsPipelineCreateInfo::default()
            .stages(&stages)
            .vertex_input_state(&vertices)
            .input_assembly_state(&assembly)
            .viewport_state(&area)
            .rasterization_state(&raster)
            .multisample_state(&samples)
            .depth_stencil_state(&depth)
            .color_blend_state(&blend)
            .dynamic_state(&dynamic)
            .layout(self.places.all)
            .push_next(&mut targets);
        // SAFETY: every structure outlives the call.
        let made = unsafe { device.raw().create_graphics_pipelines(device.cache, &[about], None) };
        let pipeline = device.noted(made.map_err(|(_, error)| error)).tried("compiling a program for the graphics card")?;
        device.name(pipeline[0], &self.name);
        Ok(pipeline[0])
    }
}

impl Drop for Program {
    fn drop(&mut self) {
        for (_, pipeline) in self.made.get_mut().unwrap_or_else(PoisonError::into_inner) {
            // SAFETY: the work of the card holds on to the program.
            unsafe { self.places.device.raw().destroy_pipeline(*pipeline, None) };
        }
    }
}

/// What is beyond the edges of an image.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Edge {
    /// The colour of the edge.
    Same,
    /// The image again.
    Repeat,
    /// Black.
    Black,
}

/// How a program looks at an image.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SamplerRequest {
    /// Beyond the left and the right edge.
    pub across: Edge,
    /// Above and below.
    pub down: Edge,
    /// Most texels in one direction for things seen from the side; 1 for a plain
    /// linear one.
    pub anisotropy: u32,
}

/// How a program looks at an image: always linear, between levels too.
pub struct Sampler {
    device: Arc<Device>,
    pub(crate) raw: vk::Sampler,
}

impl Sampler {
    /// Make one.
    pub fn new(device: &Arc<Device>, request: SamplerRequest) -> Result<Arc<Self>> {
        let edge = |edge| match edge {
            Edge::Same => vk::SamplerAddressMode::CLAMP_TO_EDGE,
            Edge::Repeat => vk::SamplerAddressMode::REPEAT,
            Edge::Black => vk::SamplerAddressMode::CLAMP_TO_BORDER,
        };
        let most = if device.is_anisotropic() { (request.anisotropy as f32).min(device.limits().max_sampler_anisotropy) } else { 1.0 };
        let about = vk::SamplerCreateInfo::default()
            .mag_filter(vk::Filter::LINEAR)
            .min_filter(vk::Filter::LINEAR)
            .mipmap_mode(vk::SamplerMipmapMode::LINEAR)
            .address_mode_u(edge(request.across))
            .address_mode_v(edge(request.down))
            .address_mode_w(vk::SamplerAddressMode::CLAMP_TO_EDGE)
            .anisotropy_enable(most > 1.0)
            .max_anisotropy(most.max(1.0))
            .border_color(vk::BorderColor::FLOAT_OPAQUE_BLACK)
            .max_lod(vk::LOD_CLAMP_NONE);
        // SAFETY: the description outlives the call.
        let raw = device.noted(unsafe { device.raw().create_sampler(&about, None) }).tried("making a sampler")?;
        Ok(Arc::new(Self { device: Arc::clone(device), raw }))
    }
}

impl Drop for Sampler {
    fn drop(&mut self) {
        // SAFETY: the work of the card holds on to it.
        unsafe { self.device.raw().destroy_sampler(self.raw, None) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A program with one binding: a pointer to `kind`, whose words are given.
    fn code(binding: u32, kind: &[u32]) -> Vec<u32> {
        let mut words = vec![0x0723_0203, 0x0001_0300, 0, 100, 0];
        words.extend([4 << 16 | 71, 3, 33, binding]);
        words.extend([4 << 16 | 71, 3, 34, 0]);
        words.extend(kind);
        words.extend([4 << 16 | 32, 2, 0, 1]);
        words.extend([4 << 16 | 59, 2, 3, 0]);
        words
    }

    #[test]
    fn what_a_program_uses_is_read_from_its_code() {
        let image = |array| [9 << 16 | 25, 1, 50, 1, 2, array, 0, 1, 0];
        assert_eq!(slots(&code(11, &image(1))).unwrap().images, [None, Some(true), None, None]);
        assert_eq!(slots(&code(10, &image(0))).unwrap().images, [Some(false), None, None, None]);
        assert_eq!(slots(&code(21, &[2 << 16 | 26, 1])).unwrap().samplers, [false, true]);
        let structure = [3 << 16 | 30, 1, 60];
        assert_eq!(slots(&code(1, &structure)).unwrap().constants, [false, true, false]);
        // Places that nobody fills.
        assert!(slots(&code(14, &image(0))).is_err());
        assert!(slots(&code(5, &structure)).is_err());
        assert!(slots(&code(1, &image(0))).is_err());
    }

    #[test]
    fn damaged_code_is_refused() {
        assert!(slots(&[]).is_err() && slots(&[0x0723_0203]).is_err() && slots(&[1; 20]).is_err());
        let whole = code(10, &[2 << 16 | 26, 1]);
        assert!(slots(&whole[..whole.len() - 1]).unwrap_err().contains("middle"));
        assert!(slots(&[0x0723_0203, 0, 0, 0, 0, 0]).unwrap_err().contains("middle"));
    }
}
