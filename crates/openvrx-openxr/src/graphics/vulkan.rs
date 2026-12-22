//! Programs that draw with Vulkan.
//!
//! There are two ways to get the right device.  With `XR_KHR_vulkan_enable`
//! the program asks for lists of extensions and for the graphics card, and
//! makes instance and device itself.  With `XR_KHR_vulkan_enable2` it hands
//! over what it wants, and the runtime adds what it needs and makes them.

use std::ffi::{c_char, c_void, CStr};
use std::sync::atomic::Ordering;
use std::sync::{Arc, OnceLock};

use ash::vk;
use openvrx_client::graphics::vulkan::{Vulkan, VulkanHandles};
use openvrx_client::graphics::GraphicsDevice;
use openvrx_client::ClientError;

use super::{adapter, Api};
use crate::border::{enumerate_text, guard, input, list, output, Out};
use crate::error::{Failure, Outcome};
use crate::extensions::Extension;
use crate::instance::Instance;
use crate::sys::*;

/// `vkGetInstanceProcAddr` of somebody.
#[derive(Clone, Copy)]
struct Functions(vk::PFN_vkGetInstanceProcAddr);

impl Functions {
    /// Those of the system's Vulkan library.
    fn of_system() -> Outcome<Self> {
        static ENTRY: OnceLock<Option<ash::Entry>> = OnceLock::new();
        let entry = ENTRY.get_or_init(|| {
            // SAFETY: loading Vulkan's own library has no conditions.
            unsafe { ash::Entry::load() }.inspect_err(|error| tracing::error!(%error, "cannot load the Vulkan library")).ok()
        });
        let entry = entry.as_ref().ok_or_else(|| Failure::new(XrResult::ERROR_RUNTIME_FAILURE, "there is no Vulkan library on this PC"))?;
        Ok(Self(entry.static_fn().get_instance_proc_addr))
    }

    /// Those a program passed.
    fn of_program(pointer: *mut c_void) -> Outcome<Self> {
        if pointer.is_null() {
            return Err(Failure::invalid("pfnGetInstanceProcAddr is null"));
        }
        // SAFETY: the program says that it is this function, and it isn't
        // null.
        Ok(Self(unsafe { std::mem::transmute::<*mut c_void, vk::PFN_vkGetInstanceProcAddr>(pointer) }))
    }

    /// The function `name`.
    ///
    /// # Safety
    /// `instance` must be null or live, and `F` the type of that function.
    unsafe fn find<F: Copy>(self, instance: vk::Instance, name: &CStr) -> Outcome<F> {
        const { assert!(size_of::<F>() == size_of::<unsafe extern "system" fn()>()) };
        // SAFETY: passed on to the caller.
        let found = unsafe { (self.0)(instance, name.as_ptr()) };
        let found = found.ok_or_else(|| Failure::new(XrResult::ERROR_RUNTIME_FAILURE, format!("Vulkan has no function {name:?}")))?;
        // SAFETY: a function pointer of the same size; the caller vouches
        // for its type.
        Ok(unsafe { std::mem::transmute_copy(&found) })
    }
}

/// The device and queue a program passed.
///
/// # Safety
/// All handles must be null or live.
pub unsafe fn open(binding: &XrGraphicsBindingVulkanKHR) -> Result<Box<dyn GraphicsDevice>, ClientError> {
    use ash::vk::Handle;
    let (instance, physical, device) = (binding.instance as u64, binding.physical_device as u64, binding.device as u64);
    if instance == 0 || physical == 0 || device == 0 {
        return Err(ClientError::Graphics("the program passed no Vulkan instance, graphics card or device".into()));
    }
    let (instance, device) = (vk::Instance::from_raw(instance), vk::Device::from_raw(device));
    let failed = |failure: Failure| ClientError::Graphics(failure.text.into_owned());
    let mut queue = vk::Queue::null();
    // SAFETY: the caller vouches for the handles; the type is this
    // function's.
    let queue = unsafe {
        let get_queue: vk::PFN_vkGetDeviceQueue = Functions::of_system().and_then(|f| f.find(instance, c"vkGetDeviceQueue")).map_err(failed)?;
        get_queue(device, binding.queue_family_index, binding.queue_index, &mut queue);
        queue
    };
    if queue == vk::Queue::null() {
        let text = format!("the Vulkan device has no queue {} of family {}", binding.queue_index, binding.queue_family_index);
        return Err(ClientError::Graphics(text));
    }
    let handles =
        VulkanHandles { instance, physical_device: vk::PhysicalDevice::from_raw(physical), device, queue, queue_family: binding.queue_family_index };
    // SAFETY: the caller vouches for the handles.
    Ok(Box::new(unsafe { Vulkan::new(handles) }?))
}

