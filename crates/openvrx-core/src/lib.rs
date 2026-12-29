//! OpenVRX core: shared types, the device model and the runtime lifecycle.
//!
//! Every other crate in the workspace depends on this one and on nothing else.
//! That is a hard architectural rule: subsystems must be able to be compiled,
//! tested and (eventually) loaded independently, the same way SteamVR keeps
//! its driver hosts separate from the compositor.
//!
//! ```text
//! openvrx-core
//! ├── time      monotonic clock, frame pacing
//! ├── math      smoothing, polygon helpers
//! ├── pose      6-DoF poses, prediction, interpolation
//! ├── device    device model and input state
//! ├── properties  numbered device properties, as in OpenVR
//! ├── components  buttons, axes, skeletons and haptics by SteamVR path
//! ├── display   headset panels and how frames reach them
//! ├── hardware  products plugged into the PC
//! ├── events    broadcast event bus
//! ├── registry  single source of truth for devices
//! ├── provider  hardware backend / driver extension trait
//! ├── runtime   lifecycle and housekeeping
//! ├── processes notices that programs start or end
//! ├── crash_report  what the runtime writes down when it crashes
//! └── logging   log + config directory layout
//! ```

pub mod camera;
pub mod components;
pub mod crash_report;
pub mod device;
pub mod display;
pub mod error;
pub mod events;
pub mod hardware;
pub mod logging;
pub mod math;
pub mod pose;
pub mod processes;
pub mod properties;
pub mod provider;
pub mod registry;
pub mod runtime;
pub mod time;

pub use device::{
    BatteryStatus, DeviceClass, DeviceDescriptor, DeviceId, DeviceSnapshot, DisplayMode, Handedness,
    InputState,
};
pub use error::{OpenResult, OpenVrXError};
pub use events::{EventBus, NotificationLevel, RuntimeEvent};
pub use pose::{Pose, TrackingResult};
pub use runtime::{Runtime, RuntimeState};
pub use time::{SystemClock, TimeSource, Timestamp};

/// Version of the core ABI.  Bumped whenever a change breaks compatibility of
/// the IPC protocol or the provider trait object layout.
pub const CORE_ABI_VERSION: u32 = 1;

/// Name of the IPC endpoint the daemon listens on (see `openvrx-ipc`).
pub const IPC_ENDPOINT_NAME: &str = "openvrx-runtime";

/// True when the process was built with debug assertions.
pub fn is_debug_build() -> bool {
    cfg!(debug_assertions)
}