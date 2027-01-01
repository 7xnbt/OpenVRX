//! A Vulkan program.

use std::cell::{Cell, RefCell};
use std::ffi::{c_char, c_void, CStr};
use std::sync::Mutex;

use ash::vk;
use openvrx_client::graphics::vulkan::{Vulkan, VulkanHandles, VulkanImage};
use openvrx_client::graphics::GraphicsDevice;
use openvrx_compositor::gpu::AdapterChoice;
use openvrx_ipc::formats::{self, FORMATS};

use crate::checks::{self, Own, Program, Shape, Target};
use crate::pixels::Colour;
use crate::skipped;
use crate::stage::{Stage, PATIENCE};

const VALIDATION: &CStr = c"VK_LAYER_KHRONOS_validation";

/// What the validation layer found wrong.  Only one test at a time has a
/// [`Stage`] and so a device.
static MESSAGES: Mutex<Vec<String>> = Mutex::new(Vec::new());

unsafe extern "system" fn on_message(
    _severity: vk::DebugUtilsMessageSeverityFlagsEXT,
    _kind: vk::DebugUtilsMessageTypeFlagsEXT,
    data: *const vk::DebugUtilsMessengerCallbackDataEXT<'_>,
    _user: *mut c_void,
) -> vk::Bool32 {
    let text = CStr::from_ptr((*data).p_message).to_string_lossy().into_owned();
    MESSAGES.lock().unwrap().push(text);
    vk::FALSE
}

fn messenger() -> vk::DebugUtilsMessengerCreateInfoEXT<'static> {
    vk::DebugUtilsMessengerCreateInfoEXT::default()
        .message_severity(vk::DebugUtilsMessageSeverityFlagsEXT::ERROR | vk::DebugUtilsMessageSeverityFlagsEXT::WARNING)
        .message_type(vk::DebugUtilsMessageTypeFlagsEXT::VALIDATION)
        .pfn_user_callback(Some(on_message))
}

/// What a command buffer needs until the GPU is done with it.
struct Pending {
    buffer: vk::CommandBuffer,
    fence: vk::Fence,
    views: Vec<vk::ImageView>,
    framebuffers: Vec<vk::Framebuffer>,
    passes: Vec<vk::RenderPass>,
}

struct Game {
    // `None` only while everything is taken down.
    graphics: Option<Vulkan>,
    _entry: ash::Entry,
    instance: ash::Instance,
    debug: Option<(ash::ext::debug_utils::Instance, vk::DebugUtilsMessengerEXT)>,
    physical: vk::PhysicalDevice,
    device: ash::Device,
    queue: vk::Queue,
    pool: vk::CommandPool,
    pending: RefCell<Vec<Pending>>,
    version: u32,
    cleared: Cell<u32>,
}

