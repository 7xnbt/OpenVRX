//! Device status icons.
//!
//! SteamVR picks a device's status icon from the `Prop_NamedIconPathDevice*`
//! properties its driver sets, which usually come from the driver's
//! `driver.vrresources` table.  We follow the same chain:
//!
//! 1. the files the driver named in those properties, for the state or
//!    another that stands in for it.  Where a file isn't there, the entry of
//!    a table that is about the same files counts;
//! 2. the driver's table, under the device's icon key (a model number such
//!    as `Vive 2.0`, or `HMD`, `LeftController`, `Tracker`, ...), then under
//!    the generic keys for its kind;
//! 3. the driver's `icons` folder by file-naming convention (PSVR2, PICO
//!    and others ship icons without a table);
//! 4. SteamVR's own generic icons (`resources/icons`).
//!
//! The animated `searching` GIFs are not decoded: the UI blinks the
//! matching still icon instead.  `_2x`/`@2x` variants are preferred, except
//! at the size the ordinary file was drawn for.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::own_picture::OwnPicture;
use crate::steamvr::{split_driver_prefix, SteamVrInstall};

/// What kind of device an icon is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IconKind {
    /// Head-mounted display.
    Headset,
    /// Left hand controller.
    LeftController,
    /// Right hand controller.
    RightController,
    /// A controller of unknown hand.
    Controller,
    /// Generic tracker.
    Tracker,
    /// First-generation base station.
    BaseStation,
    /// Second-generation base station.
    BaseStation2,
    /// Anything else.
    Other,
}

impl IconKind {
    /// The kinds the user can give an icon of its own.
    pub const CUSTOM: [IconKind; 6] =
        [IconKind::Headset, IconKind::LeftController, IconKind::RightController, IconKind::Controller, IconKind::Tracker, IconKind::BaseStation];

    /// The one whose own icon counts for this kind: people don't tell the
    /// generations of base stations apart.
    pub fn custom(self) -> IconKind {
        match self {
            IconKind::BaseStation2 => IconKind::BaseStation,
            kind => kind,
        }
    }

    /// Keys of the driver's status icon table to try, most specific first.
    fn table_keys(self) -> &'static [&'static str] {
        match self {
            IconKind::Headset => &["HMD"],
            IconKind::LeftController => &["LeftController", "Controller"],
            IconKind::RightController => &["RightController", "Controller"],
            IconKind::Controller => &["Controller", "LeftController"],
            IconKind::Tracker => &["Tracker", "GenericTracker"],
            IconKind::BaseStation | IconKind::BaseStation2 => &["TrackingReference"],
            IconKind::Other => &["Other", "GenericTracker"],
        }
    }

    /// File-name stems drivers use for this kind.
    fn file_stems(self) -> &'static [&'static str] {
        match self {
            IconKind::Headset => &["headset", "hmd"],
            IconKind::LeftController => &["left_controller", "controller_left", "controller"],
            IconKind::RightController => &["right_controller", "controller_right", "controller"],
            IconKind::Controller => &["controller"],
            IconKind::Tracker => &["tracker", "puck"],
            IconKind::BaseStation => &["base"],
            IconKind::BaseStation2 => &["base2", "base"],
            IconKind::Other => &["other", "tracker"],
        }
    }
}

/// Device state an icon depicts (SteamVR's set).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum IconState {
    /// Not connected or turned off.
    Off,
    /// Connected, looking for tracking.
    Searching,
    /// Searching, with a problem to report.
    SearchingAlert,
    /// Tracking.
    Ready,
    /// Tracking, with a problem to report.
    ReadyAlert,
    /// Tracking, battery low.
    ReadyLow,
    /// Error.
    NotReady,
    /// Idle (for example a headset nobody is wearing).
    Standby,
    /// Idle, with a problem to report.
    StandbyAlert,
}

impl IconState {
    /// All states.
    pub const ALL: [IconState; 9] = [
        IconState::Off,
        IconState::Searching,
        IconState::SearchingAlert,
        IconState::Ready,
        IconState::ReadyAlert,
        IconState::ReadyLow,
        IconState::NotReady,
        IconState::Standby,
        IconState::StandbyAlert,
    ];

