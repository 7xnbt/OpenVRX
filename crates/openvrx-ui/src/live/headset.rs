//! Why a headset that is plugged in can't be used, and what to do about it.

use openvrx_brand::theme::Tone;
use openvrx_config::RuntimeConfig;
use openvrx_core::device::DeviceClass;
use openvrx_core::hardware::{DriverMatch, HardwareItem, PanelState};

use crate::model::Model;

/// What the user can do about it from here.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Fix {
    /// Allow SteamVR's drivers.
    AllowDrivers,
    /// Turn this driver on.
    TurnOn(String),
}

/// What keeps a headset from being used.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Trouble {
    /// The [`HardwareItem::key`].
    pub key: String,
    /// The headset.
    pub name: String,
    pub tone: Tone,
    /// What is wrong, and what to do.
    pub text: String,
    pub fix: Option<Fix>,
}

/// What is wrong with the headsets that are plugged in; nothing while they
/// are ready or the runtime doesn't look for them.
pub fn headset_troubles(model: &Model, config: Option<&RuntimeConfig>) -> Vec<Trouble> {
    let Some(Ok(report)) = &model.live.hardware else { return Vec::new() };
    report
        .headsets()
        .filter_map(|item| {
            let (tone, text, fix) = trouble(item, model, config)?;
            Some(Trouble { key: item.key.clone(), name: item.name.clone(), tone, text, fix })
        })
        .collect()
}

fn trouble(item: &HardwareItem, model: &Model, config: Option<&RuntimeConfig>) -> Option<(Tone, String, Option<Fix>)> {
    let say = |tone, text: String| Some((tone, text, None));
    if model.simulated() {
        let text = "It isn't used, because the runtime was started with simulated hardware for testing. \
            Started from OpenVRX, it uses what is plugged in.";
        return say(Tone::Info, text.to_owned());
    }
    let driver = match &item.driver {
        DriverMatch::Missing { name, get } => return say(Tone::Warn, format!("Its driver, {name}, isn't installed. {get}")),
        DriverMatch::Unknown => return say(Tone::Warn, "OpenVRX knows no driver for this headset.".to_owned()),
        DriverMatch::Installed { name, .. } => name,
    };
    if let Some(config) = config {
        if !config.drivers.allow_native_drivers {
            let text = format!("It needs SteamVR's driver {driver}, and SteamVR's drivers are turned off.");
            return Some((Tone::Warn, text, Some(Fix::AllowDrivers)));
        }
        if config.drivers.disabled.contains(driver) {
            return Some((Tone::Warn, format!("Its driver, {driver}, is turned off."), Some(Fix::TurnOn(driver.clone()))));
        }
    }
    let info = model.info.as_ref();
    let summary = info.and_then(|info| info.native_drivers.iter().find(|d| d.name == *driver));
    if let Some(error) = summary.and_then(|d| d.error.as_deref()) {
        return say(Tone::Bad, format!("Its driver, {driver}, doesn't work: {error}"));
    }
    if summary.is_some_and(|d| !d.selected) {
        // The runtime knows better why than can be seen from here.
        let why = info.and_then(|info| info.problems.first()).cloned();
        return say(Tone::Warn, why.unwrap_or_else(|| format!("Its driver, {driver}, isn't running. Settings → Drivers can turn it on.")));
    }
    let tracked = model.devices.iter().any(|d| d.descriptor.class == DeviceClass::HeadMountedDisplay && d.connected);
    if item.panel == PanelState::Missing {
        return say(Tone::Warn, "Its display isn't connected. Check the video cable, the headset's power, and that it is switched on.".to_owned());
    }
    if !tracked {
        return say(Tone::Neutral, format!("Its driver, {driver}, is starting."));
    }
    let problem = model.live.compositor.as_ref().filter(|c| !c.presenting).and_then(|c| c.problem.clone())?;
    say(Tone::Warn, problem)
}

