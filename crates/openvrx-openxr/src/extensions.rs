//! The extensions this runtime has.  One belongs here when everything in it
//! is implemented: programs rely on what is in this list.  Some are only for
//! one system.

use crate::sys::{make_version, XrVersion};

/// OpenXR 1.1, which made some extensions part of the interface.
pub const VERSION_1_1: XrVersion = make_version(1, 1, 0);

macro_rules! extensions {
    ($($(#[$doc:meta])* $([$system:meta])? $variant:ident = $name:literal, $version:literal;)*) => {
        /// An extension.
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        #[repr(u8)]
        pub enum Extension {
            $($(#[$doc])* $(#[$system])? $variant,)*
        }

        impl Extension {
            /// Every one, in the order programs see them.
            pub const ALL: &'static [Self] = &[$($(#[$system])? Self::$variant,)*];

            /// Its name.
            pub const fn name(self) -> &'static str {
                match self {
                    $($(#[$system])? Self::$variant => $name,)*
                }
            }

            /// The version of the extension that was implemented.
            pub const fn version(self) -> u32 {
                match self {
                    $($(#[$system])? Self::$variant => $version,)*
                }
            }
        }
    };
}

extensions! {
    /// Programs that draw with Direct3D 11.
    [cfg(windows)] D3d11 = "XR_KHR_D3D11_enable", 11;
    /// Programs that draw with Direct3D 12.
    [cfg(windows)] D3d12 = "XR_KHR_D3D12_enable", 11;
    /// Programs that draw with Vulkan and make their own device.
    Vulkan = "XR_KHR_vulkan_enable", 8;
    /// Programs that draw with Vulkan and let the runtime make the device.
    Vulkan2 = "XR_KHR_vulkan_enable2", 4;
    /// Programs that draw with OpenGL.
    [cfg(windows)] OpenGl = "XR_KHR_opengl_enable", 11;
    /// Programs that don't draw at all.
    Headless = "XR_MND_headless", 2;

    /// Depth of the pictures, for better reprojection.
    LayerDepth = "XR_KHR_composition_layer_depth", 6;
    /// Pictures on a cylinder.
    LayerCylinder = "XR_KHR_composition_layer_cylinder", 4;
    /// Pictures on a sphere.
    LayerEquirect = "XR_KHR_composition_layer_equirect", 3;
    /// Pictures on a sphere, said with angles.
    LayerEquirect2 = "XR_KHR_composition_layer_equirect2", 1;
    /// A tint for layers.
    LayerColorScaleBias = "XR_KHR_composition_layer_color_scale_bias", 5;
    /// Pictures whose first row is the lowest one.
    LayerImageLayout = "XR_FB_composition_layer_image_layout", 1;

    /// Times on Windows' performance counter.
    [cfg(windows)] Win32Time = "XR_KHR_win32_convert_performance_counter_time", 1;
    /// Times as `clock_gettime` tells them.
    [cfg(not(windows))] TimespecTime = "XR_KHR_convert_timespec_time", 1;
    /// The part of the picture nobody can see.
    VisibilityMask = "XR_KHR_visibility_mask", 2;
    /// Vulkan's input attachments.
    InputAttachment = "XR_KHR_swapchain_usage_input_attachment_bit", 3;
    /// The same before Khronos adopted it.
    InputAttachmentMnd = "XR_MND_swapchain_usage_input_attachment_bit", 2;
    /// Many spaces at once; part of OpenXR 1.1.
    LocateSpaces = "XR_KHR_locate_spaces", 1;
    /// Part of OpenXR 1.1: the pose `grip_surface`, among others.
    Maintenance1 = "XR_KHR_maintenance1", 1;
    /// A space on the floor below where the user sits; part of OpenXR 1.1.
    LocalFloor = "XR_EXT_local_floor", 1;
    /// The refresh rate of the display.
    RefreshRate = "XR_FB_display_refresh_rate", 1;
    /// Whether the headset is worn.
    UserPresence = "XR_EXT_user_presence", 1;
    /// Messages for developers.
    DebugUtils = "XR_EXT_debug_utils", 5;

    /// Fingers.
    HandTracking = "XR_EXT_hand_tracking", 4;
    /// Fingers as they are or as if the hand were empty.
    MotionRange = "XR_EXT_hand_joints_motion_range", 1;
    /// A pose in the middle of the palm.
    PalmPose = "XR_EXT_palm_pose", 3;
    /// Priorities of action sets that change while a session runs.
    ActionSetPriority = "XR_EXT_active_action_set_priority", 1;

    /// Controllers of the HP Reverb G2.
    HpMixedReality = "XR_EXT_hp_mixed_reality_controller", 1;
    /// Controllers of the Samsung Odyssey.
    SamsungOdyssey = "XR_EXT_samsung_odyssey_controller", 1;
    /// Controllers of the Vive Cosmos.
    ViveCosmos = "XR_HTC_vive_cosmos_controller_interaction", 1;
    /// Controllers of the Vive Focus 3.
    ViveFocus3 = "XR_HTC_vive_focus3_controller_interaction", 2;
    /// Controllers of PICO headsets.
    Pico = "XR_BD_controller_interaction", 2;
    /// Controllers of the Quest Pro.
    TouchPro = "XR_FB_touch_controller_pro", 1;
    /// Controllers of the Quest 3.
    TouchPlus = "XR_META_touch_controller_plus", 1;
    /// Vive trackers.
    ViveTracker = "XR_HTCX_vive_tracker_interaction", 3;
}

impl Extension {
    /// The extension of that name.
    pub fn find(name: &str) -> Option<Self> {
        Self::ALL.iter().copied().find(|extension| extension.name() == name)
    }
}

/// The extensions a program enabled.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Enabled(u64);

const _: () = assert!(Extension::ALL.len() <= 64, "there is a bit for each");

impl Enabled {
    /// Add one.
    pub fn add(&mut self, extension: Extension) {
        self.0 |= 1 << extension as u32;
    }

    /// Whether the program enabled it.
    pub fn has(self, extension: Extension) -> bool {
        self.0 & (1 << extension as u32) != 0
    }

    /// Those that are enabled.
    pub fn names(self) -> Vec<&'static str> {
        Extension::ALL.iter().filter(|e| self.has(**e)).map(|e| e.name()).collect()
    }
}

impl FromIterator<Extension> for Enabled {
    fn from_iter<T: IntoIterator<Item = Extension>>(extensions: T) -> Self {
        let mut enabled = Self::default();
        extensions.into_iter().for_each(|extension| enabled.add(extension));
        enabled
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sys::XR_MAX_EXTENSION_NAME_SIZE;

    #[test]
    fn extensions_have_names_the_interface_has_room_for() {
        for (i, extension) in Extension::ALL.iter().enumerate() {
            let name = extension.name();
            assert!(name.starts_with("XR_") && name.len() < XR_MAX_EXTENSION_NAME_SIZE && extension.version() > 0, "{name}");
            assert!(Extension::ALL[..i].iter().all(|other| other.name() != name), "{name} is there twice");
        }
    }

    #[test]
    fn only_what_was_enabled_is_enabled() {
        let enabled: Enabled = [Extension::Vulkan, Extension::ViveTracker].into_iter().collect();
        assert!(enabled.has(Extension::Vulkan) && enabled.has(Extension::ViveTracker));
        assert!(!enabled.has(Extension::Vulkan2) && !Enabled::default().has(Extension::Vulkan));
        assert_eq!(enabled.names(), ["XR_KHR_vulkan_enable", "XR_HTCX_vive_tracker_interaction"]);
        assert_eq!(Extension::find("XR_KHR_vulkan_enable"), Some(Extension::Vulkan));
        assert_eq!(Extension::find("XR_KHR_composition_layer_cube"), None, "cube maps can't be shared");
    }

    #[test]
    fn each_system_has_its_own_graphics_and_clock() {
        for name in ["XR_KHR_D3D11_enable", "XR_KHR_D3D12_enable", "XR_KHR_opengl_enable", "XR_KHR_win32_convert_performance_counter_time"] {
            assert_eq!(Extension::find(name).is_some(), cfg!(windows), "{name}");
        }
        assert_eq!(Extension::find("XR_KHR_convert_timespec_time").is_some(), cfg!(not(windows)));
    }
}
