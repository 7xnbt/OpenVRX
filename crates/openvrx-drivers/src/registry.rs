//! Driver registry: discovery, loading and lifecycle of native drivers.
//!
//! The lifecycle mirrors what SteamVR does:
//!
//! 1. discover manifests in the driver directory,
//! 2. for each enabled driver, `dlopen`/`LoadLibrary` the binary,
//! 3. resolve `HmdDriverFactory`,
//! 4. ask for `IServerTrackedDeviceProvider_00N`,
//! 5. call `Init` with our [`crate::host::NativeDriverHost`] context,
//! 6. drive `RunFrame`, poll device poses, publish them to the runtime,
//! 7. on shutdown: `Cleanup`, destroy devices, unload.
//!
//! Loading is opt-in per driver (and globally behind
//! `allow_native_drivers`) because a native driver can only be trusted as much
//! as the vendor who shipped it — the runtime says so in the UI.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use libloading::Library;
use openvrx_core::device::{DeviceDescriptor, DeviceId};
use openvrx_core::error::{OpenResult, OpenVrXError};
use openvrx_core::pose::{Pose, TrackingResult};
use openvrx_core::time::Timestamp;

use crate::abi::{
    HmdDriverFactory, IServerTrackedDeviceProvider,
    VR_INIT_ERROR_NONE,
};
use crate::host::{activate_device, NativeDriverHost, RegisteredDevice};
use crate::manifest::DriverManifest;

/// A loaded native driver.
pub struct NativeDriver {
    /// The manifest that described it.
    pub manifest: DriverManifest,
    /// Directory the driver was loaded from.
    pub directory: PathBuf,
    /// The loaded library.  Never read: holding it is the point — dropping it
    /// would unload the driver's code while the provider object still points
    /// into it.
    #[allow(dead_code)]
    library: Library,
    /// The provider object the factory returned.
    provider: IServerTrackedDeviceProvider,
    /// Rust-side host serving the driver's requests.
    host: &'static NativeDriverHost,
    /// Context object handed to the provider (kept alive here).
    context: Box<crate::host::ContextObject>,
    /// Devices registered by the driver, with runtime ids.
    devices: Vec<(RegisteredDevice, DeviceId)>,
    /// True while the provider is initialized and running frames.
    running: bool,
    /// Last error the driver reported, for the UI.
    last_error: Option<String>,
}

/// Provider metadata for a native driver.
pub struct NativeDriverInfo {
    /// Serial of a registered device.
    pub serial: String,
    /// Class code from the driver.
    pub device_class: i32,
}

impl NativeDriverInfo {
    /// Class name for logs/UI.
    pub fn class_name(&self) -> &'static str {
        match NativeDriverHost::map_class(self.device_class) {
            openvrx_core::device::DeviceClass::HeadMountedDisplay => "HMD",
            openvrx_core::device::DeviceClass::Controller => "controller",
            openvrx_core::device::DeviceClass::GenericTracker => "tracker",
            openvrx_core::device::DeviceClass::TrackingReference => "base station",
            _ => "device",
        }
    }
}

impl std::fmt::Debug for NativeDriver {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NativeDriver")
            .field("name", &self.manifest.name)
            .field("binary", &self.manifest.binary)
            .field("running", &self.running)
            .field("devices", &self.devices.len())
            .finish()
    }
}

impl NativeDriver {
    /// Load a native driver from a directory containing its manifest.
    pub fn load(directory: &Path) -> OpenResult<Self> {
        let manifest = DriverManifest::load(&directory.join("driver.vrdrivermanifest"))
            .map_err(|err| OpenVrXError::DriverLoad {
                driver: directory.display().to_string(),
                message: err.to_string(),
            })?;
        let library_path = manifest.library_path(directory);
        let library = unsafe {
            Library::new(&library_path).map_err(|err| OpenVrXError::DriverLoad {
                driver: library_path.display().to_string(),
                message: err.to_string(),
            })?
        };
        let factory: libloading::Symbol<HmdDriverFactory> = unsafe {
            library.get(manifest.factory_name().as_bytes()).map_err(|err| {
                OpenVrXError::DriverLoad {
                    driver: library_path.display().to_string(),
                    message: format!("missing {}: {err}", manifest.factory_name()),
                }
            })?
        };
        let mut error: i32 = 0;
        let interface = std::ffi::CString::new("IServerTrackedDeviceProvider_004").unwrap();
        let raw = unsafe { factory(interface.as_ptr(), &mut error) };
        if raw.is_null() || error != VR_INIT_ERROR_NONE {
            return Err(OpenVrXError::DriverLoad {
                driver: manifest.binary.clone(),
                message: format!(
                    "factory refused to provide a server provider (code {error}); the driver \
                         probably does not target this runtime"
                ),
            });
        }
        // SAFETY: the factory returned an object whose vtable we constructed
        // by walking the known layout; the ABI tests cover the shape.
        let provider = unsafe {
            let vtable = &*(raw as *const crate::abi::IServerTrackedDeviceProviderVTable);
            IServerTrackedDeviceProvider::from_raw(raw, vtable)
        };
        let host: &'static NativeDriverHost = Box::leak(Box::new(NativeDriverHost::new()));
        let context = Box::new(host.context_object());
        Ok(Self {
            manifest,
            directory: directory.to_path_buf(),
            library,
            provider,
            host,
            context,
            devices: Vec::new(),
            running: false,
            last_error: None,
        })
    }