/// How a headset's panel is connected, in words.
pub fn panel_text(panel: &PanelState) -> Option<String> {
    Some(match panel {
        PanelState::NotNeeded => return None,
        PanelState::Missing => "Not connected".to_owned(),
        PanelState::Desktop { monitor, refresh_hz, .. } => {
            format!("Windows uses it as the monitor {} at {refresh_hz:.0} Hz", monitor.trim_start_matches(r"\\.\"))
        }
        PanelState::Reserved { .. } => "Windows keeps it for VR".to_owned(),
        PanelState::DirectMode { vendor } => format!("{vendor}'s graphics driver keeps it for VR (direct mode)"),
    })
}

#[cfg(test)]
mod tests {
    use openvrx_core::hardware::{HardwareKind, HardwareReport};
    use openvrx_ipc::status::CompositorStatus;
    use openvrx_ipc::{NativeDriverSummary, RuntimeInfo};

    use super::*;
    use crate::model::test_device;

    fn headset(driver: DriverMatch, panel: PanelState) -> Model {
        let item = HardwareItem {
            key: "htc_vive/1".into(),
            name: "HTC Vive".into(),
            vendor: "HTC".into(),
            kind: HardwareKind::Headset,
            serial: None,
            usb: Vec::new(),
            panel,
            display: None,
            driver,
        };
        let mut model = Model::default();
        model.info = Some(RuntimeInfo::default());
        model.live.hardware = Some(Ok(HardwareReport { items: vec![item], generation: 1 }));
        model
    }

    fn lighthouse() -> DriverMatch {
        DriverMatch::Installed { name: "lighthouse".into(), path: String::new() }
    }

    fn only(model: &Model, config: &RuntimeConfig) -> Trouble {
        let mut troubles = headset_troubles(model, Some(config));
        assert_eq!(troubles.len(), 1, "{troubles:?}");
        troubles.remove(0)
    }

    #[test]
    fn a_headset_without_a_driver_says_what_to_install() {
        let driver = DriverMatch::Missing { name: "oasis".into(), get: "Install Oasis Driver from Steam.".into() };
        let trouble = only(&headset(driver, PanelState::Missing), &RuntimeConfig::default());
        assert_eq!(trouble.text, "Its driver, oasis, isn't installed. Install Oasis Driver from Steam.");
        assert_eq!(trouble.tone, Tone::Warn);
    }

    #[test]
    fn what_the_user_turned_off_can_be_turned_on_again() {
        let model = headset(lighthouse(), PanelState::Reserved { target: 1 });
        let mut config = RuntimeConfig::default();
        config.drivers.disabled.push("lighthouse".into());
        assert_eq!(only(&model, &config).fix, Some(Fix::TurnOn("lighthouse".into())));
        config.drivers.allow_native_drivers = false;
        assert_eq!(only(&model, &config).fix, Some(Fix::AllowDrivers));
    }

    #[test]
    fn the_first_thing_that_is_wrong_is_told() {
        let config = RuntimeConfig::default();
        let mut model = headset(lighthouse(), PanelState::Missing);
        let mut summary = NativeDriverSummary {
            name: "lighthouse".into(),
            binary: String::new(),
            directory: String::new(),
            loaded: false,
            selected: false,
            interfaces: Vec::new(),
            refused: Vec::new(),
            error: None,
        };
        let info = |summary: &NativeDriverSummary| RuntimeInfo {
            native_drivers: vec![summary.clone()],
            problems: vec!["SteamVR is running and uses the headset.".into()],
            ..RuntimeInfo::default()
        };
        model.info = Some(info(&summary));
        assert_eq!(only(&model, &config).text, "SteamVR is running and uses the headset.");
        summary.selected = true;
        summary.error = Some("it ended while it was starting".into());
        model.info = Some(info(&summary));
        assert!(only(&model, &config).text.ends_with("it ended while it was starting"));
        summary.error = None;
        model.info = Some(info(&summary));
        assert!(only(&model, &config).text.contains("video cable"));
    }

    #[test]
    fn a_headset_that_shows_a_picture_is_no_trouble() {
        let config = RuntimeConfig::default();
        let mut model = headset(lighthouse(), PanelState::Reserved { target: 1 });
        assert_eq!(only(&model, &config).tone, Tone::Neutral, "its driver is still starting");
        model.devices.push(test_device(0, DeviceClass::HeadMountedDisplay));
        assert!(headset_troubles(&model, Some(&config)).is_empty());
        model.live.compositor = Some(CompositorStatus { problem: Some("The display can't be opened.".into()), ..CompositorStatus::default() });
        assert_eq!(only(&model, &config).text, "The display can't be opened.");
        model.live.compositor = Some(CompositorStatus { presenting: true, ..CompositorStatus::default() });
        assert!(headset_troubles(&model, Some(&config)).is_empty());
    }
}