    /// `vrresources` property for this state.
    fn property(self) -> &'static str {
        match self {
            IconState::Off => "Prop_NamedIconPathDeviceOff_String",
            IconState::Searching => "Prop_NamedIconPathDeviceSearching_String",
            IconState::SearchingAlert => "Prop_NamedIconPathDeviceSearchingAlert_String",
            IconState::Ready => "Prop_NamedIconPathDeviceReady_String",
            IconState::ReadyAlert => "Prop_NamedIconPathDeviceReadyAlert_String",
            IconState::ReadyLow => "Prop_NamedIconPathDeviceAlertLow_String",
            IconState::NotReady => "Prop_NamedIconPathDeviceNotReady_String",
            IconState::Standby => "Prop_NamedIconPathDeviceStandby_String",
            IconState::StandbyAlert => "Prop_NamedIconPathDeviceStandbyAlert_String",
        }
    }

    /// This state and those that stand in for it, in that order.
    fn chain(self) -> impl Iterator<Item = IconState> {
        std::iter::successors(Some(self), |state| state.fallback())
    }

    /// File-name suffixes for this state (`<stem>_status_<suffix>.png` or
    /// `<stem>_<suffix>.png`).
    fn file_suffixes(self) -> &'static [&'static str] {
        match self {
            IconState::Off => &["off"],
            IconState::Searching => &["searching"],
            IconState::SearchingAlert => &["searching_alert"],
            IconState::Ready => &["ready"],
            IconState::ReadyAlert => &["ready_alert"],
            IconState::ReadyLow => &["ready_low"],
            IconState::NotReady => &["error", "not_ready"],
            IconState::Standby => &["standby"],
            IconState::StandbyAlert => &["standby_alert", "standby"],
        }
    }

    /// The still state to show (blinking) when this one only exists as an
    /// animation, and the state to fall back to when a driver has no icon.
    pub fn fallback(self) -> Option<IconState> {
        match self {
            IconState::Searching => Some(IconState::Ready),
            IconState::SearchingAlert => Some(IconState::ReadyAlert),
            IconState::ReadyAlert | IconState::ReadyLow => Some(IconState::Ready),
            IconState::StandbyAlert => Some(IconState::Standby),
            IconState::Standby => Some(IconState::Ready),
            IconState::NotReady => Some(IconState::Off),
            IconState::Off | IconState::Ready => None,
        }
    }

    /// Whether the UI should blink the icon (SteamVR animates these).
    pub fn blinks(self) -> bool {
        matches!(self, IconState::Searching | IconState::SearchingAlert)
    }
}

/// Where an icon was found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IconSource {
    /// The image file (a PNG).
    pub path: PathBuf,
    /// The state the image actually shows (may differ from the one asked
    /// for when a fallback was used).
    pub state: IconState,
    /// The driver it came from (`steamvr` for SteamVR's generic set).
    pub origin: String,
}

impl IconSource {
    /// The ordinary file next to a `_4x`/`_2x`/`@2x` one, if `files` has it.
    pub fn plain_variant(&self, files: &crate::pack::Files) -> Option<PathBuf> {
        let stem = self.path.file_stem()?.to_str()?;
        let plain = stem
            .strip_suffix("_4x")
            .or_else(|| stem.strip_suffix("_2x"))
            .or_else(|| stem.strip_suffix("@2x"))?;
        let path = self.path.with_file_name(format!("{plain}.png"));
        files.is_file(&path).then_some(path)
    }
}

/// A request for a device icon.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct IconRequest {
    /// Driver whose icons to use (`htc`, `indexcontroller`, `oasis`, ...).
    pub driver: Option<String>,
    /// Icon key in that driver's table (model number, `HMD`, ...).
    pub key: Option<String>,
    /// Kind of device.
    pub kind: IconKind,
    /// State.
    pub state: IconState,
    /// The files the device's driver named, for the state and then for those
    /// that stand in for it: see [`named_icons`].
    pub named: Vec<(IconState, String)>,
    /// A picture of the user's that is shown instead, if it can be read.
    pub own: Option<OwnPicture>,
}

/// The icons that a device's driver named, as far as `state` can use them.
/// `icons` are the driver's paths by the names of the properties they are
/// from, such as `Prop_NamedIconPathDeviceReady_String`.
pub fn named_icons(state: IconState, icons: &BTreeMap<String, String>) -> Vec<(IconState, String)> {
    state.chain().filter_map(|state| Some((state, icons.get(state.property())?.clone()))).collect()
}

/// The higher-resolution variants of `path`, best first, then `path`.  The
/// `_4x` upscaled icon an art pack adds comes first; on disk it is absent and
/// simply skipped.
pub(crate) fn variants(path: &Path) -> Vec<PathBuf> {
    let (Some(stem), Some(parent)) = (path.file_stem(), path.parent()) else {
        return vec![path.to_path_buf()];
    };
    let stem = stem.to_string_lossy();
    let ext = path
        .extension()
        .map(|e| e.to_string_lossy().into_owned())
        .unwrap_or_else(|| "png".into());
    vec![
        parent.join(format!("{stem}_4x.{ext}")),
        parent.join(format!("{stem}_2x.{ext}")),
        parent.join(format!("{stem}@2x.{ext}")),
        path.to_path_buf(),
    ]
}

