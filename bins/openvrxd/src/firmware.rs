//! Which devices need a firmware update, for the PC app's "Update device"
//! window.  The plans come from SteamVR's firmware manifests
//! (`openvrx_assets::firmware`); the PC app runs them, with the runtime
//! stopped, as SteamVR pauses itself for an update.

use openvrx_assets::firmware::{self, DeviceFirmware, Manifests, Part};
use openvrx_core::device::DeviceClass;
use openvrx_core::properties::{id, PropertyStore};
use openvrx_ipc::tools::{FirmwareDevice, FirmwareStatus, FirmwareStep};

use crate::daemon::Daemon;

/// `Prop_ManualUpdate_Bool`
const MANUAL_UPDATE: u32 = 1015;
/// `Prop_ManualUpdateURL_String`
const MANUAL_UPDATE_URL: u32 = 1016;
/// `Prop_Firmware_ProgrammingTarget_String`
const PROGRAMMING_TARGET: u32 = 1028;

/// What a device says about its firmware.
fn device_firmware(serial: &str, properties: &PropertyStore) -> DeviceFirmware {
    DeviceFirmware {
        serial: serial.to_owned(),
        programming_target: properties.string(PROGRAMMING_TARGET).map(str::to_owned),
        hardware_revision: properties.uint64(id::HARDWARE_REVISION_U64),
        versions: Part::ALL.iter().filter_map(|part| properties.uint64(part.property()).map(|version| (*part, version))).collect(),
    }
}

/// Every device of a driver that has firmware, and what it needs.  Reads
/// SteamVR's manifests: call from a blocking thread.
pub fn status(daemon: &Daemon) -> FirmwareStatus {
    let Some(root) = firmware::root() else {
        return FirmwareStatus {
            problem: Some("SteamVR's firmware updater wasn't found: it comes with SteamVR, which has to be installed".into()),
            ..FirmwareStatus::default()
        };
    };
    let manifests = Manifests::read(&root);
    for problem in &manifests.problems {
        tracing::warn!(problem, "a firmware manifest of SteamVR can't be read");
    }
    let mut devices = Vec::new();
    for entry in daemon.runtime.registry().all() {
        let descriptor = entry.descriptor();
        // SteamVR updates base stations some other way.
        if descriptor.class == DeviceClass::TrackingReference || !entry.connected() {
            continue;
        }
        let (device, driver_says, manual, manual_url) = entry.with_properties(|properties| {
            (
                device_firmware(&descriptor.serial, properties),
                properties.bool(id::FIRMWARE_UPDATE_AVAILABLE).unwrap_or(false),
                properties.bool(MANUAL_UPDATE).unwrap_or(false),
                properties.string(MANUAL_UPDATE_URL).map(str::to_owned).filter(|url| !url.is_empty()),
            )
        });
        if device.hardware_revision.is_none() && device.versions.is_empty() && !driver_says {
            continue;
        }
        devices.push(describe(entry.id().0, &descriptor.model, &manifests, &device, driver_says, manual, manual_url));
    }
    FirmwareStatus { steamvr: Some(root.display().to_string()), problem: None, devices }
}

/// One device as the window lists it.
fn describe(
    id: u32,
    model: &str,
    manifests: &Manifests,
    device: &DeviceFirmware,
    driver_says: bool,
    manual: bool,
    manual_url: Option<String>,
) -> FirmwareDevice {
    let plan = manifests.plan(device);
    let missing = Manifests::missing(&plan).iter().map(|file| file.display().to_string()).collect();
    let mut listed = FirmwareDevice {
        device: id,
        name: if model.is_empty() { plan.name.clone().unwrap_or_default() } else { model.to_owned() },
        serial: device.serial.clone(),
        driver_says_update: driver_says,
        steps: plan
            .steps
            .iter()
            .map(|step| FirmwareStep {
                part: step.part.label().to_owned(),
                existing: step.existing,
                required: step.required,
                program: step.program.display().to_string(),
                arguments: step.arguments.clone(),
            })
            .collect(),
        problem: plan.problem.clone(),
        manual_url: plan.manual_url.clone().or(manual_url),
        missing,
    };
    if manual && driver_says && listed.steps.is_empty() && listed.problem.is_none() {
        listed.problem = Some("its driver says it is updated by hand".into());
    }
    listed
}

#[cfg(test)]
mod tests {
    use super::*;
    use openvrx_core::properties::PropertyValue;
    use std::path::Path;

    const MANIFEST: &str = r#"{ "0x84020006": { "Name": "Tracker", "VRCArgs": "--target=application", "VRCBin": "tools/lighthouse/firmware/app.fw", "VRCVersion": "20" } }"#;

    #[test]
    fn a_devices_properties_become_its_plan() {
        let mut properties = PropertyStore::new();
        properties.set(id::HARDWARE_REVISION_U64, PropertyValue::uint64(0x8402_0006));
        properties.set(Part::Vrc.property(), PropertyValue::uint64(10));
        properties.set(PROGRAMMING_TARGET, PropertyValue::string("LHR-TARGET"));
        let device = device_firmware("LHR-1", &properties);
        assert_eq!(device.versions, vec![(Part::Vrc, 10)]);
        let manifests = Manifests::from_texts(Path::new("C:/nowhere"), &[("lighthouse", MANIFEST)]);
        let listed = describe(4, "", &manifests, &device, true, false, None);
        assert_eq!(listed.name, "Tracker");
        assert_eq!(listed.steps.len(), 1);
        assert_eq!(listed.steps[0].arguments[..3], ["-s".to_owned(), "LHR-TARGET".to_owned(), "--target=application".to_owned()]);
        assert_eq!(listed.missing.len(), 2, "updater and file aren't in C:/nowhere");
        assert!(!listed.can_update());
    }

    #[test]
    fn a_device_updated_by_hand_says_so() {
        let manifests = Manifests::from_texts(Path::new("C:/nowhere"), &[("lighthouse", MANIFEST)]);
        let device = DeviceFirmware { serial: "X".into(), hardware_revision: Some(0x8402_0006), versions: vec![(Part::Vrc, 20)], ..Default::default() };
        let listed = describe(1, "Thing", &manifests, &device, true, true, Some("https://example.invalid".into()));
        assert!(listed.steps.is_empty());
        assert_eq!(listed.manual_url.as_deref(), Some("https://example.invalid"));
        assert!(listed.problem.is_some());
    }
}
