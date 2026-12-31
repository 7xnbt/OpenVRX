//! The tracker on the headset, and how strongly the tracking of each device
//! is filtered, as on the app's Tracking page.  Here a device and a preset
//! are chosen; the numbers of a custom filter are set in the app.  Shown only
//! with the app's advanced settings on.

use egui::{Id, Ui};
use openvrx_tracking::filters::{
    distinct_names, EffectiveFilter, FilterConfig, FilterKind, FilterPreset, FilterSettings, FilterTarget, HEADSET_NOTE, HEADSET_WARNING,
};

use super::{configure, group, Rows, Weight};
use crate::state::{Action, Device, Role, State};

/// One whose filter can be chosen.
struct Entry {
    target: FilterTarget,
    /// What it is called in the list, and by itself.
    name: String,
    own_name: String,
    /// `None` only for all devices.
    kind: Option<FilterKind>,
    /// It is a device that is switched off.
    off: bool,
}

/// What a kind of device is called here.
fn kind_of(device: &Device) -> Option<FilterKind> {
    match device.role {
        Role::Headset => Some(FilterKind::Headset),
        Role::Left | Role::Right | Role::Controller => Some(FilterKind::Controllers),
        Role::Tracker => Some(FilterKind::Trackers),
        Role::Station => None,
    }
}

/// All devices, the kinds of them, and every single one, also those that are
/// off but have settings of their own.
fn entries(state: &State, filters: &FilterConfig) -> Vec<Entry> {
    let mut devices: Vec<Entry> = Vec::new();
    for device in state.devices.iter().filter(|device| !device.serial.is_empty()) {
        let Some(kind) = kind_of(device) else { continue };
        let by_role = matches!(device.role, Role::Left | Role::Right) || device.model.is_empty();
        let name = if by_role { device.role.name().to_owned() } else { device.model.clone() };
        devices.push(Entry { target: FilterTarget::Device(device.serial.clone()), name: name.clone(), own_name: name, kind: Some(kind), off: !device.connected });
    }
    for (serial, own) in &filters.devices {
        let target = FilterTarget::Device(serial.clone());
        if !devices.iter().any(|entry| entry.target == target) {
            let name = if own.name.is_empty() { serial } else { &own.name };
            devices.push(Entry { target, name: name.clone(), own_name: own.name.clone(), kind: Some(own.kind.unwrap_or(FilterKind::Trackers)), off: true });
        }
    }
    let names: Vec<(String, String)> = devices.iter().filter_map(|entry| Some((entry.name.clone(), entry.target.serial()?.to_owned()))).collect();
    for (entry, name) in devices.iter_mut().zip(distinct_names(&names)) {
        entry.name = name;
    }
    let several = |target, name: &str, kind| Entry { target, name: name.into(), own_name: String::new(), kind, off: false };
    let mut entries = vec![several(FilterTarget::All, "All devices", None)];
    entries.extend(FilterKind::ALL.map(|kind| several(FilterTarget::Kind(kind), kind.name(), Some(kind))));
    entries.extend(devices);
    entries
}

/// Settings for one of them, or none of its own, on their way into the
/// configuration.
type Change = (FilterTarget, Option<FilterKind>, String, Option<FilterSettings>);

fn change(filters: &mut FilterConfig, (target, kind, name, settings): Change) {
    match (target, kind, settings) {
        (FilterTarget::All, _, settings) => filters.all = settings.unwrap_or_default(),
        (FilterTarget::Kind(kind), _, settings) => filters.set_kind(kind, settings),
        (FilterTarget::Device(serial), Some(kind), Some(settings)) => filters.set_device(&serial, &name, kind, settings),
        (FilterTarget::Device(serial), _, _) => filters.forget_device(&serial),
    }
}

pub(super) fn tracking(ui: &mut Ui, state: &State, act: &mut Vec<Action>) {
    super::headset_tracker::headset_tracker(ui, state, act);
    let filters = &state.config.tracking.filters;
    let entries = entries(state, filters);
    let kept = Id::new("tracking filter of");
    let wanted = ui.data(|d| d.get_temp::<FilterTarget>(kept)).unwrap_or_default();
    // The device may be gone, and its settings with it.
    let chosen = entries.iter().position(|entry| entry.target == wanted).unwrap_or(0);
    group(ui, "Filter tracking", |ui, rows| {
        for (index, entry) in entries.iter().enumerate() {
            let filter = filters.used_by(&entry.target, entry.kind);
            let off = if entry.off { " · switched off" } else { "" };
            let line = format!("{}{off}", filter.line(&entry.target));
            if rows.pick(ui, &format!("tracking-of:{index}"), &entry.name, &line, index == chosen) {
                ui.data_mut(|d| d.insert_temp(kept, entry.target.clone()));
            }
            // Right below it, so that nobody has to scroll back for it.
            if index == chosen {
                filter_of(ui, rows, filters, entry, &filter, act);
            }
        }
    });
}

/// How the chosen one is filtered.
fn filter_of(ui: &mut Ui, rows: &mut Rows, filters: &FilterConfig, entry: &Entry, filter: &EffectiveFilter, act: &mut Vec<Action>) {
    let set = |name: &str, settings| {
        let value: Change = (entry.target.clone(), entry.kind, entry.own_name.clone(), settings);
        configure(name, value, |c, v| change(&mut c.tracking.filters, v))
    };
    let preset = filter.settings.preset;
    let current = FilterPreset::ALL.iter().position(|one| *one == preset);
    if let Some(index) = rows.choice(ui, "tracking-filter", "Strength", "", &FilterPreset::ALL.map(FilterPreset::name), current) {
        let mut settings = filter.settings;
        settings.choose(FilterPreset::ALL[index]);
        act.push(set("tracking-filter", Some(settings)));
    }
    rows.read(ui, "", preset.explain(), None);
    if preset == FilterPreset::Custom {
        rows.read(ui, "", "Its numbers are set in the OpenVRX app, under Tracking.", None);
    }
    let has_own = entry.target != FilterTarget::All && filter.from == entry.target;
    let more_than_light = filter.numbers().is_some_and(|numbers| Some(numbers) != FilterPreset::Light.numbers());
    if entry.target == FilterTarget::All && more_than_light && !filters.kinds.contains_key(&FilterKind::Headset) {
        rows.read(ui, "", HEADSET_NOTE, None);
    }
    if has_own && entry.kind == Some(FilterKind::Headset) && more_than_light {
        rows.read(ui, "", HEADSET_WARNING, None);
    }
    if has_own && rows.button(ui, "tracking-common", "Its own settings", "Without them it uses the common ones", Weight::Plain, "Remove", true) {
        act.push(set("tracking-common", None));
    }
}
