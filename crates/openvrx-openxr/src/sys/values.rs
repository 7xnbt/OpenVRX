//! Enumerations and sets of bits.

use super::XrFlags64;

/// Plain numbers with the names of the specification.
macro_rules! values {
    ($($(#[$doc:meta])* $type:ident: $repr:ty { $($(#[$value_doc:meta])* $name:ident = $value:literal,)* })*) => {$(
        $(#[$doc])*
        pub type $type = $repr;
        $($(#[$value_doc])* pub const $name: $type = $value;)*
    )*};
}

values! {
    /// What kind of device a program wants.
    XrFormFactor: i32 {
        /// A headset.
        XR_FORM_FACTOR_HEAD_MOUNTED_DISPLAY = 1,
        /// A phone or tablet.
        XR_FORM_FACTOR_HANDHELD_DISPLAY = 2,
    }
    /// How many pictures a frame consists of.
    XrViewConfigurationType: i32 {
        /// One.
        XR_VIEW_CONFIGURATION_TYPE_PRIMARY_MONO = 1,
        /// One for each eye.
        XR_VIEW_CONFIGURATION_TYPE_PRIMARY_STEREO = 2,
    }
    /// How the picture is mixed with the surroundings.
    XrEnvironmentBlendMode: i32 {
        /// Not at all.
        XR_ENVIRONMENT_BLEND_MODE_OPAQUE = 1,
        /// Light is added.
        XR_ENVIRONMENT_BLEND_MODE_ADDITIVE = 2,
        /// By the picture's alpha.
        XR_ENVIRONMENT_BLEND_MODE_ALPHA_BLEND = 3,
    }
    /// Spaces every runtime knows.
    XrReferenceSpaceType: i32 {
        /// The head.
        XR_REFERENCE_SPACE_TYPE_VIEW = 1,
        /// Where the head was when the user last said "here": seated use.
        XR_REFERENCE_SPACE_TYPE_LOCAL = 2,
        /// The middle of the play area, on the floor.
        XR_REFERENCE_SPACE_TYPE_STAGE = 3,
        /// Like `LOCAL`, on the floor.
        XR_REFERENCE_SPACE_TYPE_LOCAL_FLOOR = 1_000_426_000,
    }
    /// What an action is.
    XrActionType: i32 {
        /// Yes or no.
        XR_ACTION_TYPE_BOOLEAN_INPUT = 1,
        /// A number.
        XR_ACTION_TYPE_FLOAT_INPUT = 2,
        /// Two numbers.
        XR_ACTION_TYPE_VECTOR2F_INPUT = 3,
        /// A pose.
        XR_ACTION_TYPE_POSE_INPUT = 4,
        /// Something to feel.
        XR_ACTION_TYPE_VIBRATION_OUTPUT = 100,
    }
    /// Which eye sees a layer.
    XrEyeVisibility: i32 {
        /// Both.
        XR_EYE_VISIBILITY_BOTH = 0,
        /// The left one.
        XR_EYE_VISIBILITY_LEFT = 1,
        /// The right one.
        XR_EYE_VISIBILITY_RIGHT = 2,
    }
    /// What an object is, for messages about it.
    XrObjectType: i32 {
        /// Unknown.
        XR_OBJECT_TYPE_UNKNOWN = 0,
        /// An instance.
        XR_OBJECT_TYPE_INSTANCE = 1,
        /// A session.
        XR_OBJECT_TYPE_SESSION = 2,
        /// A swapchain.
        XR_OBJECT_TYPE_SWAPCHAIN = 3,
        /// A space.
        XR_OBJECT_TYPE_SPACE = 4,
        /// An action set.
        XR_OBJECT_TYPE_ACTION_SET = 5,
        /// An action.
        XR_OBJECT_TYPE_ACTION = 6,
        /// A messenger.
        XR_OBJECT_TYPE_DEBUG_UTILS_MESSENGER_EXT = 1_000_019_000,
        /// A hand tracker.
        XR_OBJECT_TYPE_HAND_TRACKER_EXT = 1_000_051_000,
    }
    /// What to fetch about the part of the picture nobody can see.
    XrVisibilityMaskTypeKHR: i32 {
        /// Triangles over the invisible part.
        XR_VISIBILITY_MASK_TYPE_HIDDEN_TRIANGLE_MESH_KHR = 1,
        /// Triangles over the visible part.
        XR_VISIBILITY_MASK_TYPE_VISIBLE_TRIANGLE_MESH_KHR = 2,
        /// The line between the two.
        XR_VISIBILITY_MASK_TYPE_LINE_LOOP_KHR = 3,
    }
    /// Which hand.
    XrHandEXT: i32 {
        /// Left.
        XR_HAND_LEFT_EXT = 1,
        /// Right.
        XR_HAND_RIGHT_EXT = 2,
    }
    /// Which joints of a hand.
    XrHandJointSetEXT: i32 {
        /// The 26 of `XrHandJointEXT`.
        XR_HAND_JOINT_SET_DEFAULT_EXT = 0,
    }
    /// How far fingers may bend.
    XrHandJointsMotionRangeEXT: i32 {
        /// As if the hand were empty.
        XR_HAND_JOINTS_MOTION_RANGE_UNOBSTRUCTED_EXT = 1,
        /// Around the controller.
        XR_HAND_JOINTS_MOTION_RANGE_CONFORMING_TO_CONTROLLER_EXT = 2,
    }

    /// What an instance may be created with; nothing is defined.
    XrInstanceCreateFlags: XrFlags64 {}
    /// What a session may be created with; nothing is defined.
    XrSessionCreateFlags: XrFlags64 {}
    /// Which parts of a pose to believe.
    XrSpaceLocationFlags: XrFlags64 {
        /// The orientation is set.
        XR_SPACE_LOCATION_ORIENTATION_VALID_BIT = 0x1,
        /// The position is set.
        XR_SPACE_LOCATION_POSITION_VALID_BIT = 0x2,
        /// The orientation is measured, not guessed.
        XR_SPACE_LOCATION_ORIENTATION_TRACKED_BIT = 0x4,
        /// The position is measured, not guessed.
        XR_SPACE_LOCATION_POSITION_TRACKED_BIT = 0x8,
    }
    /// The same bits for all views together.
    XrViewStateFlags: XrFlags64 {}
    /// Which velocities to believe.
    XrSpaceVelocityFlags: XrFlags64 {
        /// The linear one is set.
        XR_SPACE_VELOCITY_LINEAR_VALID_BIT = 0x1,
        /// The angular one is set.
        XR_SPACE_VELOCITY_ANGULAR_VALID_BIT = 0x2,
    }
    /// Special swapchains.
    XrSwapchainCreateFlags: XrFlags64 {
        /// Its content may not be read by others.
        XR_SWAPCHAIN_CREATE_PROTECTED_CONTENT_BIT = 0x1,
        /// It is drawn once.
        XR_SWAPCHAIN_CREATE_STATIC_IMAGE_BIT = 0x2,
    }
    /// What a program will do with a swapchain's images.
    XrSwapchainUsageFlags: XrFlags64 {
        /// Draw colour into it.
        XR_SWAPCHAIN_USAGE_COLOR_ATTACHMENT_BIT = 0x1,
        /// Use it as depth buffer.
        XR_SWAPCHAIN_USAGE_DEPTH_STENCIL_ATTACHMENT_BIT = 0x2,
        /// Write to it from shaders.
        XR_SWAPCHAIN_USAGE_UNORDERED_ACCESS_BIT = 0x4,
        /// Copy from it.
        XR_SWAPCHAIN_USAGE_TRANSFER_SRC_BIT = 0x8,
        /// Copy to it.
        XR_SWAPCHAIN_USAGE_TRANSFER_DST_BIT = 0x10,
        /// Read it in shaders.
        XR_SWAPCHAIN_USAGE_SAMPLED_BIT = 0x20,
        /// View it in another format.
        XR_SWAPCHAIN_USAGE_MUTABLE_FORMAT_BIT = 0x40,
        /// Use it as input attachment (Vulkan).
        XR_SWAPCHAIN_USAGE_INPUT_ATTACHMENT_BIT_KHR = 0x80,
    }
    /// How a layer is mixed with what is behind it.
    XrCompositionLayerFlags: XrFlags64 {
        /// Correct the lenses' colour fringes.
        XR_COMPOSITION_LAYER_CORRECT_CHROMATIC_ABERRATION_BIT = 0x1,
        /// Blend by the picture's alpha.
        XR_COMPOSITION_LAYER_BLEND_TEXTURE_SOURCE_ALPHA_BIT = 0x2,
        /// Colour was not multiplied by alpha.
        XR_COMPOSITION_LAYER_UNPREMULTIPLIED_ALPHA_BIT = 0x4,
    }
    /// How a layer's image is stored.
    XrCompositionLayerImageLayoutFlagsFB: XrFlags64 {
        /// The first row is the lowest one.
        XR_COMPOSITION_LAYER_IMAGE_LAYOUT_VERTICAL_FLIP_BIT_FB = 0x1,
    }
    /// Parts of the name of an input.
    XrInputSourceLocalizedNameFlags: XrFlags64 {
        /// "Left hand".
        XR_INPUT_SOURCE_LOCALIZED_NAME_USER_PATH_BIT = 0x1,
        /// "Index controller".
        XR_INPUT_SOURCE_LOCALIZED_NAME_INTERACTION_PROFILE_BIT = 0x2,
        /// "Trigger".
        XR_INPUT_SOURCE_LOCALIZED_NAME_COMPONENT_BIT = 0x4,
    }
    /// How bad a message is.
    XrDebugUtilsMessageSeverityFlagsEXT: XrFlags64 {
        /// For those who want to know everything.
        XR_DEBUG_UTILS_MESSAGE_SEVERITY_VERBOSE_BIT_EXT = 0x1,
        /// Good to know.
        XR_DEBUG_UTILS_MESSAGE_SEVERITY_INFO_BIT_EXT = 0x10,
        /// Probably not intended.
        XR_DEBUG_UTILS_MESSAGE_SEVERITY_WARNING_BIT_EXT = 0x100,
        /// It didn't work.
        XR_DEBUG_UTILS_MESSAGE_SEVERITY_ERROR_BIT_EXT = 0x1000,
    }
    /// What a message is about.
    XrDebugUtilsMessageTypeFlagsEXT: XrFlags64 {
        /// Anything else.
        XR_DEBUG_UTILS_MESSAGE_TYPE_GENERAL_BIT_EXT = 0x1,
        /// A rule of the interface.
        XR_DEBUG_UTILS_MESSAGE_TYPE_VALIDATION_BIT_EXT = 0x2,
        /// Speed.
        XR_DEBUG_UTILS_MESSAGE_TYPE_PERFORMANCE_BIT_EXT = 0x4,
        /// The runtime doesn't follow the specification.
        XR_DEBUG_UTILS_MESSAGE_TYPE_CONFORMANCE_BIT_EXT = 0x8,
    }
}

/// Where a session is in its life.
#[repr(transparent)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, PartialOrd, Ord)]
pub struct XrSessionState(pub i32);

impl XrSessionState {
    /// Not a state.
    pub const UNKNOWN: Self = Self(0);
    /// The runtime doesn't want pictures.
    pub const IDLE: Self = Self(1);
    /// The runtime wants the program to begin.
    pub const READY: Self = Self(2);
    /// The program runs in step, and nobody sees it.
    pub const SYNCHRONIZED: Self = Self(3);
    /// Its pictures are shown.
    pub const VISIBLE: Self = Self(4);
    /// It has the controllers too.
    pub const FOCUSED: Self = Self(5);
    /// The runtime wants the program to end the session.
    pub const STOPPING: Self = Self(6);
    /// The session is about to be lost.
    pub const LOSS_PENDING: Self = Self(7);
    /// The user wants the program to quit.
    pub const EXITING: Self = Self(8);
}

impl std::fmt::Display for XrSessionState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match *self {
            Self::IDLE => "IDLE",
            Self::READY => "READY",
            Self::SYNCHRONIZED => "SYNCHRONIZED",
            Self::VISIBLE => "VISIBLE",
            Self::FOCUSED => "FOCUSED",
            Self::STOPPING => "STOPPING",
            Self::LOSS_PENDING => "LOSS_PENDING",
            Self::EXITING => "EXITING",
            _ => "UNKNOWN",
        })
    }
}
