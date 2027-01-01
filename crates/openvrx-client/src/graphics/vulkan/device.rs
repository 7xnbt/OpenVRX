//! The program's device, and the images on it.

use std::sync::Arc;

use ash::vk;

use super::formats;
use super::functions::{self, DeviceFunctions, InstanceFunctions};
use super::sharing::card_number;
use super::VulkanHandles;
use crate::graphics::copying::{is_depth, Texture};
use crate::ClientError;

pub(super) fn refuse(message: impl std::fmt::Display) -> ClientError {
    ClientError::Graphics(format!("Vulkan: {message}"))
}

/// Make an error out of what a function returned, unless it is a success.
pub(super) fn check(what: &str, result: vk::Result) -> Result<(), ClientError> {
    if result == vk::Result::SUCCESS {
        Ok(())
    } else {
        Err(refuse(format_args!("{what}: {result} ({result:?})")))
    }
}

/// The program's device.
pub(super) struct Device {
    pub functions: DeviceFunctions,
    pub handle: vk::Device,
    pub queue_family: u32,
    /// The queue takes commands that draw, not only those that copy.
    pub draws: bool,
    pub(super) of_instance: InstanceFunctions,
    pub(super) physical: vk::PhysicalDevice,
    memory: vk::PhysicalDeviceMemoryProperties,
    /// The same device for the part that shares textures.
    #[cfg(target_os = "linux")]
    pub(super) shared: Arc<openvrx_vulkan::Device>,
}

impl Device {
    /// Look at the program's device.
    ///
    /// # Safety
    /// The handles must be live and belong together.
    pub(super) unsafe fn new(handles: &VulkanHandles) -> Result<Self, ClientError> {
        // SAFETY: the caller vouches for the handles; the structures are
        // filled by the functions.
        unsafe {
            let of_instance = functions::of_instance(handles.instance)?;
            let functions = functions::of_device(&of_instance, handles.device)?;
            let mut memory = vk::PhysicalDeviceMemoryProperties::default();
            (of_instance.memory_properties)(handles.physical_device, &mut memory);
            let mut count = 0;
            (of_instance.queue_family_properties)(handles.physical_device, &mut count, std::ptr::null_mut());
            let mut families = vec![vk::QueueFamilyProperties::default(); count as usize];
            (of_instance.queue_family_properties)(handles.physical_device, &mut count, families.as_mut_ptr());
            let family = families.get(handles.queue_family as usize);
            let family = family.ok_or_else(|| refuse(format_args!("the graphics card has no queue family {}", handles.queue_family)))?;
            Ok(Self {
                functions,
                handle: handles.device,
                queue_family: handles.queue_family,
                draws: family.queue_flags.contains(vk::QueueFlags::GRAPHICS),
                of_instance,
                physical: handles.physical_device,
                memory,
                #[cfg(target_os = "linux")]
                shared: super::sharing::device_of(handles)?,
            })
        }
    }

    /// Number of the graphics card, if the driver tells.
    pub(super) fn card(&self) -> Option<u64> {
        // SAFETY: the device is live.
        unsafe { card(&self.of_instance, self.physical) }
    }

    /// The best type of memory out of `allowed`: on the graphics card if
    /// there is one.
    pub(super) fn memory_type(&self, allowed: u32) -> Result<u32, ClientError> {
        let types = &self.memory.memory_types[..self.memory.memory_type_count as usize];
        (0..types.len() as u32)
            .filter(|i| allowed & (1 << i) != 0)
            .max_by_key(|i| types[*i as usize].property_flags.contains(vk::MemoryPropertyFlags::DEVICE_LOCAL))
            .ok_or_else(|| refuse("no type of memory fits a texture; is the program on another graphics card than the headset?"))
    }
}

/// # Safety
/// `physical` must be live and belong to the instance `functions` are from.
unsafe fn card(functions: &InstanceFunctions, physical: vk::PhysicalDevice) -> Option<u64> {
    let mut id = vk::PhysicalDeviceIDProperties::default();
    let mut properties = vk::PhysicalDeviceProperties2::default().push_next(&mut id);
    // SAFETY: the caller vouches for the device; the structures are complete.
    unsafe { (functions.properties2)(physical, &mut properties) };
    card_number(&id)
}

/// The graphics card with this number.
///
/// # Safety
/// `instance` must be live.
pub(super) unsafe fn find_card(instance: vk::Instance, wanted: u64) -> Result<vk::PhysicalDevice, ClientError> {
    let what = "cannot list the graphics cards";
    // SAFETY: the caller vouches for the instance, and the list has as much
    // room as it says.
    unsafe {
        let functions = functions::of_instance(instance)?;
        let mut count = 0;
        check(what, (functions.enumerate_physical_devices)(instance, &mut count, std::ptr::null_mut()))?;
        let mut cards = vec![vk::PhysicalDevice::null(); count as usize];
        check(what, (functions.enumerate_physical_devices)(instance, &mut count, cards.as_mut_ptr()))?;
        cards.truncate(count as usize);
        let found = cards.into_iter().find(|physical| card(&functions, *physical) == Some(wanted));
        found.ok_or_else(|| refuse(format_args!("there is no graphics card {wanted:#x}, which drives the headset, or its driver is too old")))
    }
}