/// The graphics card with this LUID.
///
/// # Safety
/// `instance` must be live and belong to `functions`.
unsafe fn find_card(functions: Functions, instance: vk::Instance, luid: u64) -> Outcome<vk::PhysicalDevice> {
    let failed = |what: &str, error: vk::Result| Failure::new(XrResult::ERROR_RUNTIME_FAILURE, format!("Vulkan: {what}: {error}"));
    // SAFETY: the types are those of the functions, and the structures are
    // complete.
    unsafe {
        let enumerate: vk::PFN_vkEnumeratePhysicalDevices = functions.find(instance, c"vkEnumeratePhysicalDevices")?;
        // Part of Vulkan 1.1, and an extension before.
        let describe: vk::PFN_vkGetPhysicalDeviceProperties2 = functions
            .find(instance, c"vkGetPhysicalDeviceProperties2")
            .or_else(|_| functions.find(instance, c"vkGetPhysicalDeviceProperties2KHR"))?;
        let mut count = 0;
        enumerate(instance, &mut count, std::ptr::null_mut()).result().map_err(|e| failed("cannot list the graphics cards", e))?;
        let mut cards = vec![vk::PhysicalDevice::null(); count as usize];
        enumerate(instance, &mut count, cards.as_mut_ptr()).result().map_err(|e| failed("cannot list the graphics cards", e))?;
        cards.truncate(count as usize);
        for card in cards {
            let mut id = vk::PhysicalDeviceIDProperties::default();
            let mut properties = vk::PhysicalDeviceProperties2::default().push_next(&mut id);
            describe(card, &mut properties);
            if id.device_luid_valid == vk::TRUE && u64::from_le_bytes(id.device_luid) == luid {
                return Ok(card);
            }
        }
    }
    let text = format!("Vulkan doesn't know the graphics card {luid:#x} that drives the headset");
    Err(Failure::new(XrResult::ERROR_RUNTIME_FAILURE, text))
}

fn need_either(instance: &Instance) -> Outcome<()> {
    instance.need(Extension::Vulkan2).or_else(|_| instance.need(Extension::Vulkan))
}

/// `xrGetVulkanGraphicsRequirementsKHR` and `xrGetVulkanGraphicsRequirements2KHR`
pub unsafe extern "system" fn requirements(instance: XrInstance, system: XrSystemId, requirements: *mut XrGraphicsRequirementsVulkanKHR) -> XrResult {
    guard("xrGetVulkanGraphicsRequirementsKHR", || {
        let instance = instance.get()?;
        need_either(&instance)?;
        instance.check_system(system)?;
        // SAFETY: the program passes pointers as the specification says.
        let requirements = unsafe { output(requirements, "xrGetVulkanGraphicsRequirementsKHR", "graphicsRequirements") }?;
        requirements.min_api_version_supported = make_version(1, 0, 0);
        // Nothing this runtime uses has an end.  Programs compare with their
        // whole version, so the patch number must not be in the way.
        requirements.max_api_version_supported = make_version(1, 0x3ff, 0xfff);
        instance.asked_requirements(Api::Vulkan);
        Ok(XrResult::SUCCESS)
    })
}

/// Names as `XR_KHR_vulkan_enable` wants them: in one text.
fn joined(names: &[&CStr]) -> String {
    names.iter().map(|name| name.to_string_lossy()).collect::<Vec<_>>().join(" ")
}

/// `xrGetVulkanInstanceExtensionsKHR`
pub unsafe extern "system" fn instance_extensions(
    instance: XrInstance,
    system: XrSystemId,
    capacity: u32,
    count: *mut u32,
    buffer: *mut c_char,
) -> XrResult {
    guard("xrGetVulkanInstanceExtensionsKHR", || {
        let instance = instance.get()?;
        instance.need(Extension::Vulkan)?;
        instance.check_system(system)?;
        // SAFETY: the program passes pointers as the specification says.
        unsafe { enumerate_text(&joined(Vulkan::instance_extensions()), capacity, count, buffer) }
    })
}

/// `xrGetVulkanDeviceExtensionsKHR`
pub unsafe extern "system" fn device_extensions(
    instance: XrInstance,
    system: XrSystemId,
    capacity: u32,
    count: *mut u32,
    buffer: *mut c_char,
) -> XrResult {
    guard("xrGetVulkanDeviceExtensionsKHR", || {
        let instance = instance.get()?;
        instance.need(Extension::Vulkan)?;
        instance.check_system(system)?;
        // SAFETY: the program passes pointers as the specification says.
        unsafe { enumerate_text(&joined(Vulkan::device_extensions()), capacity, count, buffer) }
    })
}

