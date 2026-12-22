//! Vulkan's functions, looked up in the program's own instance and device.
//!
//! `ash` can do that as well, but it puts a function that panics where one is
//! missing.  In somebody else's program a missing function has to come back
//! as an error that says which extension wasn't enabled.

use std::ffi::CStr;
use std::sync::OnceLock;

use ash::vk;
use windows::core::{s, w};
use windows::Win32::Foundation::HMODULE;
use windows::Win32::System::LibraryLoader::{GetModuleHandleExW, GetProcAddress};

use crate::ClientError;

/// `vkGetInstanceProcAddr` of the Vulkan library the program has loaded.
pub(super) fn entry() -> Result<vk::PFN_vkGetInstanceProcAddr, ClientError> {
    static ENTRY: OnceLock<vk::PFN_vkGetInstanceProcAddr> = OnceLock::new();
    if let Some(entry) = ENTRY.get() {
        return Ok(*entry);
    }
    let mut module = HMODULE::default();
    // SAFETY: a plain call with valid arguments.  It takes a reference that
    // is never given back, so the library stays where it is.
    unsafe { GetModuleHandleExW(0, w!("vulkan-1.dll"), &mut module) }
        .map_err(|_| ClientError::Graphics("Vulkan: this program hasn't loaded vulkan-1.dll, so its device can't come from there".into()))?;
    // SAFETY: the module is loaded, and the name ends with a zero.
    let found = unsafe { GetProcAddress(module, s!("vkGetInstanceProcAddr")) };
    let found = found.ok_or_else(|| ClientError::Graphics("Vulkan: vulkan-1.dll has no vkGetInstanceProcAddr".into()))?;
    // SAFETY: Vulkan's library exports this function with this type.
    let entry = unsafe { std::mem::transmute::<unsafe extern "system" fn() -> isize, vk::PFN_vkGetInstanceProcAddr>(found) };
    Ok(*ENTRY.get_or_init(|| entry))
}

