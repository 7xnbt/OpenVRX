//! Drawing with Vulkan.
//!
//! Instance and device come about as one of the two extensions says, and have
//! nothing but what that gives them.  Khronos' validation layer watches where
//! it is installed, the order of the work on the GPU included.

use std::cell::RefCell;
use std::ffi::{c_char, c_void, CStr, CString};
use std::sync::Mutex;

use ash::vk::{self, Handle};
use openvrx_client::graphics::vulkan::card_number;
use openvrx_openxr::sys::*;

use super::{Painter, Part};
use crate::app::PATIENCE;
use crate::call;
use crate::world::World;
use crate::xr::{list, long_text, ok, Functions};

const VALIDATION: &CStr = c"VK_LAYER_KHRONOS_validation";

/// Formats, and the `DXGI_FORMAT` whose pixels have the same bytes.
const FORMATS: [(vk::Format, u32); 9] = [
    (vk::Format::R8G8B8A8_SRGB, 29),
    (vk::Format::B8G8R8A8_SRGB, 91),
    (vk::Format::R16G16B16A16_SFLOAT, 10),
    (vk::Format::A2B10G10R10_UNORM_PACK32, 24),
    (vk::Format::B10G11R11_UFLOAT_PACK32, 26),
    (vk::Format::R8G8B8A8_UNORM, 28),
    (vk::Format::B8G8R8A8_UNORM, 87),
    (vk::Format::D32_SFLOAT, 40),
    (vk::Format::D16_UNORM, 55),
];

/// What the validation layer found wrong.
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

/// Who makes instance and device.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Maker {
    /// The program, after it has asked what the runtime needs
    /// (`XR_KHR_vulkan_enable`).
    Program,
    /// The runtime, after the program has said what it wants
    /// (`XR_KHR_vulkan_enable2`).
    Runtime,
}

/// What the GPU needs until it is done with a drawing.
struct Pending {
    buffer: vk::CommandBuffer,
    fence: vk::Fence,
    view: vk::ImageView,
    framebuffer: vk::Framebuffer,
    pass: vk::RenderPass,
}

/// The names in a text that lists them with spaces between.
fn names(list: &str) -> Vec<CString> {
    list.split(' ').map(|name| CString::new(name).expect("the name of an extension")).collect()
}

/// A question to OpenXR about this instance and headset.
#[derive(Clone, Copy)]
struct Asking<'a> {
    xr: &'a Functions,
    instance: XrInstance,
    system: XrSystemId,
    maker: Maker,
}

