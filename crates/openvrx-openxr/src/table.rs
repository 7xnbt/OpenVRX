//! The list of all functions, which is what `xrGetInstanceProcAddr` looks
//! through.

use crate::extensions::{Enabled, Extension, VERSION_1_1};
use crate::sys::*;
use crate::{debug, frame, graphics, hands, input, instance, loader, refresh, session, space, swapchain, system, time, views};

/// What a program needs before it gets a function.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Needs {
    /// Nothing: these make an instance or tell about it beforehand.
    Nothing,
    /// An instance.
    Instance,
    /// An instance of OpenXR 1.1.
    Version11,
    /// An instance with this extension.
    Extension(Extension),
}

impl Needs {
    /// Whether an instance of this version with these extensions will do.
    pub fn satisfied(self, version: XrVersion, enabled: Enabled) -> bool {
        match self {
            Self::Nothing | Self::Instance => true,
            Self::Version11 => version >= VERSION_1_1,
            Self::Extension(extension) => enabled.has(extension),
        }
    }
}

/// A function programs can ask for.
pub struct Function {
    /// Its name.
    pub name: &'static str,
    /// Its address.
    pub pointer: PFN_xrVoidFunction,
    /// Who gets it.
    pub needs: Needs,
}

macro_rules! table {
    ($($needs:expr => { $($(#[$system:meta])? $name:literal: $type:ident = $function:path;)* })*) => {
        /// Every function of this runtime.
        pub static FUNCTIONS: &[Function] = &[$($($(#[$system])? Function {
            name: $name,
            pointer: {
                // Here the compiler checks the function's type.
                const FUNCTION: $type = $function;
                // SAFETY: programs cast it back to its own type before they
                // call it, as C programs do with function pointers.
                unsafe { std::mem::transmute::<$type, PFN_xrVoidFunction>(FUNCTION) }
            },
            needs: $needs,
        },)*)*];
    };
}

table! {
    Needs::Nothing => {
        "xrGetInstanceProcAddr": PFN_xrGetInstanceProcAddr = loader::get_instance_proc_addr;
        "xrEnumerateApiLayerProperties": PFN_xrEnumerateApiLayerProperties = loader::enumerate_api_layers;
        "xrEnumerateInstanceExtensionProperties": PFN_xrEnumerateInstanceExtensionProperties = loader::enumerate_extensions;
        "xrCreateInstance": PFN_xrCreateInstance = instance::create;
    }
    Needs::Instance => {
        "xrDestroyInstance": PFN_xrDestroyInstance = instance::destroy;
        "xrGetInstanceProperties": PFN_xrGetInstanceProperties = instance::properties;
        "xrPollEvent": PFN_xrPollEvent = instance::poll_event;
        "xrResultToString": PFN_xrResultToString = instance::result_to_string;
        "xrStructureTypeToString": PFN_xrStructureTypeToString = instance::structure_type_to_string;
        "xrStringToPath": PFN_xrStringToPath = input::paths::string_to_path;
        "xrPathToString": PFN_xrPathToString = input::paths::path_to_string;

        "xrGetSystem": PFN_xrGetSystem = system::get;
        "xrGetSystemProperties": PFN_xrGetSystemProperties = system::properties;
        "xrEnumerateEnvironmentBlendModes": PFN_xrEnumerateEnvironmentBlendModes = system::enumerate_blend_modes;
        "xrEnumerateViewConfigurations": PFN_xrEnumerateViewConfigurations = system::enumerate_view_configurations;
        "xrGetViewConfigurationProperties": PFN_xrGetViewConfigurationProperties = system::view_configuration_properties;
        "xrEnumerateViewConfigurationViews": PFN_xrEnumerateViewConfigurationViews = system::enumerate_views;

        "xrCreateSession": PFN_xrCreateSession = session::create;
        "xrDestroySession": PFN_xrDestroySession = session::destroy;
        "xrBeginSession": PFN_xrBeginSession = session::begin;
        "xrEndSession": PFN_xrEndSession = session::end;
        "xrRequestExitSession": PFN_xrRequestExitSession = session::request_exit;
        "xrWaitFrame": PFN_xrWaitFrame = frame::wait;
        "xrBeginFrame": PFN_xrBeginFrame = frame::begin;
        "xrEndFrame": PFN_xrEndFrame = frame::end;
        "xrLocateViews": PFN_xrLocateViews = views::locate;

        "xrEnumerateSwapchainFormats": PFN_xrEnumerateSwapchainFormats = swapchain::enumerate_formats;
        "xrCreateSwapchain": PFN_xrCreateSwapchain = swapchain::create;
        "xrDestroySwapchain": PFN_xrDestroySwapchain = swapchain::destroy;
        "xrEnumerateSwapchainImages": PFN_xrEnumerateSwapchainImages = swapchain::enumerate_images;
        "xrAcquireSwapchainImage": PFN_xrAcquireSwapchainImage = swapchain::acquire;
        "xrWaitSwapchainImage": PFN_xrWaitSwapchainImage = swapchain::wait;
        "xrReleaseSwapchainImage": PFN_xrReleaseSwapchainImage = swapchain::release;

        "xrEnumerateReferenceSpaces": PFN_xrEnumerateReferenceSpaces = space::enumerate_reference_spaces;
        "xrCreateReferenceSpace": PFN_xrCreateReferenceSpace = space::create_reference_space;
        "xrGetReferenceSpaceBoundsRect": PFN_xrGetReferenceSpaceBoundsRect = space::bounds;
        "xrCreateActionSpace": PFN_xrCreateActionSpace = space::create_action_space;
        "xrLocateSpace": PFN_xrLocateSpace = space::locate_one;
        "xrDestroySpace": PFN_xrDestroySpace = space::destroy;

        "xrCreateActionSet": PFN_xrCreateActionSet = input::actions::create_set;
        "xrDestroyActionSet": PFN_xrDestroyActionSet = input::actions::destroy_set;
        "xrCreateAction": PFN_xrCreateAction = input::actions::create;
        "xrDestroyAction": PFN_xrDestroyAction = input::actions::destroy;
        "xrSuggestInteractionProfileBindings": PFN_xrSuggestInteractionProfileBindings = input::bindings::suggest;
        "xrAttachSessionActionSets": PFN_xrAttachSessionActionSets = input::bindings::attach;
        "xrGetCurrentInteractionProfile": PFN_xrGetCurrentInteractionProfile = input::bindings::current_profile;
        "xrEnumerateBoundSourcesForAction": PFN_xrEnumerateBoundSourcesForAction = input::bindings::bound_sources;
        "xrGetInputSourceLocalizedName": PFN_xrGetInputSourceLocalizedName = input::bindings::localized_name;
        "xrSyncActions": PFN_xrSyncActions = input::sync::sync;
        "xrGetActionStateBoolean": PFN_xrGetActionStateBoolean = input::states::boolean;
        "xrGetActionStateFloat": PFN_xrGetActionStateFloat = input::states::float;
        "xrGetActionStateVector2f": PFN_xrGetActionStateVector2f = input::states::vector;
        "xrGetActionStatePose": PFN_xrGetActionStatePose = input::states::pose;
        "xrApplyHapticFeedback": PFN_xrApplyHapticFeedback = input::haptics::apply;
        "xrStopHapticFeedback": PFN_xrStopHapticFeedback = input::haptics::stop;
    }
    Needs::Version11 => {
        "xrLocateSpaces": PFN_xrLocateSpaces = space::locate_many;
    }
    Needs::Extension(Extension::LocateSpaces) => {
        "xrLocateSpacesKHR": PFN_xrLocateSpaces = space::locate_many;
    }
    Needs::Extension(Extension::D3d11) => {
        #[cfg(windows)]
        "xrGetD3D11GraphicsRequirementsKHR": PFN_xrGetD3D11GraphicsRequirementsKHR = graphics::d3d11::requirements;
    }
    Needs::Extension(Extension::D3d12) => {
        #[cfg(windows)]
        "xrGetD3D12GraphicsRequirementsKHR": PFN_xrGetD3D12GraphicsRequirementsKHR = graphics::d3d12::requirements;
    }
    Needs::Extension(Extension::OpenGl) => {
        #[cfg(windows)]
        "xrGetOpenGLGraphicsRequirementsKHR": PFN_xrGetOpenGLGraphicsRequirementsKHR = graphics::opengl::requirements;
    }
    Needs::Extension(Extension::Vulkan) => {
        "xrGetVulkanInstanceExtensionsKHR": PFN_xrGetVulkanInstanceExtensionsKHR = graphics::vulkan::instance_extensions;
        "xrGetVulkanDeviceExtensionsKHR": PFN_xrGetVulkanDeviceExtensionsKHR = graphics::vulkan::device_extensions;
        "xrGetVulkanGraphicsDeviceKHR": PFN_xrGetVulkanGraphicsDeviceKHR = graphics::vulkan::graphics_device;
        "xrGetVulkanGraphicsRequirementsKHR": PFN_xrGetVulkanGraphicsRequirementsKHR = graphics::vulkan::requirements;
    }
    Needs::Extension(Extension::Vulkan2) => {
        "xrCreateVulkanInstanceKHR": PFN_xrCreateVulkanInstanceKHR = graphics::vulkan::create_instance;
        "xrCreateVulkanDeviceKHR": PFN_xrCreateVulkanDeviceKHR = graphics::vulkan::create_device;
        "xrGetVulkanGraphicsDevice2KHR": PFN_xrGetVulkanGraphicsDevice2KHR = graphics::vulkan::graphics_device2;
        "xrGetVulkanGraphicsRequirements2KHR": PFN_xrGetVulkanGraphicsRequirementsKHR = graphics::vulkan::requirements;
    }
    Needs::Extension(Extension::Win32Time) => {
        #[cfg(windows)]
        "xrConvertWin32PerformanceCounterToTimeKHR": PFN_xrConvertWin32PerformanceCounterToTimeKHR = time::counter::from_counter;
        #[cfg(windows)]
        "xrConvertTimeToWin32PerformanceCounterKHR": PFN_xrConvertTimeToWin32PerformanceCounterKHR = time::counter::to_counter;
    }
    Needs::Extension(Extension::TimespecTime) => {
        #[cfg(not(windows))]
        "xrConvertTimespecTimeToTimeKHR": PFN_xrConvertTimespecTimeToTimeKHR = time::timespec::from_timespec;
        #[cfg(not(windows))]
        "xrConvertTimeToTimespecTimeKHR": PFN_xrConvertTimeToTimespecTimeKHR = time::timespec::to_timespec;
    }
    Needs::Extension(Extension::VisibilityMask) => {
        "xrGetVisibilityMaskKHR": PFN_xrGetVisibilityMaskKHR = views::visibility_mask;
    }
    Needs::Extension(Extension::RefreshRate) => {
        "xrEnumerateDisplayRefreshRatesFB": PFN_xrEnumerateDisplayRefreshRatesFB = refresh::enumerate_rates;
        "xrGetDisplayRefreshRateFB": PFN_xrGetDisplayRefreshRateFB = refresh::get;
        "xrRequestDisplayRefreshRateFB": PFN_xrRequestDisplayRefreshRateFB = refresh::request;
    }
    Needs::Extension(Extension::DebugUtils) => {
        "xrSetDebugUtilsObjectNameEXT": PFN_xrSetDebugUtilsObjectNameEXT = debug::set_object_name;
        "xrCreateDebugUtilsMessengerEXT": PFN_xrCreateDebugUtilsMessengerEXT = debug::create_messenger;
        "xrDestroyDebugUtilsMessengerEXT": PFN_xrDestroyDebugUtilsMessengerEXT = debug::destroy_messenger;
        "xrSubmitDebugUtilsMessageEXT": PFN_xrSubmitDebugUtilsMessageEXT = debug::submit_message;
        "xrSessionBeginDebugUtilsLabelRegionEXT": PFN_xrSessionBeginDebugUtilsLabelRegionEXT = debug::begin_label_region;
        "xrSessionEndDebugUtilsLabelRegionEXT": PFN_xrSessionEndDebugUtilsLabelRegionEXT = debug::end_label_region;
        "xrSessionInsertDebugUtilsLabelEXT": PFN_xrSessionInsertDebugUtilsLabelEXT = debug::insert_label;
    }
    Needs::Extension(Extension::HandTracking) => {
        "xrCreateHandTrackerEXT": PFN_xrCreateHandTrackerEXT = hands::create;
        "xrDestroyHandTrackerEXT": PFN_xrDestroyHandTrackerEXT = hands::destroy;
        "xrLocateHandJointsEXT": PFN_xrLocateHandJointsEXT = hands::locate;
    }
    Needs::Extension(Extension::ViveTracker) => {
        "xrEnumerateViveTrackerPathsHTCX": PFN_xrEnumerateViveTrackerPathsHTCX = input::trackers::enumerate;
    }
}

/// Look a function up by its name.
pub fn find(name: &str) -> Option<&'static Function> {
    FUNCTIONS.iter().find(|function| function.name == name)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The functions of OpenXR 1.0, from the list in the header.
    const VERSION_1_0: [&str; 55] = [
        "xrGetInstanceProcAddr",
        "xrEnumerateApiLayerProperties",
        "xrEnumerateInstanceExtensionProperties",
        "xrCreateInstance",
        "xrDestroyInstance",
        "xrGetInstanceProperties",
        "xrPollEvent",
        "xrResultToString",
        "xrStructureTypeToString",
        "xrGetSystem",
        "xrGetSystemProperties",
        "xrEnumerateEnvironmentBlendModes",
        "xrCreateSession",
        "xrDestroySession",
        "xrEnumerateReferenceSpaces",
        "xrCreateReferenceSpace",
        "xrGetReferenceSpaceBoundsRect",
        "xrCreateActionSpace",
        "xrLocateSpace",
        "xrDestroySpace",
        "xrEnumerateViewConfigurations",
        "xrGetViewConfigurationProperties",
        "xrEnumerateViewConfigurationViews",
        "xrEnumerateSwapchainFormats",
        "xrCreateSwapchain",
        "xrDestroySwapchain",
        "xrEnumerateSwapchainImages",
        "xrAcquireSwapchainImage",
        "xrWaitSwapchainImage",
        "xrReleaseSwapchainImage",
        "xrBeginSession",
        "xrEndSession",
        "xrRequestExitSession",
        "xrWaitFrame",
        "xrBeginFrame",
        "xrEndFrame",
        "xrLocateViews",
        "xrStringToPath",
        "xrPathToString",
        "xrCreateActionSet",
        "xrDestroyActionSet",
        "xrCreateAction",
        "xrDestroyAction",
        "xrSuggestInteractionProfileBindings",
        "xrAttachSessionActionSets",
        "xrGetCurrentInteractionProfile",
        "xrGetActionStateBoolean",
        "xrGetActionStateFloat",
        "xrGetActionStateVector2f",
        "xrGetActionStatePose",
        "xrSyncActions",
        "xrEnumerateBoundSourcesForAction",
        "xrGetInputSourceLocalizedName",
        "xrApplyHapticFeedback",
        "xrStopHapticFeedback",
    ];

    #[test]
    fn every_function_of_the_interface_is_there_once() {
        for name in VERSION_1_0 {
            let function = find(name).unwrap_or_else(|| panic!("{name} is missing"));
            assert!(matches!(function.needs, Needs::Nothing | Needs::Instance), "{name}");
        }
        let core = FUNCTIONS.iter().filter(|f| matches!(f.needs, Needs::Nothing | Needs::Instance)).count();
        assert_eq!(core, VERSION_1_0.len());
        for (i, function) in FUNCTIONS.iter().enumerate() {
            assert!(FUNCTIONS[..i].iter().all(|other| other.name != function.name), "{} is there twice", function.name);
        }
        assert_eq!(find("xrLocateSpaces").unwrap().needs, Needs::Version11);
    }

    #[test]
    fn functions_of_extensions_need_them() {
        let function = find("xrCreateHandTrackerEXT").unwrap();
        assert!(!function.needs.satisfied(VERSION_1_1, Enabled::default()));
        assert!(function.needs.satisfied(VERSION_1_1, [Extension::HandTracking].into_iter().collect()));
        let many = find("xrLocateSpaces").unwrap();
        assert!(many.needs.satisfied(make_version(1, 1, 3), Enabled::default()));
        assert!(!many.needs.satisfied(make_version(1, 0, 40), Enabled::default()));
    }
}
