//! What the user chooses for the tracking filters: which devices they are
//! for, and how strong they are.
//!
//! There are settings for all devices, for a kind of device (headset,
//! controllers, trackers) and for single devices by their serial number.  A
//! device uses the closest there are: its own, else those of its kind, else
//! those for all.  [`FilterConfig::effective`] answers that for everybody.
//!
//! The headset is an exception: from the settings for all devices it gets
//! [`FilterPreset::Light`] at most.  Whatever delay a filter has, on the
//! headset it moves the whole world.  Who wants more there chooses it for the
//! headset itself.
//!
//! How the numbers are used is in [`crate::reported`].

mod numbers;
pub(crate) mod stored;

use std::collections::BTreeMap;

use openvrx_core::device::DeviceClass;
use serde::{Deserialize, Serialize};

pub use numbers::{
    FilterNumbers, PositionFilter, RawNumbers, BRIDGE_MS_RANGE, CUTOFF_RANGE, HOLD_DEGREES_RANGE, HOLD_MM_RANGE, JUMP_RANGE, LOOKAHEAD_MS_RANGE,
    MEASUREMENT_NOISE_RANGE, OUTLIER_RANGE, PROCESS_NOISE_RANGE, SPEED_RANGE, TURN_RANGE,
};

/// What is said where the settings for all devices are chosen.
pub const HEADSET_NOTE: &str = "The headset gets Light at most from here, because a delay on it moves everything you see. Choose the headset to set more.";
/// What is said where the headset's own are.
pub const HEADSET_WARNING: &str = "Smoothing the headset delays what you see, which can make you feel sick. Light is enough for most.";

/// How much is filtered, in one word.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FilterPreset {
    /// Nothing: poses are used exactly as the driver reports them.
    #[default]
    Off,
    Light,
    Balanced,
    Strong,
    /// The user's own [`FilterNumbers`].
    Custom,
}

impl FilterPreset {
    pub const ALL: [FilterPreset; 5] = [Self::Off, Self::Light, Self::Balanced, Self::Strong, Self::Custom];

    pub fn name(self) -> &'static str {
        match self {
            Self::Off => "Off",
            Self::Light => "Light",
            Self::Balanced => "Balanced",
            Self::Strong => "Strong",
            Self::Custom => "Custom",
        }
    }

    /// What it is good for, and what it costs.
    pub fn explain(self) -> &'static str {
        match self {
            Self::Off => "Exactly as the driver reports it, as in SteamVR.",
            Self::Light => "Takes the finest jitter away. You won't notice a delay.",
            Self::Balanced => "For controllers and trackers that shake a little. Also bridges short losses of tracking.",
            Self::Strong => "For steady aiming and full body tracking. Holds a resting device still and calms shaky hands. Small slow moves arrive a little late.",
            Self::Custom => "Your own choice of everything below.",
        }
    }

    /// Its numbers; `None` for Off and Custom, which have none of their own.
    pub fn numbers(self) -> Option<FilterNumbers> {
        let none = FilterNumbers::nothing();
        match self {
            Self::Off | Self::Custom => None,
            Self::Light => Some(FilterNumbers { position: 0.25, rotation: 0.25, ignore_jumps: true, ..none }),
            Self::Balanced => Some(FilterNumbers { position: 0.5, rotation: 0.5, ignore_jumps: true, bridge_ms: 150.0, steady_when_weak: true, ..none }),
            Self::Strong => Some(FilterNumbers {
                position: 0.8,
                rotation: 0.8,
                ignore_jumps: true,
                bridge_ms: 250.0,
                steady_when_weak: true,
                hold_still: true,
                reduce_tremor: true,
                ..none
            }),
        }
    }
}

/// The settings for all devices, for a kind of them, or for one.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct FilterSettings {
    pub preset: FilterPreset,
    /// The numbers of [`FilterPreset::Custom`].  They stay while a preset is
    /// chosen, so that the user finds them again.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub custom: Option<FilterNumbers>,
}