impl Asking<'_> {
    /// Whether this version of Vulkan will do.
    fn allows(&self, version: XrVersion) -> bool {
        let (xr, mut found) = (self.xr, XrGraphicsRequirementsVulkanKHR::default());
        ok(match self.maker {
            Maker::Program => call!(xr.xrGetVulkanGraphicsRequirementsKHR(self.instance, self.system, &mut found)),
            Maker::Runtime => call!(xr.xrGetVulkanGraphicsRequirements2KHR(self.instance, self.system, &mut found)),
        });
        (found.min_api_version_supported..=found.max_api_version_supported).contains(&version)
    }

    /// Create an instance.
    fn make_instance(&self, entry: &ash::Entry, info: &vk::InstanceCreateInfo<'_>) -> Result<vk::Instance, vk::Result> {
        let xr = self.xr;
        if self.maker == Maker::Runtime {
            let wish = XrVulkanInstanceCreateInfoKHR {
                system_id: self.system,
                pfn_get_instance_proc_addr: entry.static_fn().get_instance_proc_addr as *mut c_void,
                vulkan_create_info: (&raw const *info).cast(),
                ..Default::default()
            };
            let (mut made, mut result) = (std::ptr::null_mut(), i32::MIN);
            ok(call!(xr.xrCreateVulkanInstanceKHR(self.instance, &wish, &mut made, &mut result)));
            return vk::Result::from_raw(result).result_with_success(vk::Instance::from_raw(made as u64));
        }
        let needed = long_text(|capacity, count, room| call!(xr.xrGetVulkanInstanceExtensionsKHR(self.instance, self.system, capacity, count, room)));
        let needed = names(&needed);
        let given = unsafe { info.pp_enabled_extension_names.as_ref() }
            .map_or(&[][..], |_| unsafe { std::slice::from_raw_parts(info.pp_enabled_extension_names, info.enabled_extension_count as usize) });
        let all: Vec<*const c_char> = given.iter().copied().chain(needed.iter().map(|name| name.as_ptr())).collect();
        unsafe { entry.create_instance(&info.enabled_extension_names(&all), None) }.map(|instance| instance.handle())
    }

    /// The graphics card to use.
    fn card(&self, vulkan: vk::Instance) -> vk::PhysicalDevice {
        let (xr, vulkan) = (self.xr, vulkan.as_raw() as *mut c_void);
        let mut card = std::ptr::null_mut();
        ok(match self.maker {
            Maker::Program => call!(xr.xrGetVulkanGraphicsDeviceKHR(self.instance, self.system, vulkan, &mut card)),
            Maker::Runtime => {
                let info = XrVulkanGraphicsDeviceGetInfoKHR { system_id: self.system, vulkan_instance: vulkan, ..Default::default() };
                call!(xr.xrGetVulkanGraphicsDevice2KHR(self.instance, &info, &mut card))
            }
        });
        vk::PhysicalDevice::from_raw(card as u64)
    }

    /// Create a device.
    fn make_device(
        &self,
        entry: &ash::Entry,
        instance: &ash::Instance,
        card: vk::PhysicalDevice,
        info: vk::DeviceCreateInfo<'_>,
    ) -> Result<ash::Device, vk::Result> {
        let xr = self.xr;
        if self.maker == Maker::Runtime {
            let wish = XrVulkanDeviceCreateInfoKHR {
                system_id: self.system,
                pfn_get_instance_proc_addr: entry.static_fn().get_instance_proc_addr as *mut c_void,
                vulkan_physical_device: card.as_raw() as *mut c_void,
                vulkan_create_info: (&raw const info).cast(),
                ..Default::default()
            };
            let (mut made, mut result) = (std::ptr::null_mut(), i32::MIN);
            // Some other graphics card; nobody looks behind the pointer.
            let wrong = XrVulkanDeviceCreateInfoKHR { vulkan_physical_device: std::ptr::dangling_mut(), ..wish };
            let refused = call!(xr.xrCreateVulkanDeviceKHR(self.instance, &wrong, &mut made, &mut result));
            assert_eq!((refused, made), (XrResult::ERROR_HANDLE_INVALID, std::ptr::null_mut()));
            ok(call!(xr.xrCreateVulkanDeviceKHR(self.instance, &wish, &mut made, &mut result)));
            let made = vk::Result::from_raw(result).result_with_success(vk::Device::from_raw(made as u64))?;
            return Ok(unsafe { ash::Device::load(instance.fp_v1_0(), made) });
        }
        let needed = long_text(|capacity, count, room| call!(xr.xrGetVulkanDeviceExtensionsKHR(self.instance, self.system, capacity, count, room)));
        let needed = names(&needed);
        let needed: Vec<*const c_char> = needed.iter().map(|name| name.as_ptr()).collect();
        unsafe { instance.create_device(card, &info.enabled_extension_names(&needed), None) }
    }
}

/// Whether Vulkan has the graphics card with this number, and which one it is.
fn find_card(entry: &ash::Entry, instance: &ash::Instance, number: u64) -> Option<vk::PhysicalDevice> {
    // The extension is one that the runtime needs, so it is there.
    let functions = ash::khr::get_physical_device_properties2::Instance::new(entry, instance);
    let cards = unsafe { instance.enumerate_physical_devices() }.expect("the graphics cards");
    cards.into_iter().find(|card| {
        let mut id = vk::PhysicalDeviceIDProperties::default();
        let mut properties = vk::PhysicalDeviceProperties2::default().push_next(&mut id);
        unsafe { functions.get_physical_device_properties2(*card, &mut properties) };
        card_number(&id) == Some(number)
    })
}