impl Game {
    /// A program for this version of Vulkan on the compositor's graphics
    /// card.  `None` when there is no Vulkan for it.
    fn new(stage: &Stage, version: u32) -> Option<Self> {
        // Overlays, recorders and the like of the user's are not what is
        // tested here.
        std::env::set_var("VK_LOADER_LAYERS_DISABLE", "~implicit~");
        let entry = match unsafe { ash::Entry::load() } {
            Ok(entry) => entry,
            Err(error) => {
                skipped(&format!("there is no Vulkan here: {error}"));
                return None;
            }
        };
        unsafe {
            let layers = entry.enumerate_instance_layer_properties().expect("layers");
            let validated = layers.iter().any(|layer| layer.layer_name_as_c_str() == Ok(VALIDATION));
            if !validated {
                skipped("the messages of Vulkan's validation layer, which isn't installed");
            }
            let mut extensions: Vec<*const c_char> = Vulkan::instance_extensions().iter().map(|e| e.as_ptr()).collect();
            let app = vk::ApplicationInfo::default().api_version(version);
            let mut info = vk::InstanceCreateInfo::default().application_info(&app);
            let mut early = messenger();
            let synchronization = [vk::ValidationFeatureEnableEXT::SYNCHRONIZATION_VALIDATION];
            let mut features = vk::ValidationFeaturesEXT::default().enabled_validation_features(&synchronization);
            let names = [VALIDATION.as_ptr()];
            if validated {
                extensions.extend([c"VK_EXT_debug_utils".as_ptr(), c"VK_EXT_validation_features".as_ptr()]);
                info = info.enabled_layer_names(&names).push_next(&mut features).push_next(&mut early);
            }
            let info = info.enabled_extension_names(&extensions);
            let instance = match entry.create_instance(&info, None) {
                Ok(instance) => instance,
                Err(error) => {
                    skipped(&format!("no instance of Vulkan: {error}"));
                    return None;
                }
            };
            let debug = validated.then(|| {
                let debug = ash::ext::debug_utils::Instance::new(&entry, &instance);
                let messenger = debug.create_debug_utils_messenger(&messenger(), None).expect("messages");
                (debug, messenger)
            });
            let physical = match Vulkan::physical_device(instance.handle(), stage.luid()) {
                Ok(physical) => physical,
                Err(error) => {
                    skipped(&format!("{error}"));
                    return None;
                }
            };
            let family = instance.get_physical_device_queue_family_properties(physical);
            let family = family.iter().position(|f| f.queue_flags.contains(vk::QueueFlags::GRAPHICS)).expect("a queue for graphics") as u32;
            let priorities = [1.0];
            let queues = [vk::DeviceQueueCreateInfo::default().queue_family_index(family).queue_priorities(&priorities)];
            let extensions: Vec<*const c_char> = Vulkan::device_extensions().iter().map(|e| e.as_ptr()).collect();
            let info = vk::DeviceCreateInfo::default().queue_create_infos(&queues).enabled_extension_names(&extensions);
            let device = instance.create_device(physical, &info, None).expect("a device");
            let queue = device.get_device_queue(family, 0);
            let pool = vk::CommandPoolCreateInfo::default().queue_family_index(family);
            let handles =
                VulkanHandles { instance: instance.handle(), physical_device: physical, device: device.handle(), queue, queue_family: family };
            Some(Self {
                graphics: Some(Vulkan::new(handles).expect("a usable device")),
                _entry: entry,
                debug,
                physical,
                pool: device.create_command_pool(&pool, None).expect("a command pool"),
                queue,
                instance,
                device,
                pending: RefCell::default(),
                version,
                cleared: Cell::new(0),
            })
        }
    }

    fn format(&self, format: u32) -> vk::Format {
        vk::Format::from_raw(self.graphics().native_format(format).expect("a format of Vulkan") as i32)
    }

    /// Destroy what the GPU doesn't need any more.
    fn tidy(&self, wait: bool) {
        self.pending.borrow_mut().retain(|pending| unsafe {
            if wait {
                self.device.wait_for_fences(&[pending.fence], true, PATIENCE.as_nanos() as u64).expect("the GPU finishes");
            } else if !self.device.get_fence_status(pending.fence).expect("a device that works") {
                return true;
            }
            self.device.destroy_fence(pending.fence, None);
            self.device.free_command_buffers(self.pool, &[pending.buffer]);
            pending.views.iter().for_each(|view| self.device.destroy_image_view(*view, None));
            pending.framebuffers.iter().for_each(|framebuffer| self.device.destroy_framebuffer(*framebuffer, None));
            pending.passes.iter().for_each(|pass| self.device.destroy_render_pass(*pass, None));
            false
        });
    }

