//! Vulkan itself.

use std::borrow::Cow;
use std::ffi::{c_void, CStr, CString};
use std::sync::{Arc, Mutex, PoisonError};

use ash::{ext, vk};

use crate::error::{Error, Result, Tried};

/// The newest version whose rules this crate knows.
const NEWEST_VERSION: u32 = vk::API_VERSION_1_3;
/// Khronos' layer that finds mistakes.
const VALIDATION: &CStr = c"VK_LAYER_KHRONOS_validation";

/// How to start Vulkan.
#[derive(Debug, Clone, Copy, Default)]
pub struct InstanceRequest<'a> {
    /// Name of the program, for the driver.
    pub name: &'a CStr,
    /// Extensions that are taken when they are there; [`Instance::has`] tells.
    pub extensions: &'a [&'a CStr],
    /// Look for mistakes, if Khronos' validation layer is installed, and give
    /// things names that debuggers show.
    pub debug: bool,
}

/// What the validation layer found.
type Complaints = Mutex<Vec<String>>;

struct Watch {
    calls: ext::debug_utils::Instance,
    messenger: vk::DebugUtilsMessengerEXT,
    complaints: Box<Complaints>,
}

/// A connection to Vulkan.  It ends when this is dropped, unless it belongs to
/// the program.
pub struct Instance {
    entry: ash::Entry,
    raw: ash::Instance,
    version: u32,
    extensions: Vec<CString>,
    watch: Option<Watch>,
    /// The validation layer is there.
    validated: bool,
    own: bool,
}

/// Vulkan calls this with everything it has to say.
unsafe extern "system" fn heard(
    severity: vk::DebugUtilsMessageSeverityFlagsEXT,
    _kind: vk::DebugUtilsMessageTypeFlagsEXT,
    data: *const vk::DebugUtilsMessengerCallbackDataEXT<'_>,
    complaints: *mut c_void,
) -> vk::Bool32 {
    // SAFETY: Vulkan passes a valid structure whose text ends with a zero byte,
    // and the pointer that `watch` gave it, which outlives the messenger.
    unsafe {
        let text = data.as_ref().and_then(|data| data.message_as_c_str()).map_or(Cow::Borrowed(""), CStr::to_string_lossy);
        if severity.contains(vk::DebugUtilsMessageSeverityFlagsEXT::ERROR) {
            tracing::error!("Vulkan: {text}");
        } else {
            tracing::warn!("Vulkan: {text}");
        }
        if let Some(complaints) = complaints.cast::<Complaints>().as_ref() {
            complaints.lock().unwrap_or_else(PoisonError::into_inner).push(text.into_owned());
        }
    }
    vk::FALSE
}

fn watch(entry: &ash::Entry, raw: &ash::Instance) -> Result<Watch> {
    let calls = ext::debug_utils::Instance::new(entry, raw);
    let complaints = Box::new(Complaints::default());
    let request = vk::DebugUtilsMessengerCreateInfoEXT::default()
        .message_severity(vk::DebugUtilsMessageSeverityFlagsEXT::ERROR | vk::DebugUtilsMessageSeverityFlagsEXT::WARNING)
        .message_type(vk::DebugUtilsMessageTypeFlagsEXT::VALIDATION | vk::DebugUtilsMessageTypeFlagsEXT::PERFORMANCE)
        .pfn_user_callback(Some(heard))
        .user_data(std::ptr::from_ref::<Complaints>(&complaints).cast_mut().cast());
    // SAFETY: the extension is enabled, and the list outlives the messenger: both
    // go in `Instance::drop`, the messenger first.
    let messenger = unsafe { calls.create_debug_utils_messenger(&request, None) }.tried("listening to Vulkan")?;
    Ok(Watch { calls, messenger, complaints })
}