/// A Vulkan device and its queue.
pub struct Vulkan {
    // Has the library that everything else is from.
    _entry: ash::Entry,
    instance: ash::Instance,
    debug: Option<(ash::ext::debug_utils::Instance, vk::DebugUtilsMessengerEXT)>,
    device: ash::Device,
    queue: vk::Queue,
    pool: vk::CommandPool,
    pending: RefCell<Vec<Pending>>,
    binding: XrGraphicsBindingVulkanKHR,
}

impl Vulkan {
    /// A device on the graphics card that the runtime names.
    pub fn new(xr: &Functions, instance: XrInstance, system: XrSystemId, maker: Maker) -> Self {
        // Overlays, recorders and the like of the user's are not what is
        // tested here.
        std::env::set_var("VK_LOADER_LAYERS_DISABLE", "~implicit~");
        let entry = unsafe { ash::Entry::load() }.unwrap_or_else(|error| World.skip(&format!("there is no Vulkan here: {error}")));
        let asking = Asking { xr, instance, system, maker };
        // A program that makes its own device may still use the very first
        // version, where nothing but the extensions helps.
        let (wanted, version) = match maker {
            Maker::Program => (make_version(1, 0, 0), vk::API_VERSION_1_0),
            Maker::Runtime => (make_version(1, 3, 0), vk::API_VERSION_1_3),
        };
        assert!(asking.allows(wanted));
        unsafe {
            let layers = entry.enumerate_instance_layer_properties().expect("layers");
            let validated = layers.iter().any(|layer| layer.layer_name_as_c_str() == Ok(VALIDATION));
            let app = vk::ApplicationInfo::default().api_version(version);
            let mut info = vk::InstanceCreateInfo::default().application_info(&app);
            let mut early = messenger();
            let synchronization = [vk::ValidationFeatureEnableEXT::SYNCHRONIZATION_VALIDATION];
            let mut features = vk::ValidationFeaturesEXT::default().enabled_validation_features(&synchronization);
            let names = [VALIDATION.as_ptr()];
            let extensions = [c"VK_EXT_debug_utils".as_ptr(), c"VK_EXT_validation_features".as_ptr()];
            if validated {
                info = info.enabled_layer_names(&names).enabled_extension_names(&extensions).push_next(&mut features).push_next(&mut early);
            } else {
                eprintln!("skipped: the messages of Vulkan's validation layer, which isn't installed");
            }
            let vulkan = match asking.make_instance(&entry, &info) {
                Ok(vulkan) => ash::Instance::load(entry.static_fn(), vulkan),
                Err(error) => World.skip(&format!("no instance of Vulkan: {error}")),
            };
            let debug = validated.then(|| {
                let debug = ash::ext::debug_utils::Instance::new(&entry, &vulkan);
                let messenger = debug.create_debug_utils_messenger(&messenger(), None).expect("messages");
                (debug, messenger)
            });
            let Some(card) = find_card(&entry, &vulkan, World.adapter()) else {
                World.skip("Vulkan doesn't have the compositor's graphics card");
            };
            assert_eq!(asking.card(vulkan.handle()), card, "the graphics card that drives the headset");

            let families = vulkan.get_physical_device_queue_family_properties(card);
            let family = families.iter().position(|f| f.queue_flags.contains(vk::QueueFlags::GRAPHICS)).expect("a queue for graphics") as u32;
            let priorities = [1.0];
            let queues = [vk::DeviceQueueCreateInfo::default().queue_family_index(family).queue_priorities(&priorities)];
            let info = vk::DeviceCreateInfo::default().queue_create_infos(&queues);
            let device = asking.make_device(&entry, &vulkan, card, info).expect("a device");
            let pool = vk::CommandPoolCreateInfo::default().queue_family_index(family);
            let binding = XrGraphicsBindingVulkanKHR {
                instance: vulkan.handle().as_raw() as *mut c_void,
                physical_device: card.as_raw() as *mut c_void,
                device: device.handle().as_raw() as *mut c_void,
                queue_family_index: family,
                queue_index: 0,
                ..Default::default()
            };
            Self {
                _entry: entry,
                instance: vulkan,
                debug,
                queue: device.get_device_queue(family, 0),
                pool: device.create_command_pool(&pool, None).expect("a command pool"),
                device,
                pending: RefCell::default(),
                binding,
            }
        }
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
            self.device.destroy_framebuffer(pending.framebuffer, None);
            self.device.destroy_render_pass(pending.pass, None);
            self.device.destroy_image_view(pending.view, None);
            false
        });
    }

    /// Fill a rectangle: a render pass that only covers it begins with that.
    /// The GPU gets the work, and nobody waits for it.
    fn clear(&self, part: &Part, aspect: vk::ImageAspectFlags, value: vk::ClearValue) {
        self.tidy(false);
        // What OpenXR promises, and wants back.
        let layout = if aspect == vk::ImageAspectFlags::DEPTH {
            vk::ImageLayout::DEPTH_STENCIL_ATTACHMENT_OPTIMAL
        } else {
            vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL
        };
        let format = vk::Format::from_raw(part.format as i32);
        let [x, y, width, height] = part.rect;
        unsafe {
            let range = vk::ImageSubresourceRange::default().aspect_mask(aspect).base_mip_level(part.mip).level_count(1);
            let view = vk::ImageViewCreateInfo::default()
                .image(vk::Image::from_raw(part.image))
                .view_type(vk::ImageViewType::TYPE_2D)
                .format(format)
                .subresource_range(range.base_array_layer(part.slice).layer_count(1));
            let view = self.device.create_image_view(&view, None).expect("a view");
            let attachments = [vk::AttachmentDescription::default()
                .format(format)
                .samples(vk::SampleCountFlags::TYPE_1)
                .load_op(vk::AttachmentLoadOp::CLEAR)
                .store_op(vk::AttachmentStoreOp::STORE)
                .stencil_load_op(vk::AttachmentLoadOp::DONT_CARE)
                .stencil_store_op(vk::AttachmentStoreOp::DONT_CARE)
                .initial_layout(layout)
                .final_layout(layout)];
            let reference = vk::AttachmentReference::default().attachment(0).layout(layout);
            let colours = [reference];
            let subpass = vk::SubpassDescription::default();
            let subpass = if aspect == vk::ImageAspectFlags::DEPTH {
                subpass.depth_stencil_attachment(&reference)
            } else {
                subpass.color_attachments(&colours)
            };
            // One rectangle after the other.
            let stages = vk::PipelineStageFlags::COLOR_ATTACHMENT_OUTPUT
                | vk::PipelineStageFlags::EARLY_FRAGMENT_TESTS
                | vk::PipelineStageFlags::LATE_FRAGMENT_TESTS;
            let writes = vk::AccessFlags::COLOR_ATTACHMENT_WRITE | vk::AccessFlags::DEPTH_STENCIL_ATTACHMENT_WRITE;
            let in_turn = [vk::SubpassDependency::default()
                .src_subpass(vk::SUBPASS_EXTERNAL)
                .dst_subpass(0)
                .src_stage_mask(stages)
                .dst_stage_mask(stages)
                .src_access_mask(writes)
                .dst_access_mask(writes)];
            let subpasses = [subpass];
            let pass = vk::RenderPassCreateInfo::default().attachments(&attachments).subpasses(&subpasses).dependencies(&in_turn);
            let pass = self.device.create_render_pass(&pass, None).expect("a render pass");
            let views = [view];
            let framebuffer =
                vk::FramebufferCreateInfo::default().render_pass(pass).attachments(&views).width(x + width).height(y + height).layers(1);
            let framebuffer = self.device.create_framebuffer(&framebuffer, None).expect("a framebuffer");
            let buffer = vk::CommandBufferAllocateInfo::default().command_pool(self.pool).command_buffer_count(1);
            let buffer = self.device.allocate_command_buffers(&buffer).expect("a command buffer")[0];
            let fence = self.device.create_fence(&vk::FenceCreateInfo::default(), None).expect("a fence");

            let once = vk::CommandBufferBeginInfo::default().flags(vk::CommandBufferUsageFlags::ONE_TIME_SUBMIT);
            self.device.begin_command_buffer(buffer, &once).expect("an open command buffer");
            let area = vk::Rect2D { offset: vk::Offset2D { x: x as i32, y: y as i32 }, extent: vk::Extent2D { width, height } };
            let values = [value];
            let begin = vk::RenderPassBeginInfo::default().render_pass(pass).framebuffer(framebuffer).render_area(area).clear_values(&values);
            self.device.cmd_begin_render_pass(buffer, &begin, vk::SubpassContents::INLINE);
            self.device.cmd_end_render_pass(buffer);
            self.device.end_command_buffer(buffer).expect("a valid command buffer");
            let buffers = [buffer];
            self.device.queue_submit(self.queue, &[vk::SubmitInfo::default().command_buffers(&buffers)], fence).expect("a queue that works");
            self.pending.borrow_mut().push(Pending { buffer, fence, view, framebuffer, pass });
        }
    }
}

