//! OpenXR as a program gets it: from the loader, by name.

use std::ffi::{c_char, CStr, CString};

use libloading::Library;
use openvrx_openxr::sys::*;

use crate::host;

macro_rules! functions {
    ($(#[$doc:meta])* $group:ident { $($(#[$there:meta])* $name:ident: $type:ident,)* }) => {
        $(#[$doc])*
        #[allow(non_snake_case, dead_code)]
        #[derive(Clone, Copy)]
        pub struct $group {
            $($(#[$there])* pub $name: Option<$type>,)*
        }

        impl $group {
            /// Ask for all of them.
            pub fn of(get: PFN_xrGetInstanceProcAddr, instance: XrInstance) -> Self {
                // SAFETY: the name says what type the function has.
                unsafe {
                    Self { $($(#[$there])* $name: function(get, instance, stringify!($name)).map(|f| std::mem::transmute::<PFN_xrVoidFunction, $type>(f)),)* }
                }
            }
        }
    };
}

functions! {
    /// What there is without an instance.
    Global {
        xrEnumerateApiLayerProperties: PFN_xrEnumerateApiLayerProperties,
        xrEnumerateInstanceExtensionProperties: PFN_xrEnumerateInstanceExtensionProperties,
        xrCreateInstance: PFN_xrCreateInstance,
    }
}

functions! {
    /// The functions an instance has.  Those of extensions that aren't
    /// enabled are missing.
    Functions {
        xrDestroyInstance: PFN_xrDestroyInstance,
        xrGetInstanceProperties: PFN_xrGetInstanceProperties,
        xrPollEvent: PFN_xrPollEvent,
        xrResultToString: PFN_xrResultToString,
        xrStructureTypeToString: PFN_xrStructureTypeToString,
        xrStringToPath: PFN_xrStringToPath,
        xrPathToString: PFN_xrPathToString,
        xrGetSystem: PFN_xrGetSystem,
        xrGetSystemProperties: PFN_xrGetSystemProperties,
        xrEnumerateEnvironmentBlendModes: PFN_xrEnumerateEnvironmentBlendModes,
        xrEnumerateViewConfigurations: PFN_xrEnumerateViewConfigurations,
        xrGetViewConfigurationProperties: PFN_xrGetViewConfigurationProperties,
        xrEnumerateViewConfigurationViews: PFN_xrEnumerateViewConfigurationViews,
        xrCreateSession: PFN_xrCreateSession,
        xrDestroySession: PFN_xrDestroySession,
        xrBeginSession: PFN_xrBeginSession,
        xrEndSession: PFN_xrEndSession,
        xrRequestExitSession: PFN_xrRequestExitSession,
        xrWaitFrame: PFN_xrWaitFrame,
        xrBeginFrame: PFN_xrBeginFrame,
        xrEndFrame: PFN_xrEndFrame,
        xrLocateViews: PFN_xrLocateViews,
        xrEnumerateSwapchainFormats: PFN_xrEnumerateSwapchainFormats,
        xrCreateSwapchain: PFN_xrCreateSwapchain,
        xrDestroySwapchain: PFN_xrDestroySwapchain,
        xrEnumerateSwapchainImages: PFN_xrEnumerateSwapchainImages,
        xrAcquireSwapchainImage: PFN_xrAcquireSwapchainImage,
        xrWaitSwapchainImage: PFN_xrWaitSwapchainImage,
        xrReleaseSwapchainImage: PFN_xrReleaseSwapchainImage,
        xrEnumerateReferenceSpaces: PFN_xrEnumerateReferenceSpaces,
        xrCreateReferenceSpace: PFN_xrCreateReferenceSpace,
        xrGetReferenceSpaceBoundsRect: PFN_xrGetReferenceSpaceBoundsRect,
        xrCreateActionSpace: PFN_xrCreateActionSpace,
        xrLocateSpace: PFN_xrLocateSpace,
        xrDestroySpace: PFN_xrDestroySpace,
        xrCreateActionSet: PFN_xrCreateActionSet,
        xrDestroyActionSet: PFN_xrDestroyActionSet,
        xrCreateAction: PFN_xrCreateAction,
        xrDestroyAction: PFN_xrDestroyAction,
        xrSuggestInteractionProfileBindings: PFN_xrSuggestInteractionProfileBindings,
        xrAttachSessionActionSets: PFN_xrAttachSessionActionSets,
        xrGetCurrentInteractionProfile: PFN_xrGetCurrentInteractionProfile,
        xrEnumerateBoundSourcesForAction: PFN_xrEnumerateBoundSourcesForAction,
        xrGetInputSourceLocalizedName: PFN_xrGetInputSourceLocalizedName,
        xrSyncActions: PFN_xrSyncActions,
        xrGetActionStateBoolean: PFN_xrGetActionStateBoolean,
        xrGetActionStateFloat: PFN_xrGetActionStateFloat,
        xrGetActionStateVector2f: PFN_xrGetActionStateVector2f,
        xrGetActionStatePose: PFN_xrGetActionStatePose,
        xrApplyHapticFeedback: PFN_xrApplyHapticFeedback,
        xrStopHapticFeedback: PFN_xrStopHapticFeedback,
        xrLocateSpaces: PFN_xrLocateSpaces,
        xrLocateSpacesKHR: PFN_xrLocateSpaces,
        #[cfg(windows)]
        xrGetD3D11GraphicsRequirementsKHR: PFN_xrGetD3D11GraphicsRequirementsKHR,
        #[cfg(windows)]
        xrGetD3D12GraphicsRequirementsKHR: PFN_xrGetD3D12GraphicsRequirementsKHR,
        #[cfg(windows)]
        xrGetOpenGLGraphicsRequirementsKHR: PFN_xrGetOpenGLGraphicsRequirementsKHR,
        xrGetVulkanInstanceExtensionsKHR: PFN_xrGetVulkanInstanceExtensionsKHR,
        xrGetVulkanDeviceExtensionsKHR: PFN_xrGetVulkanDeviceExtensionsKHR,
        xrGetVulkanGraphicsDeviceKHR: PFN_xrGetVulkanGraphicsDeviceKHR,
        xrGetVulkanGraphicsRequirementsKHR: PFN_xrGetVulkanGraphicsRequirementsKHR,
        xrCreateVulkanInstanceKHR: PFN_xrCreateVulkanInstanceKHR,
        xrCreateVulkanDeviceKHR: PFN_xrCreateVulkanDeviceKHR,
        xrGetVulkanGraphicsDevice2KHR: PFN_xrGetVulkanGraphicsDevice2KHR,
        xrGetVulkanGraphicsRequirements2KHR: PFN_xrGetVulkanGraphicsRequirementsKHR,
        #[cfg(windows)]
        xrConvertWin32PerformanceCounterToTimeKHR: PFN_xrConvertWin32PerformanceCounterToTimeKHR,
        #[cfg(windows)]
        xrConvertTimeToWin32PerformanceCounterKHR: PFN_xrConvertTimeToWin32PerformanceCounterKHR,
        #[cfg(target_os = "linux")]
        xrConvertTimespecTimeToTimeKHR: PFN_xrConvertTimespecTimeToTimeKHR,
        #[cfg(target_os = "linux")]
        xrConvertTimeToTimespecTimeKHR: PFN_xrConvertTimeToTimespecTimeKHR,
        xrGetVisibilityMaskKHR: PFN_xrGetVisibilityMaskKHR,
        xrSetDebugUtilsObjectNameEXT: PFN_xrSetDebugUtilsObjectNameEXT,
        xrCreateDebugUtilsMessengerEXT: PFN_xrCreateDebugUtilsMessengerEXT,
        xrDestroyDebugUtilsMessengerEXT: PFN_xrDestroyDebugUtilsMessengerEXT,
        xrSubmitDebugUtilsMessageEXT: PFN_xrSubmitDebugUtilsMessageEXT,
        xrSessionBeginDebugUtilsLabelRegionEXT: PFN_xrSessionBeginDebugUtilsLabelRegionEXT,
        xrSessionEndDebugUtilsLabelRegionEXT: PFN_xrSessionEndDebugUtilsLabelRegionEXT,
        xrSessionInsertDebugUtilsLabelEXT: PFN_xrSessionInsertDebugUtilsLabelEXT,
        xrCreateHandTrackerEXT: PFN_xrCreateHandTrackerEXT,
        xrDestroyHandTrackerEXT: PFN_xrDestroyHandTrackerEXT,
        xrLocateHandJointsEXT: PFN_xrLocateHandJointsEXT,
        xrEnumerateDisplayRefreshRatesFB: PFN_xrEnumerateDisplayRefreshRatesFB,
        xrGetDisplayRefreshRateFB: PFN_xrGetDisplayRefreshRateFB,
        xrRequestDisplayRefreshRateFB: PFN_xrRequestDisplayRefreshRateFB,
        xrEnumerateViveTrackerPathsHTCX: PFN_xrEnumerateViveTrackerPathsHTCX,
    }
}

/// A function, or `None` when the instance hasn't got it.
unsafe fn function(get: PFN_xrGetInstanceProcAddr, instance: XrInstance, name: &str) -> Option<PFN_xrVoidFunction> {
    let name = CString::new(name).expect("a name");
    let mut function = None;
    // SAFETY: the pointers are valid.
    let result = unsafe { get(instance, name.as_ptr(), &mut function) };
    assert_eq!(result == XrResult::SUCCESS, function.is_some(), "{name:?}: {result}");
    function
}

/// Call a function of the interface: `call!(functions.xrEndSession(session))`.
#[macro_export]
macro_rules! call {
    ($($functions:ident).+ ($($argument:expr),* $(,)?)) => {{
        let function = $($functions).+.expect(concat!("the function ", stringify!($($functions).+)));
        // SAFETY: the pointers a test passes are valid, or what the test is
        // about; then the interface allows them.  Nothing is done to the
        // arguments themselves in here.
        #[allow(unused_unsafe, clippy::macro_metavars_in_unsafe)]
        unsafe { function($($argument),*) }
    }};
}

/// Fails unless a call returned `XR_SUCCESS`.
#[track_caller]
pub fn ok(result: XrResult) {
    assert_eq!(result, XrResult::SUCCESS, "{result}");
}

/// Load OpenXR the way a program does.  It stays loaded.
pub fn load() -> PFN_xrGetInstanceProcAddr {
    match std::env::var_os(host::LOADER) {
        // SAFETY: the loader is the one that the test is told to use.
        Some(path) => unsafe {
            let loader = Library::new(&path).unwrap_or_else(|error| panic!("{path:?} can't be loaded: {error}"));
            let get = *loader.get::<PFN_xrGetInstanceProcAddr>(b"xrGetInstanceProcAddr").expect("the loader's entry");
            std::mem::forget(loader);
            get
        },
        None => negotiate(),
    }
}

/// What the loader does with a runtime's library.
fn negotiate() -> PFN_xrGetInstanceProcAddr {
    type Negotiate = unsafe extern "system" fn(*const XrNegotiateLoaderInfo, *mut XrNegotiateRuntimeRequest) -> XrResult;
    let loader = XrNegotiateLoaderInfo {
        struct_type: XrNegotiateLoaderInfo::STRUCT_TYPE,
        struct_version: 1,
        struct_size: std::mem::size_of::<XrNegotiateLoaderInfo>(),
        min_interface_version: 1,
        max_interface_version: 1,
        min_api_version: make_version(1, 0, 0),
        max_api_version: make_version(1, 0x3ff, 0xfff),
    };
    let mut runtime = XrNegotiateRuntimeRequest {
        struct_type: XrNegotiateRuntimeRequest::STRUCT_TYPE,
        struct_version: 1,
        struct_size: std::mem::size_of::<XrNegotiateRuntimeRequest>(),
        runtime_interface_version: 0,
        runtime_api_version: 0,
        get_instance_proc_addr: None,
    };
    // SAFETY: the library was just built, and the function has this type.
    unsafe {
        let library = Library::new(host::library()).expect("the library can be loaded");
        let negotiate = *library.get::<Negotiate>(b"xrNegotiateLoaderRuntimeInterface").expect("the library's entry");
        ok(negotiate(&loader, &mut runtime));
        std::mem::forget(library);
    }
    assert_eq!(runtime.runtime_interface_version, 1);
    runtime.get_instance_proc_addr.expect("the way to all other functions")
}

/// Copy a text into an array of a structure, with its terminator.
pub fn fixed<const N: usize>(text: &str) -> [u8; N] {
    let mut room = [0; N];
    room[..text.len()].copy_from_slice(text.as_bytes());
    assert!(text.len() < N, "{text} has no room");
    room
}

/// The text in an array of a structure.
pub fn text(room: &[u8]) -> String {
    CStr::from_bytes_until_nul(room).expect("a text with an end").to_str().expect("UTF-8").to_owned()
}

/// Ask for a list in two calls: how many, then which.
#[track_caller]
pub fn list<T: Copy>(empty: T, mut call: impl FnMut(u32, *mut u32, *mut T) -> XrResult) -> Vec<T> {
    let mut count = 0;
    ok(call(0, &mut count, std::ptr::null_mut()));
    let mut room = vec![empty; count as usize];
    let mut second = 0;
    ok(call(count, &mut second, room.as_mut_ptr()));
    assert_eq!(second, count, "the list has the length that was announced");
    room
}

/// Ask for a text in two calls.
#[track_caller]
pub fn long_text(call: impl FnMut(u32, *mut u32, *mut c_char) -> XrResult) -> String {
    let room = list(0 as c_char, call);
    text(&room.iter().map(|c| *c as u8).collect::<Vec<_>>())
}
