//! The OpenXR interface, as C programs see it.
//!
//! Names, numbers and layouts of the interface are facts; they were written
//! down from the specification (OpenXR 1.1, Khronos Group) and from the lists
//! of members, constants and functions in its C header.  Members are called
//! what the specification calls them, in Rust's spelling, so what one means
//! is said there and not repeated here.
//!
//! Every structure states its size and the offset of every member, and the
//! compiler checks them.  Enumerations are plain numbers: a program may pass
//! a value nobody has heard of, and that must not be undefined behaviour.

mod core;
mod events;
mod extensions;
mod functions;
mod graphics;
mod input;
mod layers;
mod result;
mod types;
mod values;

pub use self::core::*;
pub use events::*;
pub use extensions::*;
pub use functions::*;
pub use graphics::*;
pub use input::*;
pub use layers::*;
pub use result::XrResult;
pub use types::XrStructureType;
pub use values::*;

use std::ffi::c_void;

/// A time on the runtime's clock, in nanoseconds.
pub type XrTime = i64;
/// A span of time in nanoseconds.
pub type XrDuration = i64;
/// A path as a number, or [`XR_NULL_PATH`].
pub type XrPath = u64;
/// A system, or [`XR_NULL_SYSTEM_ID`].
pub type XrSystemId = u64;
/// Major, minor and patch version, see [`make_version`].
pub type XrVersion = u64;
/// 0 or 1.
pub type XrBool32 = u32;
/// A set of bits.
pub type XrFlags64 = u64;

/// No path.
pub const XR_NULL_PATH: XrPath = 0;
/// No system.
pub const XR_NULL_SYSTEM_ID: XrSystemId = 0;
/// Yes.
pub const XR_TRUE: XrBool32 = 1;
/// No.
pub const XR_FALSE: XrBool32 = 0;
/// Never give up.
pub const XR_INFINITE_DURATION: XrDuration = i64::MAX;
/// The shortest vibration the device can do.
pub const XR_MIN_HAPTIC_DURATION: XrDuration = -1;
/// Let the runtime pick the frequency.
pub const XR_FREQUENCY_UNSPECIFIED: f32 = 0.0;

/// Longest name of an extension, with its terminator.
pub const XR_MAX_EXTENSION_NAME_SIZE: usize = 128;
/// Longest name of an API layer, with its terminator.
pub const XR_MAX_API_LAYER_NAME_SIZE: usize = 256;
/// Longest description of an API layer, with its terminator.
pub const XR_MAX_API_LAYER_DESCRIPTION_SIZE: usize = 256;
/// Longest name of a system, with its terminator.
pub const XR_MAX_SYSTEM_NAME_SIZE: usize = 256;
/// Longest name of a program, with its terminator.
pub const XR_MAX_APPLICATION_NAME_SIZE: usize = 128;
/// Longest name of an engine, with its terminator.
pub const XR_MAX_ENGINE_NAME_SIZE: usize = 128;
/// Longest name of a runtime, with its terminator.
pub const XR_MAX_RUNTIME_NAME_SIZE: usize = 128;
/// Longest path, with its terminator.
pub const XR_MAX_PATH_LENGTH: usize = 256;
/// Size of the buffer for the name of a structure.
pub const XR_MAX_STRUCTURE_NAME_SIZE: usize = 64;
/// Size of the buffer for the name of a result.
pub const XR_MAX_RESULT_STRING_SIZE: usize = 64;
/// Longest name of an action set, with its terminator.
pub const XR_MAX_ACTION_SET_NAME_SIZE: usize = 64;
/// Longest name of an action set for the user, with its terminator.
pub const XR_MAX_LOCALIZED_ACTION_SET_NAME_SIZE: usize = 128;
/// Longest name of an action, with its terminator.
pub const XR_MAX_ACTION_NAME_SIZE: usize = 64;
/// Longest name of an action for the user, with its terminator.
pub const XR_MAX_LOCALIZED_ACTION_NAME_SIZE: usize = 128;
/// Joints of a hand.
pub const XR_HAND_JOINT_COUNT_EXT: usize = 26;

/// Put a version together.
pub const fn make_version(major: u16, minor: u16, patch: u32) -> XrVersion {
    (major as u64) << 48 | (minor as u64) << 32 | patch as u64
}

/// Major version.
pub const fn version_major(version: XrVersion) -> u16 {
    (version >> 48) as u16
}

/// Minor version.
pub const fn version_minor(version: XrVersion) -> u16 {
    (version >> 32) as u16
}