/// An image with its memory.
pub(super) struct Image {
    device: Arc<Device>,
    pub handle: vk::Image,
    memory: vk::DeviceMemory,
    pub format: vk::Format,
    /// What `copying::check` wants to know.
    pub shape: Texture,
    /// The image is one of the compositor's, and this is what keeps it.
    #[cfg(target_os = "linux")]
    shared: Option<Arc<openvrx_vulkan::Image>>,
}

impl Image {
    /// Create an image without memory.
    pub(super) fn create(device: &Arc<Device>, info: &vk::ImageCreateInfo<'_>, format: u32) -> Result<Self, ClientError> {
        let mut handle = vk::Image::null();
        // SAFETY: the device is live and the structure complete.
        let result = unsafe { (device.functions.create_image)(device.handle, info, std::ptr::null(), &mut handle) };
        check("cannot make an image", result)?;
        Ok(Self {
            device: Arc::clone(device),
            handle,
            memory: vk::DeviceMemory::null(),
            format: info.format,
            shape: Texture { width: info.extent.width, height: info.extent.height, slices: info.array_layers, samples: 1, format },
            #[cfg(target_os = "linux")]
            shared: None,
        })
    }

    /// One that `openvrx-vulkan` has opened.
    #[cfg(target_os = "linux")]
    pub(super) fn of_compositor(device: &Arc<Device>, image: Arc<openvrx_vulkan::Image>, shape: Texture) -> Self {
        let (handle, format) = (image.raw(), image.request().format);
        Self { device: Arc::clone(device), handle, memory: vk::DeviceMemory::null(), format, shape, shared: Some(image) }
    }

    pub(super) fn requirements(&self) -> vk::MemoryRequirements {
        let mut requirements = vk::MemoryRequirements::default();
        // SAFETY: both are live.
        unsafe { (self.device.functions.image_memory_requirements)(self.device.handle, self.handle, &mut requirements) };
        requirements
    }

    /// Give it memory.
    pub(super) fn allocate(&mut self, info: &vk::MemoryAllocateInfo<'_>, what: &str) -> Result<(), ClientError> {
        let functions = &self.device.functions;
        // SAFETY: the structure is complete and the image has no memory yet.
        // Whatever goes wrong, dropping `self` frees what is there.
        unsafe {
            check(what, (functions.allocate_memory)(self.device.handle, info, std::ptr::null(), &mut self.memory))?;
            check("cannot give an image its memory", (functions.bind_image_memory)(self.device.handle, self.handle, self.memory, 0))
        }
    }

    /// Make an image to resolve a multisampled one into.
    pub(super) fn for_resolving(device: &Arc<Device>, format: vk::Format, width: u32, height: u32) -> Result<Self, ClientError> {
        let info = vk::ImageCreateInfo::default()
            .image_type(vk::ImageType::TYPE_2D)
            .format(format)
            .extent(vk::Extent3D { width, height, depth: 1 })
            .mip_levels(1)
            .array_layers(1)
            .samples(vk::SampleCountFlags::TYPE_1)
            .tiling(vk::ImageTiling::OPTIMAL)
            .usage(vk::ImageUsageFlags::TRANSFER_SRC | vk::ImageUsageFlags::TRANSFER_DST);
        let mut image = Self::create(device, &info, formats::from_vulkan(format).unwrap_or_default())?;
        let requirements = image.requirements();
        let info = vk::MemoryAllocateInfo::default()
            .allocation_size(requirements.size)
            .memory_type_index(device.memory_type(requirements.memory_type_bits)?);
        image.allocate(&info, "cannot allocate memory for a resolved picture")?;
        Ok(image)
    }

    /// Colour or depth.
    pub(super) fn aspect(&self) -> vk::ImageAspectFlags {
        if is_depth(self.shape.format) {
            vk::ImageAspectFlags::DEPTH
        } else {
            vk::ImageAspectFlags::COLOR
        }
    }
}

impl Drop for Image {
    fn drop(&mut self) {
        #[cfg(target_os = "linux")]
        if self.shared.is_some() {
            return;
        }
        // SAFETY: both are ours, and whoever had the GPU use them kept them
        // alive until it was done.  Null memory is allowed.
        unsafe {
            (self.device.functions.destroy_image)(self.device.handle, self.handle, std::ptr::null());
            (self.device.functions.free_memory)(self.device.handle, self.memory, std::ptr::null());
        }
    }
}