/// `path` with any `_2x`/`@2x` high-resolution suffix removed, so an icon and
/// its variants group under one name when a pack is built.
pub(crate) fn plain_path(path: &Path) -> PathBuf {
    let (Some(stem), Some(parent)) = (path.file_stem().and_then(|s| s.to_str()), path.parent()) else {
        return path.to_path_buf();
    };
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("png");
    match stem.strip_suffix("_2x").or_else(|| stem.strip_suffix("@2x")) {
        Some(plain) => parent.join(format!("{plain}.{ext}")),
        None => path.to_path_buf(),
    }
}

/// First existing PNG among `path`'s variants (a `.gif` is swapped for a
/// `.png` with the same name when one exists).
fn existing_png(files: &crate::pack::Files, path: &Path) -> Option<PathBuf> {
    let png = if path
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("gif"))
    {
        path.with_extension("png")
    } else {
        path.to_path_buf()
    };
    if !png
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("png"))
    {
        return None;
    }
    // An art pack keeps `x@2x.png` as `x.png`.
    let plain = plain_path(&png);
    let plain = (plain != png).then(|| variants(&plain));
    variants(&png).into_iter().chain(plain.into_iter().flatten()).find(|p| files.is_file(p))
}

fn by_convention(files: &crate::pack::Files, dir: &Path, kind: IconKind, state: IconState) -> Option<PathBuf> {
    for stem in kind.file_stems() {
        for suffix in state.file_suffixes() {
            for name in [
                format!("{stem}_status_{suffix}.png"),
                format!("{stem}_{suffix}.png"),
            ] {
                if let Some(p) = existing_png(files, &dir.join(name)) {
                    return Some(p);
                }
            }
        }
    }
    None
}

impl SteamVrInstall {
    /// Find the icon for a request, following SteamVR's lookup order and
    /// the state fallbacks of [`IconState::fallback`].
    pub fn find_icon(&self, req: &IconRequest) -> Option<IconSource> {
        self.find_named(req).or_else(|| req.state.chain().find_map(|state| self.find_icon_exact(req, state)))
    }

    /// The first of the files the driver named that is there.  Not all are:
    /// ALVR names some that SteamVR doesn't have.
    ///
    /// For a missing one the table may know better.  An Index controller has
    /// no picture `..._standby.png`, and its table says to show it as off.
    fn find_named(&self, req: &IconRequest) -> Option<IconSource> {
        let current = req.driver.as_deref();
        let same = |raw: &String| req.named.iter().any(|(_, named)| named.eq_ignore_ascii_case(raw));
        let tables = current.and_then(|name| self.driver(name)).into_iter().flat_map(|driver| driver.status_icons.values());
        let table = tables.into_iter().find(|table| table.values().any(same));
        let mut states = req.state.chain().filter(|_| !req.named.is_empty());
        states.find_map(|state| {
            let named = req.named.iter().find(|(of, _)| *of == state).map(|(_, raw)| raw);
            let raws = [named, table.and_then(|table| table.get(state.property()))];
            raws.into_iter().flatten().find_map(|raw| {
                let path = existing_png(&self.files, &self.resolve(raw, current)?)?;
                let origin = split_driver_prefix(raw).0.or(current).unwrap_or("steamvr");
                Some(IconSource { path, state, origin: origin.to_owned() })
            })
        })
    }

