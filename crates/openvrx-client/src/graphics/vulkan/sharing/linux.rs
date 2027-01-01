//! The compositor's textures and the session's fence on a program's Vulkan
//! device, with the help of `openvrx-vulkan`, which the compositor uses too.
//!
//! Textures are images of the compositor's Vulkan device.  They come as file
//! descriptors that only the same driver understands, along with everything
//! that has to be said about them.
//!
//! The fence is a number in shared memory.  Nothing in Vulkan can write that
//! once the graphics card is done, so a thread waits for the card and writes it
//! ([`Announcer`]).

use std::ffi::{c_char, CStr, CString};
use std::sync::Arc;

use ash::vk;
use openvrx_ipc::descriptors::Contents;
use openvrx_ipc::formats as shared_formats;
use openvrx_ipc::session::{SwapchainRequest, USAGE_UNORDERED};
use openvrx_vulkan::announcer::Announcer;
use openvrx_vulkan::{card, device, share, ImageRequest, Instance};

use super::device::{refuse, Device, Image};
use super::{formats, functions, VulkanHandles};
use crate::graphics::copying::{is_depth, Texture};
use crate::handles::{Fence, Handle};
use crate::ClientError;

/// See [`super::Vulkan::instance_extensions`].
pub(super) const INSTANCE_EXTENSIONS: &[&CStr] = &[c"VK_KHR_get_physical_device_properties2", c"VK_KHR_external_memory_capabilities"];

/// See [`super::Vulkan::device_extensions`].
pub(super) const DEVICE_EXTENSIONS: &[&CStr] =
    &[c"VK_KHR_external_memory", c"VK_KHR_external_memory_fd", c"VK_KHR_get_memory_requirements2", c"VK_KHR_dedicated_allocation"];

/// How an image of the compositor lies while nobody uses it.
pub(super) const RESTING: vk::ImageLayout = vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL;

/// The number of a graphics card, if the driver tells: made of its UUID.
pub fn card_number(id: &vk::PhysicalDeviceIDProperties<'_>) -> Option<u64> {
    (id.device_uuid != [0; vk::UUID_SIZE]).then(|| card::number_of(&id.device_uuid))
}

fn failed(error: openvrx_vulkan::Error) -> ClientError {
    refuse(error)
}

/// `vkGetInstanceProcAddr`, which also finds what became a part of Vulkan 1.1
/// by its old name: a program that enabled the extensions may use Vulkan 1.0.
unsafe extern "system" fn get_instance_proc_addr(instance: vk::Instance, name: *const c_char) -> vk::PFN_vkVoidFunction {
    let entry = functions::entry().ok()?;
    // SAFETY: the caller passes a live instance and a text.
    unsafe {
        let old_name = CString::new([CStr::from_ptr(name).to_bytes(), b"KHR"].concat()).ok()?;
        entry(instance, old_name.as_ptr()).or_else(|| entry(instance, name))
    }
}

/// The program's device, as `openvrx-vulkan` knows devices.
///
/// # Safety
/// The handles must be live, belong together and outlive the device.
pub(super) unsafe fn device_of(handles: &VulkanHandles) -> Result<Arc<openvrx_vulkan::Device>, ClientError> {
    // SAFETY: passed on to the caller.  `Device::new` has found the functions
    // that Vulkan 1.1 adds, one way or the other.
    let (instance, extensions) = unsafe {
        let functions = functions::of_instance(handles.instance)?;
        // Nobody can be asked which extensions the program has enabled, but it
        // has the functions of those only.
        let shares = (functions.get_device_proc_addr)(handles.device, c"vkGetMemoryFdKHR".as_ptr()).is_some();
        let extensions: &[&CStr] = if shares { &device::TO_SHARE } else { &[] };
        (Instance::of_program(get_instance_proc_addr, handles.instance, card::LOWEST_VERSION, INSTANCE_EXTENSIONS), extensions)
    };
    // SAFETY: passed on to the caller.
    let device = unsafe {
        openvrx_vulkan::Device::of_program(instance, handles.physical_device, handles.device, handles.queue_family, handles.queue, extensions)
    };
    device.map_err(failed)
}

impl Image {
    /// Whether the driver can open a texture that was asked for like this.
    pub(super) fn can_import(device: &Device, request: &SwapchainRequest) -> Result<(), ClientError> {
        let unknown = || refuse(format_args!("there is no format like DXGI_FORMAT {}", request.format));
        let depth = is_depth(request.format);
        let mut usage = vk::ImageUsageFlags::SAMPLED | vk::ImageUsageFlags::TRANSFER_SRC | vk::ImageUsageFlags::TRANSFER_DST;
        usage |= if depth { vk::ImageUsageFlags::DEPTH_STENCIL_ATTACHMENT } else { vk::ImageUsageFlags::COLOR_ATTACHMENT };
        if request.usage & USAGE_UNORDERED != 0 && !depth {
            usage |= vk::ImageUsageFlags::STORAGE;
        }
        // As the compositor makes them.
        let family = shared_formats::find(request.format).map(|format| format.texture);
        let image = ImageRequest {
            layers: request.array_size,
            mips: request.mip_count,
            other_views: shared_formats::FORMATS.iter().filter(|format| Some(format.texture) == family).count() > 1,
            ..ImageRequest::new([request.width, request.height], formats::to_vulkan(request.format).ok_or_else(unknown)?, usage)
        };
        share::can_share(&device.shared, &image).map_err(failed)
    }

    /// Open one of the compositor's textures.
    pub(super) fn import(device: &Arc<Device>, texture: &Handle, request: &SwapchainRequest) -> Result<Self, ClientError> {
        // Vulkan takes the descriptor when it opens it.
        let copy = texture.descriptor.try_clone().map_err(|error| refuse(format_args!("cannot open a shared texture: {error}")))?;
        let image = share::open(&device.shared, Contents { descriptor: copy, about: texture.about.clone() }).map_err(failed)?;
        let made = image.request();
        let [width, height] = made.size;
        let format = formats::from_vulkan(made.format).unwrap_or_default();
        let shape = Texture { width, height, slices: made.layers, samples: made.samples, format };
        // It may have more levels, but nothing else may differ: what programs
        // copy into it counts as the format they know of.
        let wanted = (request.width, request.height, request.array_size, request.format);
        if wanted != (width, height, made.layers, format) || made.mips < request.mip_count {
            return Err(refuse(format_args!("the compositor made {made:?}, and not what was asked for: {request:?}")));
        }
        Ok(Self::of_compositor(device, image, shape))
    }
}

/// Tells the compositor how far the graphics card is.
pub(super) struct SessionFence(Announcer);

impl SessionFence {
    /// Use the session's fence on this device.
    pub(super) fn import(device: &Arc<Device>, fence: Fence) -> Result<Self, ClientError> {
        Announcer::new(&device.shared, fence.into_number()).map(Self).map_err(failed)
    }

    /// Once the graphics card is done with everything the queue was given so
    /// far, the compositor learns that `value` is reached.
    pub(super) fn signal(&self, value: u64) -> Result<(), ClientError> {
        self.0.signal(value).map_err(failed)
    }
}
