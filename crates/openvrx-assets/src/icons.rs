//! Device status icons.
//!
//! SteamVR picks a device's status icon from the `Prop_NamedIconPathDevice*`
//! properties its driver sets, which usually come from the driver's
//! `driver.vrresources` table.  We follow the same chain:
//!
//! 1. the driver's table, under the device's icon key (a model number such
//!    as `Vive 2.0`, or `HMD`, `LeftController`, `Tracker`, ...), then under
//!    the generic keys for its kind;
//! 2. the driver's `icons` folder by file-naming convention (PSVR2, PICO
//!    and others ship icons without a table);
//! 3. SteamVR's own generic icons (`resources/icons`).
//!
//! The animated `searching` GIFs are not decoded: the UI blinks the
//! matching still icon instead.  `_2x`/`@2x` variants are preferred, except
//! at the size the ordinary file was drawn for.

use std::path::{Path, PathBuf};

use crate::steamvr::SteamVrInstall;

/// What kind of device an icon is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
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
    variants(&png).into_iter().find(|p| files.is_file(p))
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
        let mut state = Some(req.state);
        while let Some(s) = state {
            if let Some(found) = self.find_icon_exact(req, s) {
                return Some(found);
            }
            state = s.fallback();
        }
        None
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
}