/// Patch version.
pub const fn version_patch(version: XrVersion) -> u32 {
    version as u32
}

/// A structure that starts with its type and a pointer to more structures.
///
/// # Safety
/// The structure must be `repr(C)` and start with `ty` and `next`, and
/// `TYPE` must be what the specification gives this structure.
pub unsafe trait Structure: Copy {
    /// The value of `ty`.
    const TYPE: XrStructureType;
    /// The structure's name.
    const NAME: &'static str;
}

/// The beginning of every [`Structure`].
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct XrBaseStructure {
    /// What the structure is.
    pub ty: XrStructureType,
    /// The next one, or null.
    pub next: *mut c_void,
}

/// Structures that start with `type` and `next`:
/// `Name = TYPE_CONSTANT, size { member @ offset: type, }`.
macro_rules! structures {
    ($($(#[$doc:meta])* $name:ident = $tag:ident, $size:literal { $($field:ident @ $offset:literal: $type:ty,)* })*) => {$(
        $(#[$doc])*
        #[repr(C)]
        #[derive(Debug, Clone, Copy)]
        pub struct $name {
            /// What the structure is.
            pub ty: $crate::sys::XrStructureType,
            /// More structures that belong to this one, or null.
            pub next: *mut ::std::ffi::c_void,
            $(#[allow(missing_docs)] pub $field: $type,)*
        }

        const _: () = {
            assert!(::std::mem::size_of::<$name>() == $size);
            $(assert!(::std::mem::offset_of!($name, $field) == $offset);)*
        };

        // SAFETY: the structure is `repr(C)` and starts with the two members.
        unsafe impl $crate::sys::Structure for $name {
            const TYPE: $crate::sys::XrStructureType = $crate::sys::XrStructureType::$tag;
            const NAME: &'static str = stringify!($name);
        }

        impl Default for $name {
            fn default() -> Self {
                // SAFETY: numbers, raw pointers, optional function pointers
                // and arrays of these; all of them may be zero.
                let mut empty: Self = unsafe { ::std::mem::zeroed() };
                empty.ty = <Self as $crate::sys::Structure>::TYPE;
                empty
            }
        }
    )*};
}

/// Structures without `type` and `next`: `Name, size { member @ offset: type, }`.
macro_rules! plain_structures {
    ($($(#[$doc:meta])* $name:ident, $size:literal { $($field:ident @ $offset:literal: $type:ty,)* })*) => {$(
        $(#[$doc])*
        #[repr(C)]
        #[derive(Debug, Clone, Copy, PartialEq)]
        pub struct $name {
            $(#[allow(missing_docs)] pub $field: $type,)*
        }

        const _: () = {
            assert!(::std::mem::size_of::<$name>() == $size);
            $(assert!(::std::mem::offset_of!($name, $field) == $offset);)*
        };

        impl Default for $name {
            fn default() -> Self {
                // SAFETY: numbers, raw pointers, optional function pointers
                // and arrays of these; all of them may be zero.
                unsafe { ::std::mem::zeroed() }
            }
        }
    )*};
}

pub(crate) use plain_structures;
pub(crate) use structures;

macro_rules! handles {
    ($($(#[$doc:meta])* $name:ident,)*) => {$(
        $(#[$doc])*
        #[repr(transparent)]
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
        pub struct $name(pub u64);

        impl $name {
            /// No object.
            pub const NULL: Self = Self(0);
        }
    )*};
}

handles! {
    /// An instance: one program's use of the runtime.
    XrInstance,
    /// A session: one time a program draws.
    XrSession,
    /// A space: something that has a pose.
    XrSpace,
    /// A swapchain: a few images to draw into in turn.
    XrSwapchain,
    /// A set of actions.
    XrActionSet,
    /// An action: something the user can do.
    XrAction,
    /// Somebody who wants to hear about errors.
    XrDebugUtilsMessengerEXT,
    /// The joints of one hand.
    XrHandTrackerEXT,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_are_packed_as_the_specification_says() {
        assert_eq!(make_version(1, 0, 34), 0x0001_0000_0000_0022);
        let version = make_version(1, 1, 54);
        assert_eq!((version_major(version), version_minor(version), version_patch(version)), (1, 1, 54));
    }

    #[test]
    fn a_new_structure_knows_its_type() {
        let info = XrInstanceCreateInfo::default();
        assert_eq!(info.ty, XrStructureType::INSTANCE_CREATE_INFO);
        assert!(info.next.is_null() && info.enabled_extension_count == 0);
    }
}
