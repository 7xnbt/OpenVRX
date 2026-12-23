//! The program's device, and what is made on it: images and a semaphore.

use std::os::windows::io::{AsRawHandle, OwnedHandle};
use std::sync::Arc;

use ash::vk;
use openvrx_ipc::formats as shared_formats;
use openvrx_ipc::session::{SwapchainRequest, USAGE_UNORDERED};

use super::formats;
use super::functions::{self, DeviceFunctions, InstanceFunctions};
use super::VulkanHandles;
use crate::graphics::copying::{is_depth, Texture};
use crate::ClientError;

/// What the compositor's textures are for Vulkan.
const TEXTURE_HANDLE: vk::ExternalMemoryHandleTypeFlags = vk::ExternalMemoryHandleTypeFlags::D3D11_TEXTURE;
/// What the session's fence is for Vulkan.  Fences of Direct3D 11 and 12 are
/// the same thing.
const FENCE_HANDLE: vk::ExternalSemaphoreHandleTypeFlags = vk::ExternalSemaphoreHandleTypeFlags::D3D12_FENCE;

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
    of_instance: InstanceFunctions,
    physical: vk::PhysicalDevice,
    memory: vk::PhysicalDeviceMemoryProperties,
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
            })
        }
    }

    /// LUID of the graphics card, if the driver tells.
    pub(super) fn luid(&self) -> Option<u64> {
        // SAFETY: the device is live.
        unsafe { luid(&self.of_instance, self.physical) }
    }

    /// Find out why one of the compositor's textures can't be opened, instead
    /// of trying it: what a driver does then is not defined.
    fn check_import(&self, info: &vk::ImageCreateInfo<'_>) -> Result<(), ClientError> {
        let mut wanted = vk::PhysicalDeviceExternalImageFormatInfo::default().handle_type(TEXTURE_HANDLE);
        let query = vk::PhysicalDeviceImageFormatInfo2::default()
            .format(info.format)
            .ty(info.image_type)
            .tiling(info.tiling)
            .usage(info.usage)
            .flags(info.flags)
            .push_next(&mut wanted);
        let mut external = vk::ExternalImageFormatProperties::default();
        let mut found = vk::ImageFormatProperties2::default().push_next(&mut external);
        // SAFETY: the device is live and the structures are complete.
        let result = unsafe { (self.of_instance.image_format_properties2)(self.physical, &query, &mut found) };
        let limits = found.image_format_properties;
        check(&format!("the driver can't open the compositor's textures of format {:?}", info.format), result)?;
        if !external.external_memory_properties.external_memory_features.contains(vk::ExternalMemoryFeatureFlags::IMPORTABLE) {
            return Err(refuse(format_args!("the driver can't open Direct3D 11 textures of format {:?}; a newer one may", info.format)));
        }
        let (most, size) = (limits.max_extent, info.extent);
        let fits = size.width <= most.width && size.height <= most.height;
        if !fits || info.array_layers > limits.max_array_layers || info.mip_levels > limits.max_mip_levels {
            return Err(refuse(format_args!(
                "{}x{} pixels with {} layers and {} levels are more than the driver can open",
                size.width, size.height, info.array_layers, info.mip_levels
            )));
        }
        Ok(())
    }

    /// The best type of memory out of `allowed`: on the graphics card if
    /// there is one.
    fn memory_type(&self, allowed: u32) -> Result<u32, ClientError> {
        let types = &self.memory.memory_types[..self.memory.memory_type_count as usize];
        (0..types.len() as u32)
            .filter(|i| allowed & (1 << i) != 0)
            .max_by_key(|i| types[*i as usize].property_flags.contains(vk::MemoryPropertyFlags::DEVICE_LOCAL))
            .ok_or_else(|| refuse("no type of memory fits a texture; is the program on another graphics card than the headset?"))
    }
}

/// # Safety
/// `physical` must be live and belong to the instance `functions` are from.
unsafe fn luid(functions: &InstanceFunctions, physical: vk::PhysicalDevice) -> Option<u64> {
    let mut id = vk::PhysicalDeviceIDProperties::default();
    let mut properties = vk::PhysicalDeviceProperties2::default().push_next(&mut id);
    // SAFETY: the caller vouches for the device; the structures are complete.
    unsafe { (functions.properties2)(physical, &mut properties) };
    (id.device_luid_valid == vk::TRUE).then_some(u64::from_le_bytes(id.device_luid))
}

