//! Structures for the graphics APIs.
//!
//! Devices, contexts and queues are plain pointers here; what they point to
//! belongs to the program.

use super::*;

plain_structures! {
    /// A graphics adapter's number until the next restart, as Windows has it.
    Luid, 8 {
        low_part @ 0: u32,
        high_part @ 4: i32,
    }
}

impl From<u64> for Luid {
    fn from(luid: u64) -> Self {
        Self { low_part: luid as u32, high_part: (luid >> 32) as i32 }
    }
}

structures! {
    /// A Direct3D 11 device.
    XrGraphicsBindingD3D11KHR = GRAPHICS_BINDING_D3D11_KHR, 24 {
        device @ 16: *mut c_void,
    }
    /// An `ID3D11Texture2D`.
    XrSwapchainImageD3D11KHR = SWAPCHAIN_IMAGE_D3D11_KHR, 24 {
        texture @ 16: *mut c_void,
    }
    /// The adapter a program has to use.
    XrGraphicsRequirementsD3D11KHR = GRAPHICS_REQUIREMENTS_D3D11_KHR, 32 {
        adapter_luid @ 16: Luid,
        min_feature_level @ 24: i32,
    }
    /// A Direct3D 12 device and the queue the program draws with.
    XrGraphicsBindingD3D12KHR = GRAPHICS_BINDING_D3D12_KHR, 32 {
        device @ 16: *mut c_void,
        queue @ 24: *mut c_void,
    }
    /// An `ID3D12Resource`.
    XrSwapchainImageD3D12KHR = SWAPCHAIN_IMAGE_D3D12_KHR, 24 {
        texture @ 16: *mut c_void,
    }
    /// The adapter a program has to use.
    XrGraphicsRequirementsD3D12KHR = GRAPHICS_REQUIREMENTS_D3D12_KHR, 32 {
        adapter_luid @ 16: Luid,
        min_feature_level @ 24: i32,
    }
    /// An OpenGL context.
    XrGraphicsBindingOpenGLWin32KHR = GRAPHICS_BINDING_OPENGL_WIN32_KHR, 32 {
        h_dc @ 16: *mut c_void,
        h_glrc @ 24: *mut c_void,
    }
    /// The name of a texture.
    XrSwapchainImageOpenGLKHR = SWAPCHAIN_IMAGE_OPENGL_KHR, 24 {
        image @ 16: u32,
    }
    /// Versions of OpenGL that will do.
    XrGraphicsRequirementsOpenGLKHR = GRAPHICS_REQUIREMENTS_OPENGL_KHR, 32 {
        min_api_version_supported @ 16: XrVersion,
        max_api_version_supported @ 24: XrVersion,
    }
    /// A Vulkan device and the queue the program draws with.
    XrGraphicsBindingVulkanKHR = GRAPHICS_BINDING_VULKAN_KHR, 48 {
        instance @ 16: *mut c_void,
        physical_device @ 24: *mut c_void,
        device @ 32: *mut c_void,
        queue_family_index @ 40: u32,
        queue_index @ 44: u32,
    }
    /// A `VkImage`.
    XrSwapchainImageVulkanKHR = SWAPCHAIN_IMAGE_VULKAN_KHR, 24 {
        image @ 16: u64,
    }
    /// Versions of Vulkan that will do.
    XrGraphicsRequirementsVulkanKHR = GRAPHICS_REQUIREMENTS_VULKAN_KHR, 32 {
        min_api_version_supported @ 16: XrVersion,
        max_api_version_supported @ 24: XrVersion,
    }
    /// A Vulkan instance for the runtime to create.
    XrVulkanInstanceCreateInfoKHR = VULKAN_INSTANCE_CREATE_INFO_KHR, 56 {
        system_id @ 16: XrSystemId,
        create_flags @ 24: XrFlags64,
        pfn_get_instance_proc_addr @ 32: *mut c_void,
        vulkan_create_info @ 40: *const c_void,
        vulkan_allocator @ 48: *const c_void,
    }
    /// A Vulkan device for the runtime to create.
    XrVulkanDeviceCreateInfoKHR = VULKAN_DEVICE_CREATE_INFO_KHR, 64 {
        system_id @ 16: XrSystemId,
        create_flags @ 24: XrFlags64,
        pfn_get_instance_proc_addr @ 32: *mut c_void,
        vulkan_physical_device @ 40: *mut c_void,
        vulkan_create_info @ 48: *const c_void,
        vulkan_allocator @ 56: *const c_void,
    }
    /// Which physical device a program has to use.
    XrVulkanGraphicsDeviceGetInfoKHR = VULKAN_GRAPHICS_DEVICE_GET_INFO_KHR, 32 {
        system_id @ 16: XrSystemId,
        vulkan_instance @ 24: *mut c_void,
    }
    /// Formats a program will view an image in.
    XrVulkanSwapchainFormatListCreateInfoKHR = VULKAN_SWAPCHAIN_FORMAT_LIST_CREATE_INFO_KHR, 32 {
        view_format_count @ 16: u32,
        view_formats @ 24: *const i32,
    }
}
