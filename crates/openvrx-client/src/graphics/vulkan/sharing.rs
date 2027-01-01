//! The compositor's textures and the session's fence on a program's Vulkan
//! device.  Both are Direct3D's.

use std::ffi::CStr;
use std::os::windows::io::{AsRawHandle, OwnedHandle};
use std::sync::Arc;

use ash::vk;
use openvrx_ipc::formats as shared_formats;
use openvrx_ipc::session::{SwapchainRequest, USAGE_UNORDERED};

use super::device::{check, refuse, Device, Image};
use super::formats;
use crate::graphics::copying::is_depth;
use crate::ClientError;

/// See [`super::Vulkan::instance_extensions`].
pub(super) const INSTANCE_EXTENSIONS: &[&CStr] =
    &[c"VK_KHR_get_physical_device_properties2", c"VK_KHR_external_memory_capabilities", c"VK_KHR_external_semaphore_capabilities"];

/// See [`super::Vulkan::device_extensions`].
pub(super) const DEVICE_EXTENSIONS: &[&CStr] = &[
    c"VK_KHR_external_memory",
    c"VK_KHR_external_memory_win32",
    c"VK_KHR_get_memory_requirements2",
    c"VK_KHR_dedicated_allocation",
    c"VK_KHR_external_semaphore",
    c"VK_KHR_external_semaphore_win32",
];

/// What the compositor's textures are for Vulkan.
const TEXTURE_HANDLE: vk::ExternalMemoryHandleTypeFlags = vk::ExternalMemoryHandleTypeFlags::D3D11_TEXTURE;
/// What the session's fence is for Vulkan.  Fences of Direct3D 11 and 12 are
/// the same thing.
const FENCE_HANDLE: vk::ExternalSemaphoreHandleTypeFlags = vk::ExternalSemaphoreHandleTypeFlags::D3D12_FENCE;

/// How an image of the compositor lies while nobody uses it.  Vulkan wants
/// images that Direct3D 11 made to be like this whenever they come or go.
pub(super) const RESTING: vk::ImageLayout = vk::ImageLayout::GENERAL;

/// The number of a graphics card, if the driver tells: its LUID.
pub fn card_number(id: &vk::PhysicalDeviceIDProperties<'_>) -> Option<u64> {
    (id.device_luid_valid == vk::TRUE).then_some(u64::from_le_bytes(id.device_luid))
}

impl Device {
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
}

impl Image {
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
}

/// The session's fence.
pub(super) struct SessionFence {
    device: Arc<Device>,
    pub handle: vk::Semaphore,
    /// It is a timeline semaphore; otherwise a binary one that is told the
    /// value of the fence behind it.
    pub timeline: bool,
}

impl SessionFence {
    /// Open the fence.
    pub(super) fn import(device: &Arc<Device>, fence: OwnedHandle) -> Result<Self, ClientError> {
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

impl Drop for SessionFence {
    fn drop(&mut self) {
        // SAFETY: it is ours, and whoever had the GPU signal it kept it alive
        // until that was done.  Null is allowed.
        unsafe { (self.device.functions.destroy_semaphore)(self.device.handle, self.handle, std::ptr::null()) };
    }
}