/// The graphics card with this LUID.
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
        let found = cards.into_iter().find(|card| luid(&functions, *card) == Some(wanted));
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
}

impl Image {
    /// Create an image without memory.
    fn create(device: &Arc<Device>, info: &vk::ImageCreateInfo<'_>, format: u32) -> Result<Self, ClientError> {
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
        })
    }

    fn requirements(&self) -> vk::MemoryRequirements {
        let mut requirements = vk::MemoryRequirements::default();
        // SAFETY: both are live.
        unsafe { (self.device.functions.image_memory_requirements)(self.device.handle, self.handle, &mut requirements) };
        requirements
    }

    /// Give it memory.
    fn allocate(&mut self, info: &vk::MemoryAllocateInfo<'_>, what: &str) -> Result<(), ClientError> {
        let functions = &self.device.functions;
        // SAFETY: the structure is complete and the image has no memory yet.
        // Whatever goes wrong, dropping `self` frees what is there.
        unsafe {
            check(what, (functions.allocate_memory)(self.device.handle, info, std::ptr::null(), &mut self.memory))?;
            check("cannot give an image its memory", (functions.bind_image_memory)(self.device.handle, self.handle, self.memory, 0))
        }
    }

    /// Whether the driver can open a texture that was asked for like this.
    pub(super) fn can_import(device: &Device, request: &SwapchainRequest) -> Result<(), ClientError> {
        Self::with_info(request, |info| device.check_import(info))
    }

    /// Open one of the compositor's textures.
    pub(super) fn import(device: &Arc<Device>, texture: &OwnedHandle, request: &SwapchainRequest) -> Result<Self, ClientError> {
        let mut image = Self::with_info(request, |info| {
            device.check_import(info)?;
            Self::create(device, info, request.format)
        })?;

        let handle = texture.as_raw_handle() as vk::HANDLE;
        let mut properties = vk::MemoryWin32HandlePropertiesKHR::default();
        let another_card = "cannot open a shared texture; is the program on another graphics card than the headset?";
        // SAFETY: the handle is valid during the call.
        let result = unsafe { (device.functions.memory_handle_properties)(device.handle, TEXTURE_HANDLE, handle, &mut properties) };
        check(another_card, result)?;
        let requirements = image.requirements();
        // An imported texture has its memory to itself, and drivers insist
        // that they are told so.
        let mut dedicated = vk::MemoryDedicatedAllocateInfo::default().image(image.handle);
        let mut import = vk::ImportMemoryWin32HandleInfoKHR::default().handle_type(TEXTURE_HANDLE).handle(handle);
        let info = vk::MemoryAllocateInfo::default()
            .allocation_size(requirements.size)
            .memory_type_index(device.memory_type(requirements.memory_type_bits & properties.memory_type_bits)?)
            .push_next(&mut dedicated)
            .push_next(&mut import);
        image.allocate(&info, another_card)?;
        Ok(image)
    }

    /// What an image over one of the compositor's textures has to be like.
    fn with_info<T>(request: &SwapchainRequest, then: impl FnOnce(&vk::ImageCreateInfo<'_>) -> Result<T, ClientError>) -> Result<T, ClientError> {
        let unknown = || refuse(format_args!("there is no format like DXGI_FORMAT {}", request.format));
        let format = formats::to_vulkan(request.format).ok_or_else(unknown)?;
        let depth = is_depth(request.format);
        // The texture is typeless, so that programs can look at it with and
        // without gamma.
        let mut flags = vk::ImageCreateFlags::MUTABLE_FORMAT;
        let mut usage = vk::ImageUsageFlags::SAMPLED | vk::ImageUsageFlags::TRANSFER_SRC | vk::ImageUsageFlags::TRANSFER_DST;
        usage |= if depth { vk::ImageUsageFlags::DEPTH_STENCIL_ATTACHMENT } else { vk::ImageUsageFlags::COLOR_ATTACHMENT };
        if request.usage & USAGE_UNORDERED != 0 && !depth {
            usage |= vk::ImageUsageFlags::STORAGE;
            if matches!(request.format, shared_formats::RGBA8_SRGB | shared_formats::BGRA8_SRGB) {
                // Shaders can't write gamma; they need the other view.
                flags |= vk::ImageCreateFlags::EXTENDED_USAGE;
            }
        }
        let mut external = vk::ExternalMemoryImageCreateInfo::default().handle_types(TEXTURE_HANDLE);
        let info = vk::ImageCreateInfo::default()
            .flags(flags)
            .image_type(vk::ImageType::TYPE_2D)
            .format(format)
            .extent(vk::Extent3D { width: request.width, height: request.height, depth: 1 })
            .mip_levels(request.mip_count)
            .array_layers(request.array_size)
            .samples(vk::SampleCountFlags::TYPE_1)
            .tiling(vk::ImageTiling::OPTIMAL)
            .usage(usage)
            .push_next(&mut external);
        then(&info)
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
        // SAFETY: both are ours, and whoever had the GPU use them kept them
        // alive until it was done.  Null memory is allowed.
        unsafe {
            (self.device.functions.destroy_image)(self.device.handle, self.handle, std::ptr::null());
            (self.device.functions.free_memory)(self.device.handle, self.memory, std::ptr::null());
        }
    }
}