/// Make a table of functions.  Each has the names it may have, the one to
/// prefer first, and what a program must have enabled to have it.
macro_rules! table {
    ($(#[$attribute:meta])* $table:ident { $($field:ident: $type:ident = [$($name:literal),+] of $source:literal;)* }) => {
        $(#[$attribute])*
        pub(super) struct $table { $(pub $field: vk::$type,)* }

        impl $table {
            /// Look everything up.
            ///
            /// # Safety
            /// What `find` returns must be the function of that name.
            pub(super) unsafe fn load(find: impl Fn(&CStr) -> vk::PFN_vkVoidFunction) -> Result<Self, ClientError> {
                Ok(Self { $($field: {
                    let found = None$(.or_else(|| find($name)))+;
                    let found = found.ok_or_else(|| missing(&[$($name),+], $source))?;
                    // SAFETY: the caller vouches for the function, and `ash`
                    // has its type from Vulkan's registry.
                    unsafe { std::mem::transmute::<unsafe extern "system" fn(), vk::$type>(found) }
                },)* })
            }
        }
    };
}

fn missing(names: &[&CStr], source: &str) -> ClientError {
    let name = names.first().map(|n| n.to_string_lossy()).unwrap_or_default();
    ClientError::Graphics(format!("Vulkan: {name} is missing; the program has to enable {source}"))
}

table! {
    /// Functions of an instance.  Those that were an extension before they
    /// became part of Vulkan 1.1 are first looked for under the old name:
    /// a program that enabled the extension may use Vulkan 1.0.
    InstanceFunctions {
        get_device_proc_addr: PFN_vkGetDeviceProcAddr = [c"vkGetDeviceProcAddr"] of "Vulkan 1.0";
        enumerate_physical_devices: PFN_vkEnumeratePhysicalDevices = [c"vkEnumeratePhysicalDevices"] of "Vulkan 1.0";
        memory_properties: PFN_vkGetPhysicalDeviceMemoryProperties = [c"vkGetPhysicalDeviceMemoryProperties"] of "Vulkan 1.0";
        queue_family_properties: PFN_vkGetPhysicalDeviceQueueFamilyProperties =
            [c"vkGetPhysicalDeviceQueueFamilyProperties"] of "Vulkan 1.0";
        properties2: PFN_vkGetPhysicalDeviceProperties2 =
            [c"vkGetPhysicalDeviceProperties2KHR", c"vkGetPhysicalDeviceProperties2"]
            of "the instance extension VK_KHR_get_physical_device_properties2 or Vulkan 1.1";
        image_format_properties2: PFN_vkGetPhysicalDeviceImageFormatProperties2 =
            [c"vkGetPhysicalDeviceImageFormatProperties2KHR", c"vkGetPhysicalDeviceImageFormatProperties2"]
            of "the instance extension VK_KHR_get_physical_device_properties2 or Vulkan 1.1";
        external_semaphore_properties: PFN_vkGetPhysicalDeviceExternalSemaphoreProperties =
            [c"vkGetPhysicalDeviceExternalSemaphorePropertiesKHR", c"vkGetPhysicalDeviceExternalSemaphoreProperties"]
            of "the instance extension VK_KHR_external_semaphore_capabilities or Vulkan 1.1";
    }
}

table! {
    /// Functions of a device.
    DeviceFunctions {
        create_image: PFN_vkCreateImage = [c"vkCreateImage"] of "Vulkan 1.0";
        destroy_image: PFN_vkDestroyImage = [c"vkDestroyImage"] of "Vulkan 1.0";
        image_memory_requirements: PFN_vkGetImageMemoryRequirements = [c"vkGetImageMemoryRequirements"] of "Vulkan 1.0";
        allocate_memory: PFN_vkAllocateMemory = [c"vkAllocateMemory"] of "Vulkan 1.0";
        free_memory: PFN_vkFreeMemory = [c"vkFreeMemory"] of "Vulkan 1.0";
        bind_image_memory: PFN_vkBindImageMemory = [c"vkBindImageMemory"] of "Vulkan 1.0";
        memory_handle_properties: PFN_vkGetMemoryWin32HandlePropertiesKHR =
            [c"vkGetMemoryWin32HandlePropertiesKHR"] of "the device extension VK_KHR_external_memory_win32";
        create_semaphore: PFN_vkCreateSemaphore = [c"vkCreateSemaphore"] of "Vulkan 1.0";
        destroy_semaphore: PFN_vkDestroySemaphore = [c"vkDestroySemaphore"] of "Vulkan 1.0";
        import_semaphore: PFN_vkImportSemaphoreWin32HandleKHR =
            [c"vkImportSemaphoreWin32HandleKHR"] of "the device extension VK_KHR_external_semaphore_win32";
        create_command_pool: PFN_vkCreateCommandPool = [c"vkCreateCommandPool"] of "Vulkan 1.0";
        destroy_command_pool: PFN_vkDestroyCommandPool = [c"vkDestroyCommandPool"] of "Vulkan 1.0";
        allocate_command_buffers: PFN_vkAllocateCommandBuffers = [c"vkAllocateCommandBuffers"] of "Vulkan 1.0";
        begin_command_buffer: PFN_vkBeginCommandBuffer = [c"vkBeginCommandBuffer"] of "Vulkan 1.0";
        end_command_buffer: PFN_vkEndCommandBuffer = [c"vkEndCommandBuffer"] of "Vulkan 1.0";
        create_fence: PFN_vkCreateFence = [c"vkCreateFence"] of "Vulkan 1.0";
        destroy_fence: PFN_vkDestroyFence = [c"vkDestroyFence"] of "Vulkan 1.0";
        fence_status: PFN_vkGetFenceStatus = [c"vkGetFenceStatus"] of "Vulkan 1.0";
        reset_fences: PFN_vkResetFences = [c"vkResetFences"] of "Vulkan 1.0";
        wait_for_fences: PFN_vkWaitForFences = [c"vkWaitForFences"] of "Vulkan 1.0";
        queue_submit: PFN_vkQueueSubmit = [c"vkQueueSubmit"] of "Vulkan 1.0";
        pipeline_barrier: PFN_vkCmdPipelineBarrier = [c"vkCmdPipelineBarrier"] of "Vulkan 1.0";
        copy_image: PFN_vkCmdCopyImage = [c"vkCmdCopyImage"] of "Vulkan 1.0";
        resolve_image: PFN_vkCmdResolveImage = [c"vkCmdResolveImage"] of "Vulkan 1.0";
    }
}

/// The functions of an instance.
///
/// # Safety
/// `instance` must be live and come from the library behind [`entry`].
pub(super) unsafe fn of_instance(instance: vk::Instance) -> Result<InstanceFunctions, ClientError> {
    let get = entry()?;
    // SAFETY: the instance is live, and the names end with a zero.
    unsafe { InstanceFunctions::load(|name| get(instance, name.as_ptr())) }
}

/// The functions of a device.
///
/// # Safety
/// `device` must be live and belong to the instance `functions` are from.
pub(super) unsafe fn of_device(functions: &InstanceFunctions, device: vk::Device) -> Result<DeviceFunctions, ClientError> {
    // SAFETY: the device is live, and the names end with a zero.
    unsafe { DeviceFunctions::load(|name| (functions.get_device_proc_addr)(device, name.as_ptr())) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_missing_function_names_the_extension() {
        unsafe extern "system" fn something() {}
        // SAFETY: nothing calls what is found.
        let load = |lost: &'static CStr| unsafe { DeviceFunctions::load(|name| (name != lost).then_some(something as unsafe extern "system" fn())) };
        assert!(load(c"none").is_ok());
        let error = load(c"vkImportSemaphoreWin32HandleKHR").err().expect("it can't go without").to_string();
        assert!(error.contains("vkImportSemaphoreWin32HandleKHR") && error.contains("VK_KHR_external_semaphore_win32"), "{error}");
    }

    #[test]
    fn either_name_of_a_function_will_do() {
        unsafe extern "system" fn something() {}
        for kept in ["KHR", ""] {
            // SAFETY: nothing calls what is found.
            let table = unsafe {
                InstanceFunctions::load(|name| {
                    let name = name.to_str().unwrap();
                    let twice = name.contains("Properties2") || name.contains("ExternalSemaphore");
                    (!twice || name.ends_with("KHR") == (kept == "KHR")).then_some(something as unsafe extern "system" fn())
                })
            };
            assert!(table.is_ok(), "only names ending with {kept:?}");
        }
    }
}
