//! Structures for instances, systems, sessions, spaces, views and frames.

use std::ffi::{c_char, c_void};

use super::*;

plain_structures! {
    /// Two numbers.
    XrVector2f, 8 {
        x @ 0: f32,
        y @ 4: f32,
    }
    /// A position, direction or velocity.
    XrVector3f, 12 {
        x @ 0: f32,
        y @ 4: f32,
        z @ 8: f32,
    }
    /// An orientation.
    XrQuaternionf, 16 {
        x @ 0: f32,
        y @ 4: f32,
        z @ 8: f32,
        w @ 12: f32,
    }
    /// Orientation and position, in this order.
    XrPosef, 28 {
        orientation @ 0: XrQuaternionf,
        position @ 16: XrVector3f,
    }
    /// A field of view in radians: left and down are negative.
    XrFovf, 16 {
        angle_left @ 0: f32,
        angle_right @ 4: f32,
        angle_up @ 8: f32,
        angle_down @ 12: f32,
    }
    /// A corner of a rectangle in pixels.
    XrOffset2Di, 8 {
        x @ 0: i32,
        y @ 4: i32,
    }
    /// A size in pixels.
    XrExtent2Di, 8 {
        width @ 0: i32,
        height @ 4: i32,
    }
    /// A rectangle in pixels.
    XrRect2Di, 16 {
        offset @ 0: XrOffset2Di,
        extent @ 8: XrExtent2Di,
    }
    /// A size in metres.
    XrExtent2Df, 8 {
        width @ 0: f32,
        height @ 4: f32,
    }
    /// A colour.
    XrColor4f, 16 {
        r @ 0: f32,
        g @ 4: f32,
        b @ 8: f32,
        a @ 12: f32,
    }
    /// Which program creates an instance.
    XrApplicationInfo, 272 {
        application_name @ 0: [u8; XR_MAX_APPLICATION_NAME_SIZE],
        application_version @ 128: u32,
        engine_name @ 132: [u8; XR_MAX_ENGINE_NAME_SIZE],
        engine_version @ 260: u32,
        api_version @ 264: XrVersion,
    }
    /// What a system can show.
    XrSystemGraphicsProperties, 12 {
        max_swapchain_image_height @ 0: u32,
        max_swapchain_image_width @ 4: u32,
        max_layer_count @ 8: u32,
    }
    /// What a system can track.
    XrSystemTrackingProperties, 8 {
        orientation_tracking @ 0: XrBool32,
        position_tracking @ 4: XrBool32,
    }
    /// Where one of many spaces is.
    XrSpaceLocationData, 40 {
        location_flags @ 0: XrSpaceLocationFlags,
        pose @ 8: XrPosef,
    }
    /// How one of many spaces moves.
    XrSpaceVelocityData, 32 {
        velocity_flags @ 0: XrSpaceVelocityFlags,
        linear_velocity @ 8: XrVector3f,
        angular_velocity @ 20: XrVector3f,
    }
}