impl Painter for Vulkan {
    fn binding(&self) -> *const c_void {
        (&raw const self.binding).cast()
    }

    fn images(&self, xr: &Functions, swapchain: XrSwapchain) -> Vec<u64> {
        let images = list(XrSwapchainImageVulkanKHR::default(), |capacity, count, room| {
            call!(xr.xrEnumerateSwapchainImages(swapchain, capacity, count, room.cast()))
        });
        images.iter().map(|image| image.image).collect()
    }

    fn fill(&self, part: &Part, colour: [f32; 4]) {
        self.clear(part, vk::ImageAspectFlags::COLOR, vk::ClearValue { color: vk::ClearColorValue { float32: colour } });
    }

    fn fill_depth(&self, part: &Part, depth: f32) {
        let value = vk::ClearValue { depth_stencil: vk::ClearDepthStencilValue { depth, stencil: 0 } };
        self.clear(part, vk::ImageAspectFlags::DEPTH, value);
    }

    fn colour_format(&self) -> i64 {
        i64::from(vk::Format::R8G8B8A8_SRGB.as_raw())
    }

    fn depth_format(&self) -> i64 {
        i64::from(vk::Format::D32_SFLOAT.as_raw())
    }

    fn dxgi(&self, format: i64) -> u32 {
        let found = FORMATS.iter().find(|(vulkan, _)| i64::from(vulkan.as_raw()) == format);
        found.unwrap_or_else(|| panic!("nobody knows the VkFormat {format}")).1
    }

    fn finish(&self) {
        self.tidy(true);
    }

    fn complaints(&self) -> Vec<String> {
        std::mem::take(&mut MESSAGES.lock().unwrap())
    }
}

impl Drop for Vulkan {
    /// Also finds what the runtime has forgotten to destroy: the validation
    /// layer says so when the device goes.
    fn drop(&mut self) {
        if std::thread::panicking() {
            // The session may still use the device.
            return;
        }
        self.finish();
        unsafe {
            self.device.destroy_command_pool(self.pool, None);
            self.device.destroy_device(None);
            if let Some((debug, messenger)) = &self.debug {
                debug.destroy_debug_utils_messenger(*messenger, None);
            }
            self.instance.destroy_instance(None);
        }
        let complaints = self.complaints();
        assert!(complaints.is_empty(), "Vulkan's validation complains at the end:\n{}", complaints.join("\n"));
    }
}