/// The session's fence.
pub(super) struct Semaphore {
    device: Arc<Device>,
    pub handle: vk::Semaphore,
    /// It is a timeline semaphore; otherwise a binary one that is told the
    /// value of the fence behind it.
    pub timeline: bool,
}

impl Semaphore {
    /// Open the fence.
    pub(super) fn import(device: &Arc<Device>, fence: &OwnedHandle) -> Result<Self, ClientError> {
        // A timeline semaphore would be the natural thing, but needs a
        // feature the program may not have enabled, and nobody can ask.
        let timeline = if Self::importable(device, vk::SemaphoreType::BINARY) {
            false
        } else if Self::importable(device, vk::SemaphoreType::TIMELINE) {
            tracing::info!("the Vulkan driver opens Direct3D fences only as timeline semaphores; the program must have enabled those");
            true
        } else {
            return Err(refuse("the driver can't open Direct3D 12 fences; a newer one may"));
        };
        let mut kind = vk::SemaphoreTypeCreateInfo::default().semaphore_type(vk::SemaphoreType::TIMELINE);
        let mut info = vk::SemaphoreCreateInfo::default();
        if timeline {
            info = info.push_next(&mut kind);
        }
        let mut semaphore = Self { device: Arc::clone(device), handle: vk::Semaphore::null(), timeline };
        let functions = &device.functions;
        // SAFETY: the structures are complete, and the handle is valid during
        // the call.  Importing doesn't take it.
        unsafe {
            check("cannot make a semaphore", (functions.create_semaphore)(device.handle, &info, std::ptr::null(), &mut semaphore.handle))?;
            let import = vk::ImportSemaphoreWin32HandleInfoKHR::default()
                .semaphore(semaphore.handle)
                .handle_type(FENCE_HANDLE)
                .handle(fence.as_raw_handle() as vk::HANDLE);
            let another_card = "cannot open the fence; is the program on another graphics card than the headset?";
            check(another_card, (functions.import_semaphore)(device.handle, &import))?;
        }
        Ok(semaphore)
    }

    /// Whether a semaphore of this kind can stand for a fence.
    fn importable(device: &Device, kind: vk::SemaphoreType) -> bool {
        let mut with_kind = vk::SemaphoreTypeCreateInfo::default().semaphore_type(kind);
        let mut query = vk::PhysicalDeviceExternalSemaphoreInfo::default().handle_type(FENCE_HANDLE);
        if kind == vk::SemaphoreType::TIMELINE {
            query = query.push_next(&mut with_kind);
        }
        let mut found = vk::ExternalSemaphoreProperties::default();
        // SAFETY: the device is live and the structures are complete.
        unsafe { (device.of_instance.external_semaphore_properties)(device.physical, &query, &mut found) };
        found.external_semaphore_features.contains(vk::ExternalSemaphoreFeatureFlags::IMPORTABLE)
    }
}

impl Drop for Semaphore {
    fn drop(&mut self) {
        // SAFETY: it is ours, and whoever had the GPU signal it kept it alive
        // until that was done.  Null is allowed.
        unsafe { (self.device.functions.destroy_semaphore)(self.device.handle, self.handle, std::ptr::null()) };
    }
}
