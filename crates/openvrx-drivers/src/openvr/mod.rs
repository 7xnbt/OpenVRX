//! The binary interface between SteamVR and its drivers, as far as OpenVRX
//! takes part in it.
//!
//! Names, numbers and memory layouts are facts of a public interface.  They
//! come from Valve's `openvr_driver.h` (versions 1.16.8, 2.15.6 and 2.18.4)
//! and, for the few parts no header describes, from watching what
//! SteamVR 2.19.7 and its drivers do.  Where the latter is the case, a
//! comment says so.
//!
//! How a C++ interface looks to Rust on 64-bit Windows and Linux:
//!
//! * A pointer to an interface points to an object whose first eight bytes
//!   are the address of a table of functions.
//! * The functions are in the order of their declaration.  None of the
//!   interfaces used here has a virtual destructor.
//! * The object itself is the first argument.  A function that returns a
//!   structure gets the place for it as the second one on Windows.  On Linux
//!   that place comes before the object, or the structure comes back in
//!   registers when it has 16 bytes or less ([`returned`]).
//! * A structure of more than 8 bytes that is passed by value is a pointer
//!   to a copy on Windows, and on Linux the copy itself on the stack.
//! * The header packs a few structures more tightly on Linux.  Of those that
//!   drivers see, that is only [`Event`].
//! * A `bool` is one byte.  Structures use `u8` for it, because a driver may
//!   leave anything in that byte, and a Rust `bool` must be 0 or 1.

pub mod driver_side;
pub mod host_side;
pub mod numbers;
pub mod returned;
pub mod types;

pub use driver_side::{
    DirectModeVtable, DisplayVtable, HmdDriverFactory, Object, Pointer, ServerDeviceVtable, ServerProviderVtable, VirtualDisplayVtable,
};
pub use types::{
    BoneTransform, DirectModeFrameTiming, DistortionCoordinates, DriverPose, Event, EventData, EyeGaze, LayerEye007, LayerEye009, PathRead,
    PathWrite, PresentInfo, PropertyRead, PropertyWrite, Quaternion, Rect2, SwapTextureSet, SwapTextureSetDesc, Throttling,
    TrackedDevicePose,
};

/// Wide text for Windows: UTF-16 with a terminating zero.
#[cfg(windows)]
pub(crate) fn wide(text: &std::ffi::OsStr) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    text.encode_wide().chain(Some(0)).collect()
}
