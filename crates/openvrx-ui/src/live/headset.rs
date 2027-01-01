//! Why a headset that is plugged in can't be used, and what to do about it.

use openvrx_brand::theme::Tone;
use openvrx_config::RuntimeConfig;
use openvrx_core::device::DeviceClass;
use openvrx_core::hardware::{DriverMatch, HardwareItem, PanelState};
use openvrx_core::DeviceSnapshot;
use openvrx_ipc::status::CompositorStatus;

use crate::model::{display_name, Model};

/// What the user can do about it from here.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Fix {
    /// Allow SteamVR's drivers.
    AllowDrivers,
    /// Turn this driver on.
    TurnOn(String),
    /// Start this driver again, which was left out after its last starts.
    TryAgain(String),
}

/// What keeps a headset from being used.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Trouble {
    /// The [`HardwareItem::key`]; empty for a headset that only its driver
    /// knows.
    pub key: String,
    /// The headset.
    pub name: String,
    /// It is the one in use, and gets no picture.
    pub in_use: bool,
    pub tone: Tone,
    /// What is wrong, and what to do.
    pub text: String,
    pub fix: Option<Fix>,
}

/// What is wrong with the headsets that are plugged in, and with the one in
/// use; nothing while they are ready.  That a driver is turned off is left out
/// when the user doesn't want to be told
/// ([`tell_when_off`](openvrx_config::DriverConfig::tell_when_off)).
pub fn headset_troubles(model: &Model, config: Option<&RuntimeConfig>) -> Vec<Trouble> {
    let report = model.live.hardware.as_ref().and_then(|report| report.as_ref().ok());
    let used = in_use(model).filter(|_| !model.live.presenting());
    let plugged_in = report
        .iter()
        .flat_map(|report| report.headsets())
        .filter(|item| !(is_unused(item, model, config) && config.is_some_and(|c| !c.drivers.tell_when_off)))
        .filter_map(|item| {
            let (tone, text, fix) = trouble(item, model, config)?;
            let in_use = matches!(&item.driver, DriverMatch::Installed { name, .. } if used.is_some_and(|used| used.descriptor.provider == *name));
            Some(Trouble { key: item.key.clone(), name: item.name.clone(), in_use, tone, text, fix })
        });
    let mut troubles: Vec<Trouble> = plugged_in.collect();
    // The headset in use may be one that isn't recognized by its plugs, or
    // that has none here.
    if !troubles.iter().any(|trouble| trouble.in_use) {
        troubles.extend(used.zip(no_picture(model)).map(|(headset, text)| Trouble {
            key: String::new(),
            name: display_name(headset),
            in_use: true,
            tone: Tone::Warn,
            text,
            fix: None,
        }));
    }
    troubles
}

/// The headset the runtime uses.
fn in_use(model: &Model) -> Option<&DeviceSnapshot> {
    model.devices.iter().find(|d| d.descriptor.class == DeviceClass::HeadMountedDisplay && d.connected)
}

/// Why it gets no picture.  What draws is asked less often than where the
/// devices are, so for a moment it still says that there is no headset.
fn no_picture(model: &Model) -> Option<String> {
    let has_no_headset_yet = |c: &CompositorStatus| !c.adapter.is_empty() && c.render_size == [0, 0];
    model.live.compositor.as_ref().filter(|c| !c.presenting && !has_no_headset_yet(c)).and_then(|c| c.problem.clone())
}

/// How the runtime begins its reason for a driver that it doesn't run.
const NOT_RUNNING: &str = "it isn't running";