    /// Draw into one layer: all of it in the first colour, or each rectangle
    /// in its own.  The GPU gets the work, and nobody waits for it.
    fn draw(&self, picture: &Picture, parts: &[(Colour, [u32; 4])]) {
        self.tidy(false);
        let depth = formats::find(picture.format).unwrap().depth;
        let aspect = if depth { vk::ImageAspectFlags::DEPTH } else { vk::ImageAspectFlags::COLOR };
        let (usage, layout) = if depth {
            (vk::ImageUsageFlags::DEPTH_STENCIL_ATTACHMENT, vk::ImageLayout::DEPTH_STENCIL_ATTACHMENT_OPTIMAL)
        } else {
            (vk::ImageUsageFlags::COLOR_ATTACHMENT, vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL)
        };
        let value = |colour: Colour| {
            if depth {
                vk::ClearValue { depth_stencil: vk::ClearDepthStencilValue { depth: colour[0], stencil: 0 } }
            } else {
                vk::ClearValue { color: vk::ClearColorValue { float32: colour } }
            }
        };
        unsafe {
            // A view with gamma can't do everything an image for compute
            // shaders can, and has to say so.
            let mut usage = vk::ImageViewUsageCreateInfo::default().usage(usage | vk::ImageUsageFlags::TRANSFER_SRC);
            let range = vk::ImageSubresourceRange::default().aspect_mask(aspect).base_mip_level(picture.mip).level_count(1);
            let mut view = vk::ImageViewCreateInfo::default()
                .image(picture.image)
                .view_type(vk::ImageViewType::TYPE_2D)
                .format(self.format(picture.format))
                .subresource_range(range.base_array_layer(picture.slice).layer_count(1));
            if self.version >= vk::API_VERSION_1_1 {
                view = view.push_next(&mut usage);
            }
            let view = self.device.create_image_view(&view, None).expect("a view");
            let attachments = [vk::AttachmentDescription::default()
                .format(self.format(picture.format))
                .samples(vk::SampleCountFlags::from_raw(picture.samples))
                .load_op(vk::AttachmentLoadOp::CLEAR)
                .store_op(vk::AttachmentStoreOp::STORE)
                .stencil_load_op(vk::AttachmentLoadOp::DONT_CARE)
                .stencil_store_op(vk::AttachmentStoreOp::DONT_CARE)
                .initial_layout(picture.before)
                .final_layout(picture.after)];
            let reference = vk::AttachmentReference::default().attachment(0).layout(layout);
            let colours = [reference];
            let subpass = vk::SubpassDescription::default();
            let subpasses = [if depth { subpass.depth_stencil_attachment(&reference) } else { subpass.color_attachments(&colours) }];
            let pass = vk::RenderPassCreateInfo::default().attachments(&attachments).subpasses(&subpasses);
            let pass = self.device.create_render_pass(&pass, None).expect("a render pass");
            let views = [view];
            let framebuffer = vk::FramebufferCreateInfo::default()
                .render_pass(pass)
                .attachments(&views)
                .width(picture.width)
                .height(picture.height)
                .layers(1);
            let framebuffer = self.device.create_framebuffer(&framebuffer, None).expect("a framebuffer");
            let buffer = vk::CommandBufferAllocateInfo::default().command_pool(self.pool).command_buffer_count(1);
            let buffer = self.device.allocate_command_buffers(&buffer).expect("a command buffer")[0];
            let fence = self.device.create_fence(&vk::FenceCreateInfo::default(), None).expect("a fence");

            let once = vk::CommandBufferBeginInfo::default().flags(vk::CommandBufferUsageFlags::ONE_TIME_SUBMIT);
            self.device.begin_command_buffer(buffer, &once).expect("an open command buffer");
            let whole = vk::Rect2D::default().extent(vk::Extent2D { width: picture.width, height: picture.height });
            let values = [value(parts[0].0)];
            let begin = vk::RenderPassBeginInfo::default().render_pass(pass).framebuffer(framebuffer).render_area(whole).clear_values(&values);
            self.device.cmd_begin_render_pass(buffer, &begin, vk::SubpassContents::INLINE);
            for (colour, [x, y, width, height]) in parts.iter().skip(1) {
                let clear = vk::ClearAttachment::default().aspect_mask(aspect).color_attachment(0).clear_value(value(*colour));
                let rect = vk::Rect2D {
                    offset: vk::Offset2D { x: *x as i32, y: *y as i32 },
                    extent: vk::Extent2D { width: *width, height: *height },
                };
                self.device.cmd_clear_attachments(buffer, &[clear], &[vk::ClearRect { rect, base_array_layer: 0, layer_count: 1 }]);
            }
            self.device.cmd_end_render_pass(buffer);
            self.device.end_command_buffer(buffer).expect("a valid command buffer");
            let buffers = [buffer];
            self.device.queue_submit(self.queue, &[vk::SubmitInfo::default().command_buffers(&buffers)], fence).expect("a queue that works");
            self.cleared.set(self.cleared.get() + 1);
            self.pending.borrow_mut().push(Pending { buffer, fence, views: vec![view], framebuffers: vec![framebuffer], passes: vec![pass] });
        }
    }
}