    fn find_icon_exact(&self, req: &IconRequest, state: IconState) -> Option<IconSource> {
        let driver = req.driver.as_deref().and_then(|d| self.driver(d));
        if let Some(d) = driver {
            let keys = req
                .key
                .iter()
                .map(String::as_str)
                .chain(req.kind.table_keys().iter().copied());
            for key in keys {
                let Some(props) = d.status_icons.get(key) else {
                    continue;
                };
                let Some(raw) = props.get(state.property()) else {
                    continue;
                };
                if let Some(p) = self
                    .resolve(raw, Some(&d.name))
                    .and_then(|p| existing_png(&self.files, &p))
                {
                    return Some(IconSource {
                        path: p,
                        state,
                        origin: d.name.clone(),
                    });
                }
            }
            if let Some(p) = by_convention(&self.files, &d.resources().join("icons"), req.kind, state) {
                return Some(IconSource {
                    path: p,
                    state,
                    origin: d.name.clone(),
                });
            }
        }
        let base = self.runtime_resources()?.join("icons");
        by_convention(&self.files, &base, req.kind, state).map(|p| IconSource {
            path: p,
            state,
            origin: "steamvr".into(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::steamvr::tests::fake_install;

    #[test]
    fn table_then_convention_then_generic() {
        let dir = std::env::temp_dir().join(format!("openvrx-assets-icons-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let install = fake_install(&dir);
        let htc_icons = dir
            .join("SteamVR")
            .join("drivers")
            .join("htc")
            .join("resources")
            .join("icons");
        let base_icons = dir.join("SteamVR").join("resources").join("icons");
        std::fs::write(htc_icons.join("headset_status_ready.png"), b"x").unwrap();
        std::fs::write(htc_icons.join("headset_status_ready_2x.png"), b"x").unwrap();
        std::fs::write(base_icons.join("tracker_status_off.png"), b"x").unwrap();
        let psvr_icons = dir
            .join("ext")
            .join("psvr2")
            .join("resources")
            .join("icons");
        std::fs::create_dir_all(&psvr_icons).unwrap();
        std::fs::write(psvr_icons.join("left_controller_status_ready@2x.png"), b"x").unwrap();

        let req = |driver: &str, kind, state| IconRequest {
            driver: Some(driver.into()),
            key: None,
            kind,
            state,
            named: Vec::new(),
            own: None,
        };
        // Table entry, upgraded to the _2x variant.
        let hmd = install
            .find_icon(&req("htc", IconKind::Headset, IconState::Ready))
            .unwrap();
        assert!(hmd.path.ends_with("headset_status_ready_2x.png"), "{hmd:?}");
        assert_eq!(hmd.plain_variant(&install.files), Some(htc_icons.join("headset_status_ready.png")));
        // Searching is a GIF in the table: falls back to the still Ready icon.
        let s = install
            .find_icon(&req("htc", IconKind::Headset, IconState::Searching))
            .unwrap();
        assert_eq!(s.state, IconState::Ready);
        // No table: file-name convention with @2x.
        let l = install
            .find_icon(&req(
                "playstation_vr2",
                IconKind::LeftController,
                IconState::Ready,
            ))
            .unwrap();
        assert!(l.path.ends_with("left_controller_status_ready@2x.png"));
        assert_eq!(l.plain_variant(&install.files), None);
        assert_eq!(l.origin, "playstation_vr2");
        // Unknown driver: SteamVR's generic set.
        let t = install
            .find_icon(&req("pimax", IconKind::Tracker, IconState::Off))
            .unwrap();
        assert_eq!(t.origin, "steamvr");
        assert!(install
            .find_icon(&req("pimax", IconKind::BaseStation, IconState::Ready))
            .is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_files_a_driver_names_come_first() {
        let dir = std::env::temp_dir().join(format!("openvrx-assets-named-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let install = fake_install(&dir);
        let icons = dir.join("SteamVR").join("drivers").join("htc").join("resources").join("icons");
        for name in ["headset_status_ready.png", "quest_ready.png", "quest_ready_low.png", "quest_off.png"] {
            std::fs::write(icons.join(name), b"x").unwrap();
        }
        let named = |base: &str| -> BTreeMap<String, String> {
            [("Off", "off.png"), ("Searching", "searching.gif"), ("Ready", "ready.png"), ("ReadyAlert", "ready_alert.png"), ("AlertLow", "ready_low.png"), ("StandbyAlert", "standby_alert.gif")]
                .map(|(state, end)| (format!("Prop_NamedIconPathDevice{state}_String"), format!("{{htc}}/icons/{base}_{end}")))
                .into()
        };
        let find = |state, icons: &BTreeMap<String, String>| {
            let request = IconRequest { driver: Some("htc".into()), key: None, kind: IconKind::Headset, state, named: named_icons(state, icons), own: None };
            let found = install.find_icon(&request).unwrap();
            (found.path.file_name().unwrap().to_string_lossy().into_owned(), found.state, found.origin)
        };
        let quest = named("quest");
        let htc = || "htc".to_owned();
        assert_eq!(find(IconState::Ready, &quest), ("quest_ready.png".into(), IconState::Ready, htc()));
        assert_eq!(find(IconState::ReadyLow, &quest), ("quest_ready_low.png".into(), IconState::ReadyLow, htc()));
        assert_eq!(find(IconState::Off, &quest), ("quest_off.png".into(), IconState::Off, htc()));
        // ALVR's `vive_headset` is no file of SteamVR's: the table counts.
        assert_eq!(find(IconState::Ready, &named("vive_headset")), ("headset_status_ready.png".into(), IconState::Ready, htc()));
        // No still picture, a file that isn't there, and no name at all: the
        // chosen device in another state, rather than another device.
        for state in [IconState::Searching, IconState::ReadyAlert, IconState::StandbyAlert] {
            assert_eq!(find(state, &quest), ("quest_ready.png".into(), IconState::Ready, htc()), "{state:?}");
        }
        // A table about the same files knows what to show for a missing one.
        let own = |state: &str, end: &str| (format!("Prop_NamedIconPathDevice{state}_String"), format!("{{htc}}/icons/headset_status_{end}.png"));
        std::fs::write(icons.join("headset_status_off.png"), b"x").unwrap();
        let resources = icons.parent().unwrap().join("driver.vrresources");
        let table: BTreeMap<_, _> = [own("Ready", "ready"), own("Standby", "off")].into();
        std::fs::write(resources, serde_json::json!({ "statusicons": { "HMD": table } }).to_string()).unwrap();
        let install = SteamVrInstall::from_locations(Some(dir.join("SteamVR")), &[]);
        let request = |icons: &BTreeMap<String, String>| IconRequest {
            driver: Some("htc".into()),
            key: None,
            kind: IconKind::Headset,
            state: IconState::Standby,
            named: named_icons(IconState::Standby, icons),
            own: None,
        };
        let found = install.find_icon(&request(&[own("Ready", "ready"), own("Standby", "standby")].into())).unwrap();
        assert!(found.path.ends_with("headset_status_off.png") && found.state == IconState::Standby, "{found:?}");
        let found = install.find_icon(&request(&quest)).unwrap();
        assert!(found.path.ends_with("quest_ready.png"), "the table is about another device: {found:?}");
        // The name of a larger picture finds the ordinary one of a pack.
        std::fs::write(icons.join("sense_ready.png"), b"x").unwrap();
        assert!(existing_png(&install.files, &icons.join("sense_ready@2x.png")).unwrap().ends_with("sense_ready.png"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// What the choices of ALVR's settings find in the SteamVR on this PC:
    /// `cargo test -p openvrx-assets --lib icons_alvr_names -- --ignored --nocapture`
    #[test]
    #[ignore = "looks at the SteamVR on this PC"]
    fn icons_alvr_names() {
        let install = SteamVrInstall::discover(None);
        let (headset, left, right, tracker) = (IconKind::Headset, IconKind::LeftController, IconKind::RightController, IconKind::Tracker);
        for (kind, base) in [
            (headset, "{oculus}/icons/quest_headset"),
            (headset, "{oculus}/icons/rifts_headset"),
            (headset, "{vrlink}/icons/headset_pico4"),
            (headset, "{htc}/icons/vive_headset"),
            (left, "{oculus}/icons/rifts_left_controller"),
            (right, "{oculus}/icons/rifts_right_controller"),
            (left, "{vrlink}/icons/left_pico4"),
            (right, "{vrlink}/icons/right_pico4"),
            (left, "{indexcontroller}/icons/left_controller_status"),
            (right, "{indexcontroller}/icons/right_controller_status"),
            (left, "{alvr_server}/icons/left_controller_status"),
            (left, "{vrlink}/icons/left_handtracking"),
            (right, "{htc}/icons/controller"),
            (tracker, "{htc}/icons/tracker"),
        ] {
            let ends = ["Off:off.png", "Searching:searching.gif", "SearchingAlert:searching_alert.gif", "Ready:ready.png", "ReadyAlert:ready_alert.png"];
            let more = ["AlertLow:ready_low.png", "Standby:standby.png", "StandbyAlert:standby_alert.gif"];
            let named: BTreeMap<String, String> = ends.into_iter().chain(more).filter_map(|end| end.split_once(':'))
                .map(|(state, end)| (format!("Prop_NamedIconPathDevice{state}_String"), format!("{base}_{end}")))
                .collect();
            let driver = split_driver_prefix(base).0.map(str::to_owned);
            println!("{base}");
            for state in IconState::ALL {
                let request = IconRequest { driver: driver.clone(), key: None, kind, state, named: named_icons(state, &named), own: None };
                let found = install.find_icon(&request).map(|f| format!("{} from {}", f.path.file_name().unwrap_or_default().to_string_lossy(), f.origin));
                println!("    {state:?}: {}", found.unwrap_or_else(|| "nothing".into()));
            }
        }
    }
}
