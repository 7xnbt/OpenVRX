//! Runs SteamVR drivers inside OpenVRX.
//!
//! A SteamVR driver is a folder with a manifest, some resources and a
//! library that speaks the binary interface of Valve's `openvr_driver.h`.
//! Every headset, controller and tracker for SteamVR comes with one.  This
//! crate finds the installed ones, decides which of them should run, loads
//! them from where they are, and puts their devices into OpenVRX's registry.
//! To the rest of OpenVRX a driver is a
//! [`DeviceProvider`](openvrx_core::provider::DeviceProvider) like any other.
//!
//! [`DriverHost`] is what a program uses; its documentation has an example.
//!
//! # How a driver runs
//!
//! * [`find_drivers`] reads the manifests: of SteamVR's own drivers, of those
//!   that other programs registered with SteamVR, and of those in a folder of
//!   OpenVRX's own.
//! * [`DriverHost::update`] starts the ones that should run: that of the
//!   connected headset, those of other connected hardware, those that run
//!   with every headset, and what the user turned on.  [`select`] has the
//!   rules.  While SteamVR is running, drivers that use hardware are left
//!   out.
//! * All drivers run on one thread, as in SteamVR.  It loads the library,
//!   calls `Init`, activates new devices, calls `RunFrame` about every
//!   millisecond, and `Cleanup` in the end.  A driver that takes seconds for
//!   one of these holds up the other drivers.
//! * What a driver says about its devices goes into the registry at once, on
//!   whatever thread it says it: properties, poses, buttons and axes, hands,
//!   batteries, and whether a device is there at all.  Vibrations and changed
//!   settings reach the driver as events, and so does the state of VR as a
//!   whole (`VREvent_StatusUpdate`): ready once a headset is there.
//! * A headset's display becomes a
//!   [`HeadsetDisplay`](openvrx_core::display::HeadsetDisplay).  It depends on
//!   the driver whether the compositor draws on the panel itself, or hands
//!   over the images of both eyes or the finished picture.  A driver that
//!   asks for Display Stream Compression on the cable (the PS VR2's does)
//!   gets it from the compositor, as from SteamVR's.
//!   On Linux only the first of these works yet.
//! * SteamVR also loads a headset's driver into its compositor, asking for
//!   `IVRCompositorPluginProvider_001`.  OpenVRX doesn't.  The PS VR2's
//!   driver has no such provider: its `HmdDriverFactory` answers only to
//!   `IServerTrackedDeviceProvider_004`.
//!
//! # What drivers can ask for
//!
//! `IVRServerDriverHost_006` and `_005`, `IVRProperties_001`,
//! `IVRSettings_003` and `_002`, `IVRDriverInput_005`, `_004` and `_003`,
//! `IVRDriverLog_001`, `IVRDriverManager_001`, `IVRResources_001`,
//! `IVRPaths_002` and `_001`, `IVRBlockQueue_005`, `IVRMailbox_002`
//! ([`mailbox`]), and those parts of
//! `IVRServerInternal_XXX` that Valve's `lighthouse` driver needs.  Anything
//! else is refused the way the interface provides for, and listed in
//! [`DriverStatus::refused_interfaces`].
//!
//! Some of what drivers say has no place in OpenVRX yet and is lost:
//! accelerations, the wish for a neck model, how well a hand is tracked and
//! how far it can close around its controller, the pictures of cameras.
//! Drivers can't read the timing of frames or the block queues of others.
//! They are told to go to standby when OpenVRX ends, and not when nobody
//! uses VR for a while.
//!
//! # When something goes wrong
//!
//! A driver that can't start is reported as an event and in
//! [`DriverHost::drivers`], in words that are meant for the user.  One that
//! crashes takes the whole process with it.  Until a driver has run for a few
//! seconds there is a note about it, so that the next start knows.  One that
//! crashed in two starts in a row, or during three of which OpenVRX ended for
//! no known reason, is left out until [`DriverHost::allow_again`] is called or
//! it or OpenVRX is another version.  The library of a driver that was
//! stopped is unloaded unless something still needs it; in that case the
//! driver can't be started again in the same process.  On Linux it is never
//! unloaded, so a driver that ran and was stopped needs a restart of the
//! runtime; one that couldn't start can be tried again.
//!
//! # Files
//!
//! Nothing that belongs to SteamVR is ever written.  The settings that
//! drivers see are put together from SteamVR's files and one of OpenVRX's own;
//! see [`settings`].  What a driver keeps in files of its own goes into a
//! folder of OpenVRX's, which starts as a copy of the one SteamVR has for it.
//!
//! # Trying a driver
//!
//! `cargo run -p openvrx-drivers --example run_driver -- <name> [seconds]`
//! runs one driver in a process of its own and prints what comes of it.

#![cfg(any(windows, target_os = "linux"))]

mod bridge;
mod camera;
mod config_folder;
mod device;
mod display;
mod driver;
mod driver_host;
mod filters;
mod gaps;
mod hands;
pub mod find;
mod interfaces;
mod ipd;
mod library;
pub mod mailbox;
mod marker;
mod openhouse;
pub mod openvr;
mod output;
mod pose;
mod provider;
mod roles;
pub mod select;
pub mod settings;
mod status;
pub mod steam;
mod stick;
mod sync;
mod system;
#[cfg(test)]
mod testing;
mod thread;

// Obsolete: the first attempt, with a binary interface that no real driver
// has.  Nothing in the repository uses these modules any more; they can be
// deleted together with `fake`.  Until then they stay as they were.
#[doc(hidden)]
#[allow(clippy::all)]
pub mod abi;
#[cfg(test)]
#[allow(clippy::all)]
mod fake;
#[doc(hidden)]
#[allow(clippy::all)]
pub mod host;
#[doc(hidden)]
#[allow(clippy::all)]
pub mod manifest;
#[doc(hidden)]
#[allow(clippy::all)]
pub mod registry;

pub use bridge::{BridgeCalibration, BridgeDevice, BridgeRefusal, BridgeSettings, BridgeState, BridgeStatus};
pub use library::without_headset;
pub use driver_host::{DriverError, DriverHost, HostOptions};
pub use marker::this_process_start;
pub use roles::TrackerRole;
pub use find::{find_drivers, DriverManifest, DriverPlaces, DriverSource, InstalledDriver};
pub use select::{steamvr_runs, DriverChoice, Reason, Situation};
pub use settings::{SettingValue, SettingsError};
pub use status::{DriverState, DriverStatus, HostEvent};