    /// Call `Init` on the provider.
    pub fn init(&mut self) -> OpenResult<()> {
        let code = self.provider.init(self.context.as_mut());
        if code != VR_INIT_ERROR_NONE {
            return Err(OpenVrXError::DriverLoad {
                driver: self.manifest.binary.clone(),
                message: format!("Init() failed with code {code}"),
            });
        }
        self.running = true;
        Ok(())
    }

    /// Interfaces this driver asked for and the runtime refused.
    pub fn refused_interfaces(&self) -> Vec<String> {
        self.host.refused_interfaces()
    }

    /// Devices the driver registered, with their runtime ids implied by
    /// registration with the caller's registry.
    pub fn registered_devices(&self) -> Vec<RegisteredDevice> {
        self.host.devices()
    }

    /// Register the driver's devices into the runtime's registry, returning
    /// the serial -> device id mapping.
    pub fn register_devices(
        &mut self,
        registry: &openvrx_core::registry::DeviceRegistry,
        at: Timestamp,
    ) -> Vec<(RegisteredDevice, DeviceId)> {
        let mut out = Vec::new();
        for device in self.host.devices() {
            let descriptor = DeviceDescriptor {
                id: DeviceId::INVALID,
                class: NativeDriverHost::map_class(device.device_class),
                serial: device.serial.clone(),
                model: format!("{} (native driver)", self.manifest.binary),
                manufacturer: self
                    .manifest
                    .name
                    .clone()
                    .unwrap_or_else(|| "Native driver".into()),
                tracking_system: "native-driver".into(),
                provider: self.manifest.binary.clone(),
                firmware: String::new(),
                interfaces: vec!["tracked".into()],
                autospawn: true,
                handedness: None,
                // The driver's own icon set (`{name}` in its resources).  The
                // render model would come from `Prop_RenderModelName_String`,
                // which needs the property tables this host does not
                // implement yet, so front-ends show a generic model.
                appearance: openvrx_core::device::DeviceAppearance::new(
                    None,
                    self.manifest.name.as_deref(),
                    None,
                ),
            };
            let entry = match registry.register(descriptor, at) {
                Ok(entry) => entry,
                Err(err) => {
                    tracing::error!(
                        serial = device.serial,
                        error = %err,
                        "native driver device could not be registered"
                    );
                    continue;
                }
            };
            out.push((device, entry.id()));
        }
        self.devices = out.clone();
        out
    }

    /// Drive one frame of the driver and publish device poses.
    pub fn run_frame(&mut self, registry: &openvrx_core::registry::DeviceRegistry, now: Timestamp) {
        if !self.running {
            return;
        }
        self.provider.run_frame();
        for (device, id) in &self.devices {
            let registered = device.clone();
            match activate_device(&registered, id.0) {
                Ok(mut driver_device) => {
                    let driver_pose = driver_device.get_pose();
                    let mut pose = Pose::default();
                    if driver_pose.device_is_connected {
                        pose.result = if driver_pose.pose_is_valid {
                            TrackingResult::Valid
                        } else {
                            TrackingResult::Lost
                        };
                    } else {
                        pose.result = TrackingResult::OutOfRange;
                    }
                    pose.position = [
                        driver_pose.world_from_driver_pose[0][3] as f32,
                        driver_pose.world_from_driver_pose[1][3] as f32,
                        driver_pose.world_from_driver_pose[2][3] as f32,
                    ]
                    .into();
                    if let Some(entry) = registry.get(*id) {
                        entry.publish_pose(pose, now, registry.events());
                    }
                }
                Err(err) => {
                    self.last_error = Some(err.to_string());
                    tracing::debug!(
                        serial = registered.serial,
                        error = %err,
                        "native driver device activation failed"
                    );
                }
            }
        }
    }

    /// Interface versions the driver's provider advertises.
    pub fn interface_versions(&self) -> Vec<String> {
        self.provider.interface_versions()
    }

    /// Last error recorded, if any.
    pub fn last_error(&self) -> Option<&str> {
        self.last_error.as_deref()
    }