/// Whether nothing is wrong with a headset but that its driver is there and
/// isn't run: the user turned it off, or the runtime runs another headset's.
pub fn is_unused(item: &HardwareItem, model: &Model, config: Option<&RuntimeConfig>) -> bool {
    let DriverMatch::Installed { name, .. } = &item.driver else { return false };
    if model.simulated() {
        return false;
    }
    if config.is_some_and(|c| !c.drivers.allow_native_drivers || c.drivers.disabled.contains(name)) {
        return true;
    }
    let Some(info) = &model.info else { return false };
    let is_well = |error: Option<&str>| error.is_none_or(|text| text.starts_with(NOT_RUNNING));
    info.native_drivers.iter().any(|d| d.name == *name && !d.selected && d.unused && is_well(d.error.as_deref()))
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
    if let Some(blocked) = &item.blocked {
        return say(Tone::Bad, blocked.clone());
    }
    let info = model.info.as_ref();
    if let Some(left_out) = info.and_then(|info| info.left_out.iter().find(|left_out| left_out.name == *driver)) {
        return Some((Tone::Warn, left_out.text.clone(), Some(Fix::TryAgain(driver.clone()))));
    }
    let summary = info.and_then(|info| info.native_drivers.iter().find(|d| d.name == *driver));
    if let Some(error) = summary.and_then(|d| d.error.as_deref()).filter(|text| !text.starts_with(NOT_RUNNING)) {
        return say(Tone::Bad, format!("Its driver, {driver}, doesn't work: {error}"));
    }
    if let Some(summary) = summary.filter(|d| !d.selected) {
        // The runtime knows better why than can be seen from here.
        let why = summary.error.as_deref().and_then(|text| text.strip_prefix(NOT_RUNNING)?.strip_prefix(": ")).filter(|_| !summary.unused);
        let text = match why {
            Some(why) => format!("Its driver, {driver}, isn't running: {why}."),
            None => format!("Its driver, {driver}, isn't running. Settings → Drivers can turn it on."),
        };
        return say(Tone::Warn, text);
    }
    if item.panel == PanelState::Missing {
        return say(Tone::Warn, "Its display isn't connected. Check the video cable, the headset's power, and that it is switched on.".to_owned());
    }
    if in_use(model).is_none() {
        return say(Tone::Neutral, format!("Its driver, {driver}, is starting."));
    }
    say(Tone::Warn, no_picture(model)?)
}