impl FilterSettings {
    /// A preset.
    pub fn of(preset: FilterPreset) -> Self {
        Self { preset, custom: None }
    }

    /// The user's own numbers.
    pub fn custom(numbers: FilterNumbers) -> Self {
        Self { preset: FilterPreset::Custom, custom: Some(numbers) }
    }

    /// Choose a preset.  Custom begins with the numbers that were used until
    /// now, unless the user had some before.
    pub fn choose(&mut self, preset: FilterPreset) {
        if preset == FilterPreset::Custom && self.custom.is_none() {
            self.custom = Some(self.numbers().unwrap_or_else(FilterNumbers::nothing));
        }
        self.preset = preset;
    }

    /// The numbers in use, or `None` when nothing is filtered.
    pub fn numbers(&self) -> Option<FilterNumbers> {
        match self.preset {
            FilterPreset::Custom => Some(self.custom.unwrap_or_else(FilterNumbers::nothing)).filter(FilterNumbers::does_something),
            preset => preset.numbers(),
        }
    }
}

/// Kinds of devices that can be filtered.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FilterKind {
    Headset,
    Controllers,
    Trackers,
}

impl FilterKind {
    pub const ALL: [FilterKind; 3] = [Self::Headset, Self::Controllers, Self::Trackers];

    /// The kind of a device; `None` for base stations and the like, which are
    /// never filtered.
    pub fn of(class: DeviceClass) -> Option<Self> {
        match class {
            DeviceClass::HeadMountedDisplay => Some(Self::Headset),
            DeviceClass::Controller => Some(Self::Controllers),
            DeviceClass::GenericTracker => Some(Self::Trackers),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Headset => "Headset",
            Self::Controllers => "Controllers",
            Self::Trackers => "Trackers",
        }
    }
}

/// A single device's settings.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DeviceFilter {
    /// What it is called, for lists while it is switched off.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub kind: Option<FilterKind>,
    #[serde(flatten)]
    pub settings: FilterSettings,
}

/// For whom settings are.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub enum FilterTarget {
    #[default]
    All,
    Kind(FilterKind),
    /// By serial number.
    Device(String),
}

impl FilterTarget {
    /// The serial number, when it is a single device.
    pub fn serial(&self) -> Option<&str> {
        match self {
            Self::Device(serial) => Some(serial),
            _ => None,
        }
    }
}

/// The settings a device uses, and where they come from.
#[derive(Debug, Clone, PartialEq)]
pub struct EffectiveFilter {
    pub settings: FilterSettings,
    pub from: FilterTarget,
    /// They are for all devices, and were cut down for the headset.
    pub limited: bool,
}

impl EffectiveFilter {
    /// The numbers in use, or `None` when the device isn't filtered.
    pub fn numbers(&self) -> Option<FilterNumbers> {
        self.settings.numbers()
    }

    /// How `whose` device is filtered and why, in one short line.
    pub fn line(&self, whose: &FilterTarget) -> String {
        // The user's own numbers with nothing turned on are off too.
        let preset = if self.numbers().is_none() { FilterPreset::Off } else { self.settings.preset };
        let from = match &self.from {
            _ if *whose == FilterTarget::All => "",
            from if from == whose => " · own settings",
            FilterTarget::Kind(FilterKind::Controllers) => " · as controllers",
            FilterTarget::Kind(FilterKind::Trackers) => " · as trackers",
            FilterTarget::Kind(FilterKind::Headset) => " · as headset",
            _ if self.limited => " · headset limit",
            _ => " · as all",
        };
        format!("{}{from}", preset.name())
    }
}

/// The names of devices with their serial numbers, so that no two are the
/// same: several trackers are, and the end of the serial number, which is
/// printed on them, tells which is which.
pub fn distinct_names(devices: &[(String, String)]) -> Vec<String> {
    let several = |name: &str| devices.iter().filter(|(other, _)| other == name).count() > 1;
    let end = |serial: &str| serial.char_indices().rev().nth(3).map_or(0, |(at, _)| at);
    devices.iter().map(|(name, serial)| if several(name) && name != serial { format!("{name} {}", &serial[end(serial)..]) } else { name.clone() }).collect()
}