/// One layer of one level of an image, and the layouts around the drawing.
struct Picture {
    image: vk::Image,
    format: u32,
    samples: u32,
    width: u32,
    height: u32,
    mip: u32,
    slice: u32,
    before: vk::ImageLayout,
    after: vk::ImageLayout,
}

/// An image of the program's own, with what OpenVR programs say about it.
struct OwnImage {
    device: ash::Device,
    memory: vk::DeviceMemory,
    description: Box<VulkanImage>,
}

impl Drop for OwnImage {
    fn drop(&mut self) {
        unsafe {
            self.device.device_wait_idle().expect("the GPU finishes");
            self.device.destroy_image(self.description.image, None);
            self.device.free_memory(self.memory, None);
        }
    }
}

impl Program for Game {
    fn graphics(&self) -> &dyn GraphicsDevice {
        self.graphics.as_ref().expect("there until the end")
    }

    fn clear(&self, target: Target, colour: Colour) {
        let depth = formats::find(target.format).unwrap().depth;
        // What OpenXR promises, and wants back.
        let layout = if depth { vk::ImageLayout::DEPTH_STENCIL_ATTACHMENT_OPTIMAL } else { vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL };
        let picture = Picture {
            image: vk::Handle::from_raw(target.image),
            format: target.format,
            samples: 1,
            width: target.width,
            height: target.height,
            mip: target.mip,
            slice: target.slice,
            before: layout,
            after: layout,
        };
        self.draw(&picture, &[(colour, [0; 4])]);
    }

    fn own_texture(&self, shape: &Shape) -> Option<Own> {
        let depth = formats::find(shape.format).unwrap().depth;
        let samples = vk::SampleCountFlags::from_raw(shape.samples);
        let usage = if depth { vk::ImageUsageFlags::DEPTH_STENCIL_ATTACHMENT } else { vk::ImageUsageFlags::COLOR_ATTACHMENT };
        let usage = usage | vk::ImageUsageFlags::TRANSFER_SRC;
        let format = self.format(shape.format);
        let (kind, tiling, flags) = (vk::ImageType::TYPE_2D, vk::ImageTiling::OPTIMAL, vk::ImageCreateFlags::empty());
        unsafe {
            let possible = self.instance.get_physical_device_image_format_properties(self.physical, format, kind, tiling, usage, flags).ok()?;
            if !possible.sample_counts.contains(samples) {
                return None;
            }
            let info = vk::ImageCreateInfo::default()
                .image_type(kind)
                .format(format)
                .extent(vk::Extent3D { width: shape.width, height: shape.height, depth: 1 })
                .mip_levels(1)
                .array_layers(shape.slices)
                .samples(samples)
                .tiling(tiling)
                .usage(usage);
            let image = self.device.create_image(&info, None).expect("an image");
            let needs = self.device.get_image_memory_requirements(image);
            let memory = self.instance.get_physical_device_memory_properties(self.physical);
            let on_card = |i: &u32| memory.memory_types[*i as usize].property_flags.contains(vk::MemoryPropertyFlags::DEVICE_LOCAL);
            let index = (0..memory.memory_type_count).filter(|i| needs.memory_type_bits & 1 << i != 0).find(on_card).expect("a type of memory");
            let info = vk::MemoryAllocateInfo::default().allocation_size(needs.size).memory_type_index(index);
            let memory = self.device.allocate_memory(&info, None).expect("memory");
            self.device.bind_image_memory(image, memory, 0).expect("an image with memory");
            // What OpenVR asks for.
            let layout = vk::ImageLayout::TRANSFER_SRC_OPTIMAL;
            for slice in 0..shape.slices {
                let picture = Picture {
                    image,
                    format: shape.format,
                    samples: shape.samples,
                    width: shape.width,
                    height: shape.height,
                    mip: 0,
                    slice,
                    before: vk::ImageLayout::UNDEFINED,
                    after: layout,
                };
                let quarters = shape.quarters(slice);
                // The first one fills everything, the others cover it.
                self.draw(&picture, &quarters);
            }
            let description = Box::new(VulkanImage {
                image,
                format,
                width: shape.width,
                height: shape.height,
                // Both 0 and 1 mean that there is one.
                array_size: if shape.slices > 1 { shape.slices } else { 0 },
                samples: if shape.samples > 1 { shape.samples } else { 0 },
                layout,
            });
            let texture = std::ptr::from_ref(&*description).cast_mut().cast();
            Some(Own { texture, _keep: Box::new(OwnImage { device: self.device.clone(), memory, description }) })
        }
    }

