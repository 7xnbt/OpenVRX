//! Structures for what a frame consists of.

use super::*;

plain_structures! {
    /// A part of a swapchain's image.
    XrSwapchainSubImage, 32 {
        swapchain @ 0: XrSwapchain,
        image_rect @ 8: XrRect2Di,
        image_array_index @ 24: u32,
    }
}

/// The beginning of every layer.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct XrCompositionLayerBaseHeader {
    /// Which layer it is.
    pub ty: XrStructureType,
    /// More about the layer, or null.
    pub next: *mut c_void,
    /// How it is blended.
    pub layer_flags: XrCompositionLayerFlags,
    /// Where it is.
    pub space: XrSpace,
}

const _: () = {
    use std::mem::{offset_of, size_of};
    assert!(size_of::<XrCompositionLayerBaseHeader>() == 32);
    assert!(offset_of!(XrCompositionLayerBaseHeader, layer_flags) == 16);
    assert!(offset_of!(XrCompositionLayerBaseHeader, space) == 24);
};

structures! {
    /// One eye of a projection layer.
    XrCompositionLayerProjectionView = COMPOSITION_LAYER_PROJECTION_VIEW, 96 {
        pose @ 16: XrPosef,
        fov @ 44: XrFovf,
        sub_image @ 64: XrSwapchainSubImage,
    }
    /// The world as each eye sees it.
    XrCompositionLayerProjection = COMPOSITION_LAYER_PROJECTION, 48 {
        layer_flags @ 16: XrCompositionLayerFlags,
        space @ 24: XrSpace,
        view_count @ 32: u32,
        views @ 40: *const XrCompositionLayerProjectionView,
    }
    /// A flat picture.
    XrCompositionLayerQuad = COMPOSITION_LAYER_QUAD, 112 {
        layer_flags @ 16: XrCompositionLayerFlags,
        space @ 24: XrSpace,
        eye_visibility @ 32: XrEyeVisibility,
        sub_image @ 40: XrSwapchainSubImage,
        pose @ 72: XrPosef,
        size @ 100: XrExtent2Df,
    }
    /// Depth of a projection layer's eye (`XR_KHR_composition_layer_depth`).
    XrCompositionLayerDepthInfoKHR = COMPOSITION_LAYER_DEPTH_INFO_KHR, 64 {
        sub_image @ 16: XrSwapchainSubImage,
        min_depth @ 48: f32,
        max_depth @ 52: f32,
        near_z @ 56: f32,
        far_z @ 60: f32,
    }
    /// A picture on the inside of a cylinder (`XR_KHR_composition_layer_cylinder`).
    XrCompositionLayerCylinderKHR = COMPOSITION_LAYER_CYLINDER_KHR, 112 {
        layer_flags @ 16: XrCompositionLayerFlags,
        space @ 24: XrSpace,
        eye_visibility @ 32: XrEyeVisibility,
        sub_image @ 40: XrSwapchainSubImage,
        pose @ 72: XrPosef,
        radius @ 100: f32,
        central_angle @ 104: f32,
        aspect_ratio @ 108: f32,
    }
    /// A picture on the inside of a sphere (`XR_KHR_composition_layer_equirect`).
    XrCompositionLayerEquirectKHR = COMPOSITION_LAYER_EQUIRECT_KHR, 120 {
        layer_flags @ 16: XrCompositionLayerFlags,
        space @ 24: XrSpace,
        eye_visibility @ 32: XrEyeVisibility,
        sub_image @ 40: XrSwapchainSubImage,
        pose @ 72: XrPosef,
        radius @ 100: f32,
        scale @ 104: XrVector2f,
        bias @ 112: XrVector2f,
    }
    /// The same, said with angles (`XR_KHR_composition_layer_equirect2`).
    XrCompositionLayerEquirect2KHR = COMPOSITION_LAYER_EQUIRECT2_KHR, 120 {
        layer_flags @ 16: XrCompositionLayerFlags,
        space @ 24: XrSpace,
        eye_visibility @ 32: XrEyeVisibility,
        sub_image @ 40: XrSwapchainSubImage,
        pose @ 72: XrPosef,
        radius @ 100: f32,
        central_horizontal_angle @ 104: f32,
        upper_vertical_angle @ 108: f32,
        lower_vertical_angle @ 112: f32,
    }
    /// A tint (`XR_KHR_composition_layer_color_scale_bias`).
    XrCompositionLayerColorScaleBiasKHR = COMPOSITION_LAYER_COLOR_SCALE_BIAS_KHR, 48 {
        color_scale @ 16: XrColor4f,
        color_bias @ 32: XrColor4f,
    }
    /// How the image is stored (`XR_FB_composition_layer_image_layout`).
    XrCompositionLayerImageLayoutFB = COMPOSITION_LAYER_IMAGE_LAYOUT_FB, 24 {
        flags @ 16: XrCompositionLayerImageLayoutFlagsFB,
    }
}