structures! {
    /// An API layer.
    XrApiLayerProperties = API_LAYER_PROPERTIES, 544 {
        layer_name @ 16: [u8; XR_MAX_API_LAYER_NAME_SIZE],
        spec_version @ 272: XrVersion,
        layer_version @ 280: u32,
        description @ 284: [u8; XR_MAX_API_LAYER_DESCRIPTION_SIZE],
    }
    /// An extension.
    XrExtensionProperties = EXTENSION_PROPERTIES, 152 {
        extension_name @ 16: [u8; XR_MAX_EXTENSION_NAME_SIZE],
        extension_version @ 144: u32,
    }
    /// What a program wants from an instance.
    XrInstanceCreateInfo = INSTANCE_CREATE_INFO, 328 {
        create_flags @ 16: XrInstanceCreateFlags,
        application_info @ 24: XrApplicationInfo,
        enabled_api_layer_count @ 296: u32,
        enabled_api_layer_names @ 304: *const *const c_char,
        enabled_extension_count @ 312: u32,
        enabled_extension_names @ 320: *const *const c_char,
    }
    /// Who the runtime is.
    XrInstanceProperties = INSTANCE_PROPERTIES, 152 {
        runtime_version @ 16: XrVersion,
        runtime_name @ 24: [u8; XR_MAX_RUNTIME_NAME_SIZE],
    }
    /// Which system a program wants.
    XrSystemGetInfo = SYSTEM_GET_INFO, 24 {
        form_factor @ 16: XrFormFactor,
    }
    /// What a system is.
    XrSystemProperties = SYSTEM_PROPERTIES, 304 {
        system_id @ 16: XrSystemId,
        vendor_id @ 24: u32,
        system_name @ 28: [u8; XR_MAX_SYSTEM_NAME_SIZE],
        graphics_properties @ 284: XrSystemGraphicsProperties,
        tracking_properties @ 296: XrSystemTrackingProperties,
    }
    /// What a program wants from a session.
    XrSessionCreateInfo = SESSION_CREATE_INFO, 32 {
        create_flags @ 16: XrSessionCreateFlags,
        system_id @ 24: XrSystemId,
    }
    /// How a session begins.
    XrSessionBeginInfo = SESSION_BEGIN_INFO, 24 {
        primary_view_configuration_type @ 16: XrViewConfigurationType,
    }
    /// What a program wants from a swapchain.
    XrSwapchainCreateInfo = SWAPCHAIN_CREATE_INFO, 64 {
        create_flags @ 16: XrSwapchainCreateFlags,
        usage_flags @ 24: XrSwapchainUsageFlags,
        format @ 32: i64,
        sample_count @ 40: u32,
        width @ 44: u32,
        height @ 48: u32,
        face_count @ 52: u32,
        array_size @ 56: u32,
        mip_count @ 60: u32,
    }
    /// Nothing so far.
    XrSwapchainImageAcquireInfo = SWAPCHAIN_IMAGE_ACQUIRE_INFO, 16 {}
    /// How long to wait for an image.
    XrSwapchainImageWaitInfo = SWAPCHAIN_IMAGE_WAIT_INFO, 24 {
        timeout @ 16: XrDuration,
    }
    /// Nothing so far.
    XrSwapchainImageReleaseInfo = SWAPCHAIN_IMAGE_RELEASE_INFO, 16 {}
    /// A space fixed to something the runtime knows.
    XrReferenceSpaceCreateInfo = REFERENCE_SPACE_CREATE_INFO, 48 {
        reference_space_type @ 16: XrReferenceSpaceType,
        pose_in_reference_space @ 20: XrPosef,
    }
    /// A space fixed to a pose action.
    XrActionSpaceCreateInfo = ACTION_SPACE_CREATE_INFO, 64 {
        action @ 16: XrAction,
        subaction_path @ 24: XrPath,
        pose_in_action_space @ 32: XrPosef,
    }
    /// Where a space is.
    XrSpaceLocation = SPACE_LOCATION, 56 {
        location_flags @ 16: XrSpaceLocationFlags,
        pose @ 24: XrPosef,
    }
    /// How a space moves.
    XrSpaceVelocity = SPACE_VELOCITY, 48 {
        velocity_flags @ 16: XrSpaceVelocityFlags,
        linear_velocity @ 24: XrVector3f,
        angular_velocity @ 36: XrVector3f,
    }
    /// Many spaces at once.
    XrSpacesLocateInfo = SPACES_LOCATE_INFO, 48 {
        base_space @ 16: XrSpace,
        time @ 24: XrTime,
        space_count @ 32: u32,
        spaces @ 40: *const XrSpace,
    }
    /// Where they are.
    XrSpaceLocations = SPACE_LOCATIONS, 32 {
        location_count @ 16: u32,
        locations @ 24: *mut XrSpaceLocationData,
    }
    /// How they move.
    XrSpaceVelocities = SPACE_VELOCITIES, 32 {
        velocity_count @ 16: u32,
        velocities @ 24: *mut XrSpaceVelocityData,
    }
    /// A view configuration.
    XrViewConfigurationProperties = VIEW_CONFIGURATION_PROPERTIES, 24 {
        view_configuration_type @ 16: XrViewConfigurationType,
        fov_mutable @ 20: XrBool32,
    }
    /// How large the pictures of a view should be.
    XrViewConfigurationView = VIEW_CONFIGURATION_VIEW, 40 {
        recommended_image_rect_width @ 16: u32,
        max_image_rect_width @ 20: u32,
        recommended_image_rect_height @ 24: u32,
        max_image_rect_height @ 28: u32,
        recommended_swapchain_sample_count @ 32: u32,
        max_swapchain_sample_count @ 36: u32,
    }
    /// Which views, when and relative to what.
    XrViewLocateInfo = VIEW_LOCATE_INFO, 40 {
        view_configuration_type @ 16: XrViewConfigurationType,
        display_time @ 24: XrTime,
        space @ 32: XrSpace,
    }
    /// What to believe about the views.
    XrViewState = VIEW_STATE, 24 {
        view_state_flags @ 16: XrViewStateFlags,
    }
    /// An eye.
    XrView = VIEW, 64 {
        pose @ 16: XrPosef,
        fov @ 44: XrFovf,
    }
    /// Nothing so far.
    XrFrameWaitInfo = FRAME_WAIT_INFO, 16 {}
    /// When the next frame is seen.
    XrFrameState = FRAME_STATE, 40 {
        predicted_display_time @ 16: XrTime,
        predicted_display_period @ 24: XrDuration,
        should_render @ 32: XrBool32,
    }
    /// Nothing so far.
    XrFrameBeginInfo = FRAME_BEGIN_INFO, 16 {}
    /// A frame.
    XrFrameEndInfo = FRAME_END_INFO, 40 {
        display_time @ 16: XrTime,
        environment_blend_mode @ 24: XrEnvironmentBlendMode,
        layer_count @ 28: u32,
        layers @ 32: *const *const XrCompositionLayerBaseHeader,
    }
}