    fn complaints(&self) -> Vec<String> {
        std::mem::take(&mut MESSAGES.lock().unwrap())
    }
}

impl Drop for Game {
    /// Also finds what the library has forgotten to destroy: the validation
    /// layer says so when the device goes.
    fn drop(&mut self) {
        drop(self.graphics.take());
        self.tidy(true);
        unsafe {
            self.device.destroy_command_pool(self.pool, None);
            self.device.destroy_device(None);
            if let Some((debug, messenger)) = &self.debug {
                debug.destroy_debug_utils_messenger(*messenger, None);
            }
            self.instance.destroy_instance(None);
        }
        let complaints = std::mem::take(&mut *MESSAGES.lock().unwrap());
        if !std::thread::panicking() {
            assert!(complaints.is_empty(), "the validation complains at the end:\n{}", complaints.join("\n"));
        }
    }
}

/// Microsoft's software renderer can't share textures with Vulkan, Mesa's can.
#[cfg(windows)]
const CARD: AdapterChoice = AdapterChoice::First;
#[cfg(not(windows))]
const CARD: AdapterChoice = AdapterChoice::Software;

/// Run a test on a graphics card that has Vulkan.
fn on_card(key: &str, version: u32, test: impl Fn(&Stage, &Game)) {
    let stage = Stage::open(key, CARD);
    if let Some(game) = Game::new(&stage, version) {
        test(&stage, &game);
        assert!(game.cleared.get() > 0);
    }
}

#[test]
fn both_eyes_arrive() {
    // With Vulkan 1.0 only the extensions the library asks for are there.
    for version in [vk::API_VERSION_1_0, vk::API_VERSION_1_1, vk::API_VERSION_1_3] {
        on_card("vulkan.eyes", version, |stage, game| checks::both_eyes_arrive(stage, game));
    }
}

#[test]
fn every_format_arrives() {
    on_card("vulkan.formats", vk::API_VERSION_1_3, |stage, game| checks::every_format_arrives(stage, game));
}

#[test]
fn copies_arrive() {
    on_card("vulkan.copies", vk::API_VERSION_1_3, |stage, game| {
        assert!(checks::copies_arrive(stage, game, &FORMATS.map(|f| f.format)) > 50);
    });
}

#[test]
fn hundreds_of_frames_arrive() {
    on_card("vulkan.frames", vk::API_VERSION_1_1, |stage, game| checks::hundreds_of_frames_arrive(stage, game, formats::RGBA8));
}