    /// Shut the driver down: `Cleanup`, drop devices, unload.
    pub fn shutdown(&mut self) {
        if self.running {
            self.provider.cleanup();
            self.running = false;
        }
        self.devices.clear();
        self.host.clear();
        // The library is dropped here, unloading the binary.
    }
}

/// Which drivers should load, in order.
#[derive(Debug, Clone)]
pub struct DriverSelection {
    /// Directories to scan for drivers.
    pub directories: Vec<PathBuf>,
    /// Serials/binary names explicitly enabled by the user.
    pub enabled: Vec<String>,
    /// Binaries explicitly disabled.
    pub disabled: Vec<String>,
}

impl Default for DriverSelection {
    fn default() -> Self {
        Self {
            directories: vec![openvrx_core::logging::driver_dir(), openvrx_core::logging::client_driver_dir()],
            enabled: Vec::new(),
            disabled: Vec::new(),
        }
    }
}

impl DriverSelection {
    /// Which manifests should load?
    pub fn should_load(&self, manifest: &DriverManifest) -> bool {
        if self.disabled.iter().any(|d| d == &manifest.binary) {
            return false;
        }
        manifest.enable
            || self
                .enabled
                .iter()
                .any(|e| *e == manifest.binary || manifest.name.as_deref() == Some(e.as_str()))
    }
}

/// Registry of loaded native drivers.
#[derive(Debug, Default)]
pub struct DriverRegistry {
    drivers: Vec<Arc<std::sync::Mutex<NativeDriver>>>,
}

impl DriverRegistry {
    /// Create an empty registry.
    pub fn new() -> Self {
        Self::default()
    }

    /// Discover and load every selected driver.
    ///
    /// Failures are logged and skipped: one broken driver must not stop the
    /// runtime from starting.
    pub fn load_all(&mut self, selection: &DriverSelection) -> Vec<OpenVrXError> {
        let mut errors = Vec::new();
        let mut manifests = Vec::new();
        for directory in &selection.directories {
            manifests.extend(crate::manifest::scan_driver_directories(directory));
        }
        for (manifest, directory) in manifests {
            if !selection.should_load(&manifest) {
                tracing::debug!(binary = manifest.binary, "driver not selected for loading");
                continue;
            }
            match NativeDriver::load(&directory) {
                Ok(mut driver) => {
                    if let Err(err) = driver.init() {
                        errors.push(err);
                        continue;
                    }
                    let refused = driver.refused_interfaces();
                    if !refused.is_empty() {
                        tracing::warn!(
                            driver = manifest.binary,
                            refused = ?refused,
                            "the native driver requested interfaces this runtime does not implement"
                        );
                    }
                    tracing::info!(
                        driver = manifest.binary,
                        versions = ?driver.interface_versions(),
                        "native driver loaded"
                    );
                    self.drivers.push(Arc::new(std::sync::Mutex::new(driver)));
                }
                Err(err) => {
                    tracing::warn!(
                        directory = %directory.display(),
                        error = %err,
                        "native driver failed to load"
                    );
                    errors.push(err);
                }
            }
        }
        errors
    }

    /// All loaded drivers.
    pub fn drivers(&self) -> Vec<Arc<std::sync::Mutex<NativeDriver>>> {
        self.drivers.clone()
    }

    /// Number of loaded drivers.
    pub fn len(&self) -> usize {
        self.drivers.len()
    }

    /// True when no drivers are loaded.
    pub fn is_empty(&self) -> bool {
        self.drivers.is_empty()
    }

    /// Shut every driver down.
    pub fn shutdown(&mut self) {
        for driver in &self.drivers {
            if let Ok(mut driver) = driver.lock() {
                driver.shutdown();
            }
        }
        self.drivers.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selection_respects_enable_lists() {
        let manifest = DriverManifest {
            version: 1,
            os: if cfg!(windows) { "windows".into() } else { "linux".into() },
            binary: "mydriver.dll".into(),
            factory: None,
            name: Some("My Driver".into()),
            devices: vec![],
            enable: false,
        };
        let mut selection = DriverSelection::default();
        assert!(!selection.should_load(&manifest));
        selection.enabled.push("My Driver".into());
        assert!(selection.should_load(&manifest));
        selection.disabled.push("mydriver.dll".into());
        assert!(!selection.should_load(&manifest));
    }

    #[test]
    fn loading_a_missing_directory_reports_no_errors() {
        let mut registry = DriverRegistry::new();
        let selection = DriverSelection {
            directories: vec![std::path::PathBuf::from("does-not-exist")],
            enabled: Vec::new(),
            disabled: Vec::new(),
        };
        let errors = registry.load_all(&selection);
        assert!(errors.is_empty());
        assert!(registry.is_empty());
    }
}