impl XrPosef {
    /// Nowhere special.
    pub const IDENTITY: Self =
        Self { orientation: XrQuaternionf { x: 0.0, y: 0.0, z: 0.0, w: 1.0 }, position: XrVector3f { x: 0.0, y: 0.0, z: 0.0 } };
}

/// The beginning of the images of a swapchain.
pub type XrSwapchainImageBaseHeader = XrBaseStructure;

/// What the loader says about itself and wants (interface version 1).
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct XrNegotiateLoaderInfo {
    /// [`Self::STRUCT_TYPE`].
    pub struct_type: u32,
    /// 1.
    pub struct_version: u32,
    /// Size of this structure.
    pub struct_size: usize,
    /// Lowest version of this negotiation the loader can do.
    pub min_interface_version: u32,
    /// Highest one.
    pub max_interface_version: u32,
    /// Lowest OpenXR version it wants.
    pub min_api_version: XrVersion,
    /// Highest one.
    pub max_api_version: XrVersion,
}

impl XrNegotiateLoaderInfo {
    /// Value of `struct_type`.
    pub const STRUCT_TYPE: u32 = 1;
}

/// What the runtime answers.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct XrNegotiateRuntimeRequest {
    /// [`Self::STRUCT_TYPE`], filled in by the loader.
    pub struct_type: u32,
    /// 1, filled in by the loader.
    pub struct_version: u32,
    /// Size of this structure, filled in by the loader.
    pub struct_size: usize,
    /// Version of the negotiation the runtime chose.
    pub runtime_interface_version: u32,
    /// Version of OpenXR it implements.
    pub runtime_api_version: XrVersion,
    /// Where all other functions come from.
    pub get_instance_proc_addr: Option<PFN_xrGetInstanceProcAddr>,
}

impl XrNegotiateRuntimeRequest {
    /// Value of `struct_type`.
    pub const STRUCT_TYPE: u32 = 3;
}

// Offsets as the loader reads and writes them.
const _: () = {
    use std::mem::{offset_of, size_of};
    assert!(size_of::<XrBaseStructure>() == 16 && offset_of!(XrBaseStructure, next) == 8);
    assert!(size_of::<XrNegotiateLoaderInfo>() == 40);
    assert!(offset_of!(XrNegotiateLoaderInfo, struct_size) == 8);
    assert!(offset_of!(XrNegotiateLoaderInfo, min_interface_version) == 16);
    assert!(offset_of!(XrNegotiateLoaderInfo, max_interface_version) == 20);
    assert!(offset_of!(XrNegotiateLoaderInfo, min_api_version) == 24);
    assert!(offset_of!(XrNegotiateLoaderInfo, max_api_version) == 32);
    assert!(size_of::<XrNegotiateRuntimeRequest>() == 40);
    assert!(offset_of!(XrNegotiateRuntimeRequest, struct_size) == 8);
    assert!(offset_of!(XrNegotiateRuntimeRequest, runtime_interface_version) == 16);
    assert!(offset_of!(XrNegotiateRuntimeRequest, runtime_api_version) == 24);
    assert!(offset_of!(XrNegotiateRuntimeRequest, get_instance_proc_addr) == 32);
    assert!(size_of::<*const c_void>() == 8, "the runtime is for 64-bit programs");
};