/// The settings of the tracking filters for the devices of drivers.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct FilterConfig {
    /// For every device without closer ones.
    pub all: FilterSettings,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub kinds: BTreeMap<FilterKind, FilterSettings>,
    /// By serial number.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub devices: BTreeMap<String, DeviceFilter>,
}

impl FilterConfig {
    /// The same settings for every device.
    pub fn all(settings: FilterSettings) -> Self {
        Self { all: settings, ..Self::default() }
    }

    /// The settings for a kind of device, without those of single ones.
    pub fn of_kind(&self, kind: FilterKind) -> EffectiveFilter {
        if let Some(settings) = self.kinds.get(&kind) {
            return EffectiveFilter { settings: *settings, from: FilterTarget::Kind(kind), limited: false };
        }
        let mut settings = self.all;
        let limited = kind == FilterKind::Headset && limit_for_headset(&mut settings);
        EffectiveFilter { settings, from: FilterTarget::All, limited }
    }

    /// The settings somebody in a list uses; `kind` is that of a device.
    pub fn used_by(&self, target: &FilterTarget, kind: Option<FilterKind>) -> EffectiveFilter {
        match (target, kind) {
            (FilterTarget::Device(serial), Some(kind)) => self.effective(kind, serial),
            (FilterTarget::Kind(kind), _) => self.of_kind(*kind),
            _ => EffectiveFilter { settings: self.all, from: FilterTarget::All, limited: false },
        }
    }

    /// The settings a device uses.
    pub fn effective(&self, kind: FilterKind, serial: &str) -> EffectiveFilter {
        match self.devices.get(serial) {
            Some(device) => EffectiveFilter { settings: device.settings, from: FilterTarget::Device(serial.to_owned()), limited: false },
            None => self.of_kind(kind),
        }
    }

    /// Give a kind of device settings of its own, or have it use those for
    /// all again.
    pub fn set_kind(&mut self, kind: FilterKind, settings: Option<FilterSettings>) {
        match settings {
            Some(settings) => self.kinds.insert(kind, settings),
            None => self.kinds.remove(&kind),
        };
    }

    /// Give a device settings of its own.
    pub fn set_device(&mut self, serial: &str, name: &str, kind: FilterKind, settings: FilterSettings) {
        self.devices.insert(serial.to_owned(), DeviceFilter { name: name.to_owned(), kind: Some(kind), settings });
    }

    /// Have a device use the settings of its kind or for all again.
    pub fn forget_device(&mut self, serial: &str) {
        self.devices.remove(serial);
    }

    /// Explain what is wrong, if something is.
    pub fn validate(&self) -> Result<(), String> {
        let single = self.devices.iter().map(|(serial, device)| (serial.as_str(), &device.settings));
        let kinds = self.kinds.iter().map(|(kind, settings)| (kind.name(), settings));
        for (whose, settings) in std::iter::once(("all devices", &self.all)).chain(kinds).chain(single) {
            if let Some(numbers) = &settings.custom {
                numbers.validate().map_err(|problem| format!("tracking filter for {whose}: {problem}"))?;
            }
        }
        Ok(())
    }
}

/// Cut settings for all devices down to what the headset may get from them.
/// Whether that changed anything.
fn limit_for_headset(settings: &mut FilterSettings) -> bool {
    let (Some(numbers), Some(light)) = (settings.numbers(), FilterPreset::Light.numbers()) else { return false };
    if settings.preset == FilterPreset::Light {
        return false;
    }
    let limited = numbers.at_most(&light);
    *settings = if limited == light { FilterSettings::of(FilterPreset::Light) } else { FilterSettings::custom(limited) };
    limited != numbers
}

#[cfg(test)]
mod tests;