impl Instance {
    /// Start Vulkan.  The error says what is missing when it isn't there.
    pub fn new(request: &InstanceRequest<'_>) -> Result<Arc<Self>> {
        // SAFETY: loads the system's own Vulkan library, which is made to be
        // loaded by programs.
        let entry = unsafe { ash::Entry::load() }.map_err(|error| {
            Error::refused(format!("Vulkan isn't installed. It comes with the graphics driver and the package vulkan-loader or libvulkan1 ({error})"))
        })?;
        // SAFETY: the calls take structures that outlive them, and their results
        // are checked.
        unsafe {
            // Version 1.0 doesn't have the call.
            let version = entry.try_enumerate_instance_version().tried("asking for the version of Vulkan")?.unwrap_or(vk::API_VERSION_1_0);
            if version < crate::card::LOWEST_VERSION {
                return Err(Error::refused("this PC's Vulkan is version 1.0, and OpenVRX needs 1.1 or newer"));
            }
            let there = entry.enumerate_instance_extension_properties(None).tried("asking for Vulkan's extensions")?;
            let is_there = |name: &CStr| there.iter().any(|e| e.extension_name_as_c_str() == Ok(name));
            let mut extensions: Vec<CString> = request.extensions.iter().filter(|name| is_there(name)).map(|name| (*name).to_owned()).collect();
            let debug = request.debug && is_there(ext::debug_utils::NAME);
            if debug && !extensions.iter().any(|name| name.as_c_str() == ext::debug_utils::NAME) {
                extensions.push(ext::debug_utils::NAME.to_owned());
            }
            let layers = entry.enumerate_instance_layer_properties().tried("asking for Vulkan's layers")?;
            let validated = debug && layers.iter().any(|layer| layer.layer_name_as_c_str() == Ok(VALIDATION));
            let layers: &[_] = if validated { &[VALIDATION.as_ptr()] } else { &[] };
            let names: Vec<_> = extensions.iter().map(|name| name.as_ptr()).collect();
            let version = version.min(NEWEST_VERSION);
            let about = vk::ApplicationInfo::default().application_name(request.name).engine_name(c"OpenVRX").api_version(version);
            let create = vk::InstanceCreateInfo::default().application_info(&about).enabled_extension_names(&names).enabled_layer_names(layers);
            let raw = entry.create_instance(&create, None).tried("starting Vulkan")?;
            let mut instance = Self { entry, raw, version, extensions, watch: None, validated, own: true };
            if debug {
                instance.watch = Some(watch(&instance.entry, &instance.raw)?);
            }
            Ok(Arc::new(instance))
        }
    }

    /// Use the instance of the program this library is loaded into.
    /// `version` is the one it was made for, and `extensions` are those it was
    /// made with, as far as they are known.
    ///
    /// # Safety
    /// `get` is Vulkan's `vkGetInstanceProcAddr`, `raw` was made with it, and
    /// lives longer than the returned value and everything made with it.
    pub unsafe fn of_program(get: vk::PFN_vkGetInstanceProcAddr, raw: vk::Instance, version: u32, extensions: &[&CStr]) -> Arc<Self> {
        let calls = ash::StaticFn { get_instance_proc_addr: get };
        let raw = ash::Instance::load(&calls, raw);
        let entry = ash::Entry::from_static_fn(calls);
        let extensions = extensions.iter().map(|name| (*name).to_owned()).collect();
        Arc::new(Self { entry, raw, version, extensions, watch: None, validated: false, own: false })
    }

    /// Vulkan's calls that need no instance.
    pub fn entry(&self) -> &ash::Entry {
        &self.entry
    }

    /// The instance with its calls.
    pub fn raw(&self) -> &ash::Instance {
        &self.raw
    }

    /// The version its calls follow.
    pub fn version(&self) -> u32 {
        self.version
    }

    /// Whether it was made with an extension.
    pub fn has(&self, extension: &CStr) -> bool {
        self.extensions.iter().any(|name| name.as_c_str() == extension)
    }

    /// Take the mistakes and warnings that the validation layer found so far.
    /// `None` when nobody looks for them: then their absence says nothing.
    pub fn complaints(&self) -> Option<Vec<String>> {
        let watch = self.watch.as_ref().filter(|_| self.validated)?;
        Some(std::mem::take(&mut *watch.complaints.lock().unwrap_or_else(PoisonError::into_inner)))
    }
}

impl Drop for Instance {
    fn drop(&mut self) {
        // SAFETY: everything made with the instance holds on to it, so it is gone
        // by now.
        unsafe {
            if let Some(watch) = &self.watch {
                watch.calls.destroy_debug_utils_messenger(watch.messenger, None);
            }
            if self.own {
                self.raw.destroy_instance(None);
            }
        }
    }
}