/// Tell a program which graphics card to use.
///
/// # Safety
/// `vulkan` must be null or live.
unsafe fn card_for(instance: &Arc<Instance>, system: XrSystemId, vulkan: *mut c_void) -> Outcome<*mut c_void> {
    use ash::vk::Handle;
    instance.check_system(system)?;
    if vulkan.is_null() {
        return Err(Failure::invalid("vkInstance is null"));
    }
    let luid = adapter(instance)?;
    // SAFETY: passed on to the caller.
    let card = unsafe { find_card(Functions::of_system()?, vk::Instance::from_raw(vulkan as u64), luid) }?;
    // A device is made from this instance later.
    instance.vulkan_instance.store(vulkan as usize, Ordering::Release);
    Ok(card.as_raw() as *mut c_void)
}

/// `xrGetVulkanGraphicsDeviceKHR`
pub unsafe extern "system" fn graphics_device(instance: XrInstance, system: XrSystemId, vulkan: *mut c_void, card: *mut *mut c_void) -> XrResult {
    guard("xrGetVulkanGraphicsDeviceKHR", || {
        let instance = instance.get()?;
        instance.need(Extension::Vulkan)?;
        // SAFETY: the program passes pointers as the specification says.
        unsafe { Out::new(card, "vkPhysicalDevice")?.set(card_for(&instance, system, vulkan)?) };
        Ok(XrResult::SUCCESS)
    })
}

/// `xrGetVulkanGraphicsDevice2KHR`
pub unsafe extern "system" fn graphics_device2(
    instance: XrInstance,
    info: *const XrVulkanGraphicsDeviceGetInfoKHR,
    card: *mut *mut c_void,
) -> XrResult {
    guard("xrGetVulkanGraphicsDevice2KHR", || {
        let instance = instance.get()?;
        instance.need(Extension::Vulkan2)?;
        // SAFETY: the program passes pointers as the specification says.
        unsafe {
            let info = input(info, "getInfo")?;
            Out::new(card, "vulkanPhysicalDevice")?.set(card_for(&instance, info.system_id, info.vulkan_instance)?);
        }
        Ok(XrResult::SUCCESS)
    })
}