/// How a headset's panel is connected, in words.
pub fn panel_text(panel: &PanelState) -> Option<String> {
    Some(match panel {
        PanelState::NotNeeded => return None,
        PanelState::Missing => "Not connected".to_owned(),
        PanelState::Desktop { monitor, refresh_hz, .. } => {
            format!("{} uses it as the monitor {} at {refresh_hz:.0} Hz", if cfg!(windows) { "Windows" } else { "The desktop" }, monitor.trim_start_matches(r"\\.\"))
        }
        PanelState::Reserved { .. } => (if cfg!(windows) { "Windows keeps it for VR" } else { "Kept off the desktop, for VR" }).to_owned(),
        PanelState::DirectMode { vendor } => format!("{vendor}'s graphics driver keeps it for VR (direct mode)"),
    })
}

#[cfg(test)]
mod tests {
    use openvrx_core::hardware::{HardwareKind, HardwareReport};
    use openvrx_ipc::{LeftOutDriver, NativeDriverSummary, RuntimeInfo};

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
            blocked: None,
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
    fn a_headset_that_linux_keeps_from_the_user_says_so() {
        let mut model = headset(lighthouse(), PanelState::Reserved { target: 1 });
        let Some(Ok(report)) = &mut model.live.hardware else { unreachable!() };
        report.items[0].blocked = Some("Linux doesn't let you use it.".into());
        let trouble = only(&model, &RuntimeConfig::default());
        assert_eq!((trouble.text.as_str(), trouble.tone), ("Linux doesn't let you use it.", Tone::Bad));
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
    fn a_driver_that_was_left_out_can_be_tried_again() {
        let mut model = headset(lighthouse(), PanelState::Reserved { target: 1 });
        let text = "lighthouse crashed twice while starting.";
        let other = LeftOutDriver { name: "other".into(), text: "other crashed twice while starting.".into() };
        let summary = NativeDriverSummary { name: "lighthouse".into(), error: Some("it isn't running: why".into()), ..Default::default() };
        let info = |left_out| RuntimeInfo { left_out, native_drivers: vec![summary.clone()], ..RuntimeInfo::default() };
        model.info = Some(info(vec![other.clone(), LeftOutDriver { name: "lighthouse".into(), text: text.into() }]));
        let trouble = only(&model, &RuntimeConfig::default());
        assert_eq!((trouble.text.as_str(), trouble.fix), (text, Some(Fix::TryAgain("lighthouse".into()))));
        model.info = Some(info(vec![other]));
        assert_eq!(only(&model, &RuntimeConfig::default()).fix, None, "that is another one's");
    }

    #[test]
    fn the_first_thing_that_is_wrong_is_told() {
        let config = RuntimeConfig::default();
        let mut model = headset(lighthouse(), PanelState::Missing);
        let mut summary = NativeDriverSummary {
            name: "lighthouse".into(),
            error: Some("it isn't running: SteamVR is running and uses the same hardware; close SteamVR first".into()),
            ..NativeDriverSummary::default()
        };
        let info = |summary: &NativeDriverSummary| RuntimeInfo {
            native_drivers: vec![summary.clone()],
            problems: vec!["The sound devices can't be switched.".into()],
            ..RuntimeInfo::default()
        };
        model.info = Some(info(&summary));
        let said = "Its driver, lighthouse, isn't running: SteamVR is running and uses the same hardware; close SteamVR first.";
        assert_eq!(only(&model, &config).text, said);
        assert!(!is_unused(&model.live.hardware.as_ref().unwrap().as_ref().unwrap().items[0], &model, Some(&config)));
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
        model.devices[0].descriptor.provider = "lighthouse".into();
        assert!(headset_troubles(&model, Some(&config)).is_empty());
        model.live.compositor = Some(CompositorStatus { problem: Some("The display can't be opened.".into()), ..CompositorStatus::default() });
        assert_eq!(only(&model, &config).text, "The display can't be opened.");
        model.live.compositor = Some(CompositorStatus { presenting: true, ..CompositorStatus::default() });
        assert!(headset_troubles(&model, Some(&config)).is_empty());
    }

    #[test]
    fn a_headset_that_only_its_driver_knows_is_told_about_too() {
        let config = RuntimeConfig::default();
        let broken = CompositorStatus { problem: Some("The display can't be opened.".into()), ..CompositorStatus::default() };
        let mut model = Model::default();
        model.live.compositor = Some(broken.clone());
        assert!(headset_troubles(&model, Some(&config)).is_empty(), "nobody has one");
        model.devices.push(test_device(0, DeviceClass::HeadMountedDisplay));
        let said = only(&model, &config);
        assert_eq!((said.name, said.tone, said.text.as_str()), (display_name(&model.devices[0]), Tone::Warn, "The display can't be opened."));
        model.live.hardware = Some(Err("it can't be looked for".into()));
        assert_eq!(only(&model, &config).text, "The display can't be opened.");
        model.live.compositor = Some(CompositorStatus { presenting: true, ..broken });
        assert!(headset_troubles(&model, Some(&config)).is_empty());
    }

    #[test]
    fn who_leaves_a_headset_unused_is_not_told_so_again_and_again() {
        let mut config = RuntimeConfig::default();
        config.drivers.disabled.push("lighthouse".into());
        let off = headset(lighthouse(), PanelState::Reserved { target: 1 });
        assert!(only(&off, &config).text.ends_with("is turned off."));
        config.drivers.tell_when_off = false;
        assert!(headset_troubles(&off, Some(&config)).is_empty());
        config.drivers.allow_native_drivers = false;
        assert!(headset_troubles(&off, Some(&config)).is_empty());

        // Nor when another headset's driver runs, whatever else is wrong.
        let on = RuntimeConfig { drivers: openvrx_config::DriverConfig { tell_when_off: false, ..Default::default() }, ..Default::default() };
        let mut other = headset(lighthouse(), PanelState::Reserved { target: 1 });
        other.info = Some(RuntimeInfo {
            native_drivers: vec![NativeDriverSummary {
                name: "lighthouse".into(),
                error: Some("it isn't running: the driver `oculus` runs the headset".into()),
                unused: true,
                ..NativeDriverSummary::default()
            }],
            problems: vec!["The sound devices can't be switched.".into()],
            ..RuntimeInfo::default()
        });
        assert!(headset_troubles(&other, Some(&on)).is_empty());
        assert!(only(&other, &RuntimeConfig::default()).text.ends_with("Settings → Drivers can turn it on."));

        // Everything else is still said.
        let missing = DriverMatch::Missing { name: "oasis".into(), get: String::new() };
        assert_eq!(headset_troubles(&headset(missing, PanelState::Missing), Some(&config)).len(), 1);
        assert_eq!(headset_troubles(&headset(lighthouse(), PanelState::Missing), Some(&on)).len(), 1, "its cable");
    }
}
