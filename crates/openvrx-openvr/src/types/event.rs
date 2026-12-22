//! Events, and the state of a controller's buttons.

use super::layouts;

/// Something that happened (`VREvent_t`).
///
/// Programs built with an older SDK have a smaller one and say so; what they
/// have is the beginning of this.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Event {
    /// `EVREventType`.
    pub kind: u32,
    /// The device it is about, or [`super::NO_DEVICE`].
    pub device: u32,
    /// Seconds since it happened.
    pub age: f32,
    /// Unused.
    pub padding: u32,
    /// `VREvent_Data_t`: one of many structures.
    pub data: [u64; 6],
}

/// Two axes of a controller (`VRControllerAxis_t`).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct ControllerAxis {
    /// To the right, or how far a trigger is pulled.
    pub x: f32,
    /// Up.
    pub y: f32,
}

/// Buttons and axes, the old way (`VRControllerState_t`).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct ControllerState {
    /// Another number when anything below changed.
    pub packet: u32,
    /// Unused.
    pub padding: u32,
    /// One bit per `EVRButtonId`.
    pub pressed: u64,
    /// The same for touching.
    pub touched: u64,
    /// The axes.
    pub axes: [ControllerAxis; 5],
}

layouts! { Event = 64, ControllerState = 64 }

const _: () = assert!(std::mem::offset_of!(Event, data) == 16);
const _: () = assert!(std::mem::offset_of!(ControllerState, pressed) == 8 && std::mem::offset_of!(ControllerState, axes) == 24);