/// The program's extensions and those the runtime needs, each once.
///
/// # Safety
/// `names` must point to `count` texts with terminators.
unsafe fn merged(names: *const *const c_char, count: u32, needed: &[&'static CStr]) -> Outcome<Vec<*const c_char>> {
    // SAFETY: passed on to the caller.
    let given = unsafe { list(names, count, "ppEnabledExtensionNames") }?;
    if given.iter().any(|name| name.is_null()) {
        return Err(Failure::invalid("the name of a Vulkan extension is null"));
    }
    let mut all = given.to_vec();
    // SAFETY: none of them is null.
    all.extend(needed.iter().filter(|n| !given.iter().any(|g| unsafe { CStr::from_ptr(*g) } == **n)).map(|n| n.as_ptr()));
    Ok(all)
}

/// `xrCreateVulkanInstanceKHR`
pub unsafe extern "system" fn create_instance(
    instance: XrInstance,
    info: *const XrVulkanInstanceCreateInfoKHR,
    vulkan: *mut *mut c_void,
    result: *mut i32,
) -> XrResult {
    use ash::vk::Handle;
    guard("xrCreateVulkanInstanceKHR", || {
        let instance = instance.get()?;
        instance.need(Extension::Vulkan2)?;
        // SAFETY: the program passes pointers as the specifications of
        // OpenXR and Vulkan say.
        unsafe {
            let info = input(info, "createInfo")?;
            let (vulkan, result) = (Out::new(vulkan, "vulkanInstance")?, Out::new(result, "vulkanResult")?);
            instance.check_system(info.system_id)?;
            let wanted = info.vulkan_create_info.cast::<vk::InstanceCreateInfo>().as_ref();
            let wanted = wanted.ok_or_else(|| Failure::invalid("vulkanCreateInfo is null"))?;
            let extensions = merged(wanted.pp_enabled_extension_names, wanted.enabled_extension_count, Vulkan::instance_extensions())?;
            let create: vk::PFN_vkCreateInstance =
                Functions::of_program(info.pfn_get_instance_proc_addr)?.find(vk::Instance::null(), c"vkCreateInstance")?;
            let wanted = vk::InstanceCreateInfo {
                enabled_extension_count: extensions.len() as u32,
                pp_enabled_extension_names: extensions.as_ptr(),
                ..*wanted
            };
            let mut made = vk::Instance::null();
            let code = create(&wanted, info.vulkan_allocator.cast(), &mut made);
            if code != vk::Result::SUCCESS {
                tracing::error!(%code, "the program's Vulkan instance could not be created");
            }
            instance.vulkan_instance.store(made.as_raw() as usize, Ordering::Release);
            vulkan.set(made.as_raw() as *mut c_void);
            // Whether Vulkan liked it is for the program to look at.
            result.set(code.as_raw());
        }
        Ok(XrResult::SUCCESS)
    })
}

/// `xrCreateVulkanDeviceKHR`
pub unsafe extern "system" fn create_device(
    instance: XrInstance,
    info: *const XrVulkanDeviceCreateInfoKHR,
    device: *mut *mut c_void,
    result: *mut i32,
) -> XrResult {
    use ash::vk::Handle;
    guard("xrCreateVulkanDeviceKHR", || {
        let instance = instance.get()?;
        instance.need(Extension::Vulkan2)?;
        // SAFETY: the program passes pointers as the specifications of
        // OpenXR and Vulkan say.
        unsafe {
            let info = input(info, "createInfo")?;
            let (device, result) = (Out::new(device, "vulkanDevice")?, Out::new(result, "vulkanResult")?);
            instance.check_system(info.system_id)?;
            let wanted = info.vulkan_create_info.cast::<vk::DeviceCreateInfo>().as_ref();
            let wanted = wanted.ok_or_else(|| Failure::invalid("vulkanCreateInfo is null"))?;
            if info.vulkan_physical_device.is_null() {
                return Err(Failure::invalid("vulkanPhysicalDevice is null"));
            }
            let vulkan = vk::Instance::from_raw(instance.vulkan_instance.load(Ordering::Acquire) as u64);
            if vulkan == vk::Instance::null() {
                let text = "the program has to call xrGetVulkanGraphicsDevice2KHR before it creates a device";
                return Err(Failure::new(XrResult::ERROR_CALL_ORDER_INVALID, text));
            }
            let card = vk::PhysicalDevice::from_raw(info.vulkan_physical_device as u64);
            if card != find_card(Functions::of_system()?, vulkan, adapter(&instance)?)? {
                let text = "vulkanPhysicalDevice isn't the graphics card that xrGetVulkanGraphicsDevice2KHR names";
                return Err(Failure::new(XrResult::ERROR_HANDLE_INVALID, text));
            }
            let extensions = merged(wanted.pp_enabled_extension_names, wanted.enabled_extension_count, Vulkan::device_extensions())?;
            let create: vk::PFN_vkCreateDevice = Functions::of_program(info.pfn_get_instance_proc_addr)?.find(vulkan, c"vkCreateDevice")?;
            let wanted =
                vk::DeviceCreateInfo { enabled_extension_count: extensions.len() as u32, pp_enabled_extension_names: extensions.as_ptr(), ..*wanted };
            let mut made = vk::Device::null();
            let code = create(card, &wanted, info.vulkan_allocator.cast(), &mut made);
            if code != vk::Result::SUCCESS {
                tracing::error!(%code, "the program's Vulkan device could not be created");
            }
            device.set(made.as_raw() as *mut c_void);
            result.set(code.as_raw());
        }
        Ok(XrResult::SUCCESS)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extensions_are_added_but_not_twice() {
        let given = [c"VK_KHR_swapchain".as_ptr(), c"VK_KHR_external_memory".as_ptr()];
        // SAFETY: both texts have terminators.
        let all = unsafe { merged(given.as_ptr(), 2, &[c"VK_KHR_external_memory", c"VK_KHR_external_memory_win32"]) }.unwrap();
        // SAFETY: as above.
        let names: Vec<_> = all.iter().map(|name| unsafe { CStr::from_ptr(*name) }).collect();
        assert_eq!(names, [c"VK_KHR_swapchain", c"VK_KHR_external_memory", c"VK_KHR_external_memory_win32"]);
        // SAFETY: the list is empty.
        let only = unsafe { merged(std::ptr::null(), 0, &[c"VK_KHR_external_memory"]) }.unwrap();
        assert_eq!(only.len(), 1);
        assert_eq!(joined(&[c"VK_a", c"VK_b"]), "VK_a VK_b");
    }
}
