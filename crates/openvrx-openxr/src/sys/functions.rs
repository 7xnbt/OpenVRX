//! The types of all functions, from the prototypes in the header.

use std::ffi::{c_char, c_void};

use super::*;

macro_rules! functions {
    ($($(#[$doc:meta])* $type:ident($($argument:ty),* $(,)?);)*) => {$(
        $(#[$doc])*
        #[allow(non_camel_case_types)]
        pub type $type = unsafe extern "system" fn($($argument),*) -> XrResult;
    )*};
}

/// A function nobody knows the type of yet.
#[allow(non_camel_case_types)]
pub type PFN_xrVoidFunction = unsafe extern "system" fn();

functions! {
    /// `xrGetInstanceProcAddr(instance, name, function)`
    PFN_xrGetInstanceProcAddr(XrInstance, *const c_char, *mut Option<PFN_xrVoidFunction>);
    /// `xrEnumerateApiLayerProperties(propertyCapacityInput, propertyCountOutput, properties)`
    PFN_xrEnumerateApiLayerProperties(u32, *mut u32, *mut XrApiLayerProperties);
    /// `xrEnumerateInstanceExtensionProperties(layerName, capacity, count, properties)`
    PFN_xrEnumerateInstanceExtensionProperties(*const c_char, u32, *mut u32, *mut XrExtensionProperties);
    /// `xrCreateInstance(createInfo, instance)`
    PFN_xrCreateInstance(*const XrInstanceCreateInfo, *mut XrInstance);
    /// `xrDestroyInstance(instance)`
    PFN_xrDestroyInstance(XrInstance);
    /// `xrGetInstanceProperties(instance, instanceProperties)`
    PFN_xrGetInstanceProperties(XrInstance, *mut XrInstanceProperties);
    /// `xrPollEvent(instance, eventData)`
    PFN_xrPollEvent(XrInstance, *mut XrEventDataBuffer);
    /// `xrResultToString(instance, value, buffer)`
    PFN_xrResultToString(XrInstance, XrResult, *mut c_char);
    /// `xrStructureTypeToString(instance, value, buffer)`
    PFN_xrStructureTypeToString(XrInstance, XrStructureType, *mut c_char);
    /// `xrGetSystem(instance, getInfo, systemId)`
    PFN_xrGetSystem(XrInstance, *const XrSystemGetInfo, *mut XrSystemId);
    /// `xrGetSystemProperties(instance, systemId, properties)`
    PFN_xrGetSystemProperties(XrInstance, XrSystemId, *mut XrSystemProperties);
    /// `xrEnumerateEnvironmentBlendModes(instance, systemId, viewConfigurationType, capacity, count, environmentBlendModes)`
    PFN_xrEnumerateEnvironmentBlendModes(XrInstance, XrSystemId, XrViewConfigurationType, u32, *mut u32, *mut XrEnvironmentBlendMode);
    /// `xrCreateSession(instance, createInfo, session)`
    PFN_xrCreateSession(XrInstance, *const XrSessionCreateInfo, *mut XrSession);
    /// `xrDestroySession(session)`
    PFN_xrDestroySession(XrSession);
    /// `xrEnumerateReferenceSpaces(session, spaceCapacityInput, spaceCountOutput, spaces)`
    PFN_xrEnumerateReferenceSpaces(XrSession, u32, *mut u32, *mut XrReferenceSpaceType);
    /// `xrCreateReferenceSpace(session, createInfo, space)`
    PFN_xrCreateReferenceSpace(XrSession, *const XrReferenceSpaceCreateInfo, *mut XrSpace);
    /// `xrGetReferenceSpaceBoundsRect(session, referenceSpaceType, bounds)`
    PFN_xrGetReferenceSpaceBoundsRect(XrSession, XrReferenceSpaceType, *mut XrExtent2Df);
    /// `xrCreateActionSpace(session, createInfo, space)`
    PFN_xrCreateActionSpace(XrSession, *const XrActionSpaceCreateInfo, *mut XrSpace);
    /// `xrLocateSpace(space, baseSpace, time, location)`
    PFN_xrLocateSpace(XrSpace, XrSpace, XrTime, *mut XrSpaceLocation);
    /// `xrDestroySpace(space)`
    PFN_xrDestroySpace(XrSpace);
    /// `xrEnumerateViewConfigurations(instance, systemId, capacity, count, viewConfigurationTypes)`
    PFN_xrEnumerateViewConfigurations(XrInstance, XrSystemId, u32, *mut u32, *mut XrViewConfigurationType);
    /// `xrGetViewConfigurationProperties(instance, systemId, viewConfigurationType, configurationProperties)`
    PFN_xrGetViewConfigurationProperties(XrInstance, XrSystemId, XrViewConfigurationType, *mut XrViewConfigurationProperties);
    /// `xrEnumerateViewConfigurationViews(instance, systemId, viewConfigurationType, capacity, count, views)`
    PFN_xrEnumerateViewConfigurationViews(XrInstance, XrSystemId, XrViewConfigurationType, u32, *mut u32, *mut XrViewConfigurationView);
    /// `xrEnumerateSwapchainFormats(session, formatCapacityInput, formatCountOutput, formats)`
    PFN_xrEnumerateSwapchainFormats(XrSession, u32, *mut u32, *mut i64);
    /// `xrCreateSwapchain(session, createInfo, swapchain)`
    PFN_xrCreateSwapchain(XrSession, *const XrSwapchainCreateInfo, *mut XrSwapchain);
    /// `xrDestroySwapchain(swapchain)`
    PFN_xrDestroySwapchain(XrSwapchain);
    /// `xrEnumerateSwapchainImages(swapchain, imageCapacityInput, imageCountOutput, images)`
    PFN_xrEnumerateSwapchainImages(XrSwapchain, u32, *mut u32, *mut XrSwapchainImageBaseHeader);
    /// `xrAcquireSwapchainImage(swapchain, acquireInfo, index)`
    PFN_xrAcquireSwapchainImage(XrSwapchain, *const XrSwapchainImageAcquireInfo, *mut u32);
    /// `xrWaitSwapchainImage(swapchain, waitInfo)`
    PFN_xrWaitSwapchainImage(XrSwapchain, *const XrSwapchainImageWaitInfo);
    /// `xrReleaseSwapchainImage(swapchain, releaseInfo)`
    PFN_xrReleaseSwapchainImage(XrSwapchain, *const XrSwapchainImageReleaseInfo);
    /// `xrBeginSession(session, beginInfo)`
    PFN_xrBeginSession(XrSession, *const XrSessionBeginInfo);
    /// `xrEndSession(session)`
    PFN_xrEndSession(XrSession);
    /// `xrRequestExitSession(session)`
    PFN_xrRequestExitSession(XrSession);
    /// `xrWaitFrame(session, frameWaitInfo, frameState)`
    PFN_xrWaitFrame(XrSession, *const XrFrameWaitInfo, *mut XrFrameState);
    /// `xrBeginFrame(session, frameBeginInfo)`
    PFN_xrBeginFrame(XrSession, *const XrFrameBeginInfo);
    /// `xrEndFrame(session, frameEndInfo)`
    PFN_xrEndFrame(XrSession, *const XrFrameEndInfo);
    /// `xrLocateViews(session, viewLocateInfo, viewState, viewCapacityInput, viewCountOutput, views)`
    PFN_xrLocateViews(XrSession, *const XrViewLocateInfo, *mut XrViewState, u32, *mut u32, *mut XrView);
    /// `xrStringToPath(instance, pathString, path)`
    PFN_xrStringToPath(XrInstance, *const c_char, *mut XrPath);
    /// `xrPathToString(instance, path, bufferCapacityInput, bufferCountOutput, buffer)`
    PFN_xrPathToString(XrInstance, XrPath, u32, *mut u32, *mut c_char);
    /// `xrCreateActionSet(instance, createInfo, actionSet)`
    PFN_xrCreateActionSet(XrInstance, *const XrActionSetCreateInfo, *mut XrActionSet);
    /// `xrDestroyActionSet(actionSet)`
    PFN_xrDestroyActionSet(XrActionSet);
    /// `xrCreateAction(actionSet, createInfo, action)`
    PFN_xrCreateAction(XrActionSet, *const XrActionCreateInfo, *mut XrAction);
    /// `xrDestroyAction(action)`
    PFN_xrDestroyAction(XrAction);
    /// `xrSuggestInteractionProfileBindings(instance, suggestedBindings)`
    PFN_xrSuggestInteractionProfileBindings(XrInstance, *const XrInteractionProfileSuggestedBinding);
    /// `xrAttachSessionActionSets(session, attachInfo)`
    PFN_xrAttachSessionActionSets(XrSession, *const XrSessionActionSetsAttachInfo);
    /// `xrGetCurrentInteractionProfile(session, topLevelUserPath, interactionProfile)`
    PFN_xrGetCurrentInteractionProfile(XrSession, XrPath, *mut XrInteractionProfileState);
    /// `xrGetActionStateBoolean(session, getInfo, state)`
    PFN_xrGetActionStateBoolean(XrSession, *const XrActionStateGetInfo, *mut XrActionStateBoolean);
    /// `xrGetActionStateFloat(session, getInfo, state)`
    PFN_xrGetActionStateFloat(XrSession, *const XrActionStateGetInfo, *mut XrActionStateFloat);
    /// `xrGetActionStateVector2f(session, getInfo, state)`
    PFN_xrGetActionStateVector2f(XrSession, *const XrActionStateGetInfo, *mut XrActionStateVector2f);
    /// `xrGetActionStatePose(session, getInfo, state)`
    PFN_xrGetActionStatePose(XrSession, *const XrActionStateGetInfo, *mut XrActionStatePose);
    /// `xrSyncActions(session, syncInfo)`
    PFN_xrSyncActions(XrSession, *const XrActionsSyncInfo);
    /// `xrEnumerateBoundSourcesForAction(session, enumerateInfo, capacity, count, sources)`
    PFN_xrEnumerateBoundSourcesForAction(XrSession, *const XrBoundSourcesForActionEnumerateInfo, u32, *mut u32, *mut XrPath);
    /// `xrGetInputSourceLocalizedName(session, getInfo, bufferCapacityInput, bufferCountOutput, buffer)`
    PFN_xrGetInputSourceLocalizedName(XrSession, *const XrInputSourceLocalizedNameGetInfo, u32, *mut u32, *mut c_char);
    /// `xrApplyHapticFeedback(session, hapticActionInfo, hapticFeedback)`
    PFN_xrApplyHapticFeedback(XrSession, *const XrHapticActionInfo, *const XrHapticBaseHeader);
    /// `xrStopHapticFeedback(session, hapticActionInfo)`
    PFN_xrStopHapticFeedback(XrSession, *const XrHapticActionInfo);
    /// `xrLocateSpaces(session, locateInfo, spaceLocations)`
    PFN_xrLocateSpaces(XrSession, *const XrSpacesLocateInfo, *mut XrSpaceLocations);
    /// `xrGetVisibilityMaskKHR(session, viewConfigurationType, viewIndex, visibilityMaskType, visibilityMask)`
    PFN_xrGetVisibilityMaskKHR(XrSession, XrViewConfigurationType, u32, XrVisibilityMaskTypeKHR, *mut XrVisibilityMaskKHR);
    /// `xrSetDebugUtilsObjectNameEXT(instance, nameInfo)`
    PFN_xrSetDebugUtilsObjectNameEXT(XrInstance, *const XrDebugUtilsObjectNameInfoEXT);
    /// `xrCreateDebugUtilsMessengerEXT(instance, createInfo, messenger)`
    PFN_xrCreateDebugUtilsMessengerEXT(XrInstance, *const XrDebugUtilsMessengerCreateInfoEXT, *mut XrDebugUtilsMessengerEXT);
    /// `xrDestroyDebugUtilsMessengerEXT(messenger)`
    PFN_xrDestroyDebugUtilsMessengerEXT(XrDebugUtilsMessengerEXT);
    /// `xrSubmitDebugUtilsMessageEXT(instance, messageSeverity, messageTypes, callbackData)`
    PFN_xrSubmitDebugUtilsMessageEXT(
        XrInstance,
        XrDebugUtilsMessageSeverityFlagsEXT,
        XrDebugUtilsMessageTypeFlagsEXT,
        *const XrDebugUtilsMessengerCallbackDataEXT,
    );
    /// `xrSessionBeginDebugUtilsLabelRegionEXT(session, labelInfo)`
    PFN_xrSessionBeginDebugUtilsLabelRegionEXT(XrSession, *const XrDebugUtilsLabelEXT);
    /// `xrSessionEndDebugUtilsLabelRegionEXT(session)`
    PFN_xrSessionEndDebugUtilsLabelRegionEXT(XrSession);
    /// `xrSessionInsertDebugUtilsLabelEXT(session, labelInfo)`
    PFN_xrSessionInsertDebugUtilsLabelEXT(XrSession, *const XrDebugUtilsLabelEXT);
    /// `xrCreateHandTrackerEXT(session, createInfo, handTracker)`
    PFN_xrCreateHandTrackerEXT(XrSession, *const XrHandTrackerCreateInfoEXT, *mut XrHandTrackerEXT);
    /// `xrDestroyHandTrackerEXT(handTracker)`
    PFN_xrDestroyHandTrackerEXT(XrHandTrackerEXT);
    /// `xrLocateHandJointsEXT(handTracker, locateInfo, locations)`
    PFN_xrLocateHandJointsEXT(XrHandTrackerEXT, *const XrHandJointsLocateInfoEXT, *mut XrHandJointLocationsEXT);
    /// `xrEnumerateDisplayRefreshRatesFB(session, capacity, count, displayRefreshRates)`
    PFN_xrEnumerateDisplayRefreshRatesFB(XrSession, u32, *mut u32, *mut f32);
    /// `xrGetDisplayRefreshRateFB(session, displayRefreshRate)`
    PFN_xrGetDisplayRefreshRateFB(XrSession, *mut f32);
    /// `xrRequestDisplayRefreshRateFB(session, displayRefreshRate)`
    PFN_xrRequestDisplayRefreshRateFB(XrSession, f32);
    /// `xrEnumerateViveTrackerPathsHTCX(instance, pathCapacityInput, pathCountOutput, paths)`
    PFN_xrEnumerateViveTrackerPathsHTCX(XrInstance, u32, *mut u32, *mut XrViveTrackerPathsHTCX);
    /// `xrGetD3D11GraphicsRequirementsKHR(instance, systemId, graphicsRequirements)`
    PFN_xrGetD3D11GraphicsRequirementsKHR(XrInstance, XrSystemId, *mut XrGraphicsRequirementsD3D11KHR);
    /// `xrGetD3D12GraphicsRequirementsKHR(instance, systemId, graphicsRequirements)`
    PFN_xrGetD3D12GraphicsRequirementsKHR(XrInstance, XrSystemId, *mut XrGraphicsRequirementsD3D12KHR);
    /// `xrGetOpenGLGraphicsRequirementsKHR(instance, systemId, graphicsRequirements)`
    PFN_xrGetOpenGLGraphicsRequirementsKHR(XrInstance, XrSystemId, *mut XrGraphicsRequirementsOpenGLKHR);
    /// `xrGetVulkanInstanceExtensionsKHR(instance, systemId, bufferCapacityInput, bufferCountOutput, buffer)`
    PFN_xrGetVulkanInstanceExtensionsKHR(XrInstance, XrSystemId, u32, *mut u32, *mut c_char);
    /// `xrGetVulkanDeviceExtensionsKHR(instance, systemId, bufferCapacityInput, bufferCountOutput, buffer)`
    PFN_xrGetVulkanDeviceExtensionsKHR(XrInstance, XrSystemId, u32, *mut u32, *mut c_char);
    /// `xrGetVulkanGraphicsDeviceKHR(instance, systemId, vkInstance, vkPhysicalDevice)`
    PFN_xrGetVulkanGraphicsDeviceKHR(XrInstance, XrSystemId, *mut c_void, *mut *mut c_void);
    /// `xrGetVulkanGraphicsRequirementsKHR(instance, systemId, graphicsRequirements)`
    PFN_xrGetVulkanGraphicsRequirementsKHR(XrInstance, XrSystemId, *mut XrGraphicsRequirementsVulkanKHR);
    /// `xrCreateVulkanInstanceKHR(instance, createInfo, vulkanInstance, vulkanResult)`
    PFN_xrCreateVulkanInstanceKHR(XrInstance, *const XrVulkanInstanceCreateInfoKHR, *mut *mut c_void, *mut i32);
    /// `xrCreateVulkanDeviceKHR(instance, createInfo, vulkanDevice, vulkanResult)`
    PFN_xrCreateVulkanDeviceKHR(XrInstance, *const XrVulkanDeviceCreateInfoKHR, *mut *mut c_void, *mut i32);
    /// `xrGetVulkanGraphicsDevice2KHR(instance, getInfo, vulkanPhysicalDevice)`
    PFN_xrGetVulkanGraphicsDevice2KHR(XrInstance, *const XrVulkanGraphicsDeviceGetInfoKHR, *mut *mut c_void);
    /// `xrConvertWin32PerformanceCounterToTimeKHR(instance, performanceCounter, time)`
    PFN_xrConvertWin32PerformanceCounterToTimeKHR(XrInstance, *const i64, *mut XrTime);
    /// `xrConvertTimeToWin32PerformanceCounterKHR(instance, time, performanceCounter)`
    PFN_xrConvertTimeToWin32PerformanceCounterKHR(XrInstance, XrTime, *mut i64);
    /// `xrConvertTimespecTimeToTimeKHR(instance, timespecTime, time)`
    PFN_xrConvertTimespecTimeToTimeKHR(XrInstance, *const Timespec, *mut XrTime);
    /// `xrConvertTimeToTimespecTimeKHR(instance, time, timespecTime)`
    PFN_xrConvertTimeToTimespecTimeKHR(XrInstance, XrTime, *mut Timespec);
}
