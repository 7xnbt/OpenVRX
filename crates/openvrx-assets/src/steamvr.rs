//! Locating SteamVR and its drivers on disk.
//!
//! SteamVR records where it is installed, and which drivers live outside its
//! own `drivers` folder, in `%LOCALAPPDATA%\openvr\openvrpaths.vrpath`, or in
//! `~/.config/openvr/openvrpaths.vrpath` on Linux (and in a folder of its own
//! when Steam is a Flatpak or a Snap).  Every driver folder has a `driver.vrdrivermanifest` (whose `name` is the token
//! used in `{name}` resource paths) and usually a `resources` folder with
//! `icons`, `rendermodels` and a `driver.vrresources` status icon table.
//!
//! Only read access is needed; nothing is ever written.

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};

use std::sync::Arc;

use crate::json;
use crate::pack::{ArtPack, Files};

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
pub use linux::{outside, registration_files};

/// One driver's resources.
#[derive(Debug, Clone, PartialEq)]
pub struct DriverResources {
    /// Driver name from its manifest (the `{name}` resource token).
    pub name: String,
    /// The driver folder (holding `driver.vrdrivermanifest`).
    pub root: PathBuf,
    /// Ships with SteamVR (under its `drivers` folder).
    pub builtin: bool,
    /// `statusicons` table of `driver.vrresources`: key (`HMD`,
    /// `LeftController`, a model number, ...) to property name to path.
    pub status_icons: BTreeMap<String, BTreeMap<String, String>>,
    /// Why `driver.vrresources` could not be read, if it exists but failed.
    pub resources_error: Option<String>,
}

impl DriverResources {
    /// The driver's `resources` folder.
    pub fn resources(&self) -> PathBuf {
        self.root.join("resources")
    }

    /// Read a driver folder.  Returns `None` when it has no manifest.
    pub fn load(root: &Path, builtin: bool) -> Option<DriverResources> {
        let manifest = root.join("driver.vrdrivermanifest");
        if !manifest.is_file() {
            return None;
        }
        let folder_name = root
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let name = json::read(&manifest)
            .ok()
            .and_then(|v| v.get("name").and_then(|n| n.as_str()).map(str::to_owned))
            .filter(|n| !n.trim().is_empty())
            .unwrap_or(folder_name);
        let mut status_icons = BTreeMap::new();
        let mut resources_error = None;
        let res = root.join("resources").join("driver.vrresources");
        if res.is_file() {
            match json::read(&res) {
                Ok(v) => {
                    if let Some(table) = v.get("statusicons").and_then(|t| t.as_object()) {
                        for (key, props) in table {
                            let Some(props) = props.as_object() else {
                                continue;
                            };
                            let map: BTreeMap<String, String> = props
                                .iter()
                                .filter_map(|(k, v)| v.as_str().map(|s| (k.clone(), s.to_owned())))
                                .collect();
                            status_icons.insert(key.clone(), map);
                        }
                    }
                }
                Err(e) => resources_error = Some(e.to_string()),
            }
        }
        Some(DriverResources {
            name,
            root: root.to_path_buf(),
            builtin,
            status_icons,
            resources_error,
        })
    }
}

/// The SteamVR runtime plus every driver it knows about.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SteamVrInstall {
    /// The SteamVR runtime folder, if found.
    pub runtime: Option<PathBuf>,
    /// Drivers: SteamVR's own first, then external ones, without duplicates.
    pub drivers: Vec<DriverResources>,
    /// Where the information came from (for diagnostics).
    pub sources: Vec<String>,
    /// Where icons and models are read from: the disk, or an art pack.
    pub files: Files,
}

/// The file in which SteamVR keeps track of folders.
fn openvrpaths_file() -> Option<PathBuf> {
    #[cfg(target_os = "linux")]
    return registration_files().into_iter().find(|file| file.is_file());
    #[cfg(not(target_os = "linux"))]
    Some(PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join("openvr").join("openvrpaths.vrpath"))
}

/// A folder that this file names.
fn named_folder(path: &str) -> PathBuf {
    #[cfg(target_os = "linux")]
    return outside(PathBuf::from(path));
    #[cfg(not(target_os = "linux"))]
    PathBuf::from(path)
}

/// One of the user's folders: what the variable says, else `usual` in the home
/// folder.
#[cfg(target_os = "linux")]
pub(crate) fn xdg_folder(variable: &str, usual: &str) -> Option<PathBuf> {
    let whole = |name: &str| std::env::var_os(name).map(PathBuf::from).filter(|folder| folder.is_absolute());
    whole(variable).or_else(|| Some(whole("HOME")?.join(usual)))
}

/// The default Steam library location of SteamVR.
#[cfg(not(target_os = "linux"))]
fn default_runtime_candidates(steam_hint: Option<&Path>) -> Vec<PathBuf> {
    let mut v = Vec::new();
    if let Some(steam) = steam_hint {
        v.push(steam.join("steamapps").join("common").join("SteamVR"));
    }
    v.push(PathBuf::from(r"C:\Program Files (x86)\Steam\steamapps\common\SteamVR"));
    v
}

#[cfg(target_os = "linux")]
use linux::runtime_candidates as default_runtime_candidates;

/// Where SteamVR itself is installed, if it is.
pub fn real_steamvr_folder(steam_hint: Option<&Path>) -> Option<PathBuf> {
    let listed = openvrpaths_file().and_then(|file| json::read(&file).ok()).map(|v| {
        v.get("runtime")
            .and_then(|a| a.as_array())
            .map(|a| a.iter().filter_map(|x| x.as_str()).map(named_folder).collect::<Vec<_>>())
            .unwrap_or_default()
    });
    listed.unwrap_or_default().into_iter().chain(default_runtime_candidates(steam_hint)).find(|p| looks_like_steamvr(p))
}

fn looks_like_steamvr(p: &Path) -> bool {
    p.join("resources").join("icons").is_dir() || p.join("drivers").join("lighthouse").is_dir()
}

/// Case- and separator-insensitive identity of a folder.
fn path_key(p: &Path) -> String {
    let s = p.to_string_lossy().replace('\\', "/");
    let s = s.trim_end_matches('/');
    if cfg!(windows) {
        s.to_lowercase()
    } else {
        s.to_owned()
    }
}

impl SteamVrInstall {
    /// Find SteamVR through `openvrpaths.vrpath`, then the default Steam
    /// locations.  `steam_hint` is the Steam folder if the caller knows it
    /// (for example from the registry).
    pub fn discover(steam_hint: Option<&Path>) -> SteamVrInstall {
        let mut sources = Vec::new();
        let mut runtime = None;
        let mut external = Vec::new();
        if let Some(file) = openvrpaths_file() {
            match json::read(&file) {
                Ok(v) => {
                    sources.push(file.display().to_string());
                    let list = |key: &str| -> Vec<PathBuf> {
                        v.get(key)
                            .and_then(|a| a.as_array())
                            .map(|a| {
                                a.iter()
                                    .filter_map(|x| x.as_str())
                                    .map(named_folder)
                                    .collect()
                            })
                            .unwrap_or_default()
                    };
                    runtime = list("runtime").into_iter().find(|p| looks_like_steamvr(p));
                    external = list("external_drivers");
                }
                Err(e) => tracing::debug!("openvrpaths not read: {e}"),
            }
        }
        if runtime.is_none() {
            runtime = default_runtime_candidates(steam_hint)
                .into_iter()
                .find(|p| looks_like_steamvr(p));
            if let Some(r) = &runtime {
                sources.push(format!("default location {}", r.display()));
            }
        }
        // OpenVRX's own copy of SteamVR's drivers stands in for SteamVR.
        if let Some(copy) = crate::own_steamvr::usable() {
            sources.push(format!("OpenVRX's copy of SteamVR's drivers {}", copy.display()));
            runtime = Some(copy);
        }
        let mut install = SteamVrInstall::from_locations(runtime, &external);
        install.sources.splice(0..0, sources);
        install
    }

    /// Build from a known runtime folder and external driver folders.
    pub fn from_locations(runtime: Option<PathBuf>, external: &[PathBuf]) -> SteamVrInstall {
        let mut seen = HashSet::new();
        let mut drivers = Vec::new();
        if let Some(rt) = &runtime {
            if let Ok(entries) = std::fs::read_dir(rt.join("drivers")) {
                let mut dirs: Vec<PathBuf> = entries
                    .flatten()
                    .map(|e| e.path())
                    .filter(|p| p.is_dir())
                    .collect();
                dirs.sort();
                for d in dirs {
                    if seen.insert(path_key(&d)) {
                        if let Some(r) = DriverResources::load(&d, true) {
                            drivers.push(r);
                        }
                    }
                }
            }
        }
        for d in external {
            if seen.insert(path_key(d)) {
                if let Some(r) = DriverResources::load(d, false) {
                    // Two registrations of different folders can still carry
                    // the same driver name; keep the first.
                    if !drivers.iter().any(|x: &DriverResources| {
                        x.name.eq_ignore_ascii_case(&r.name)
                            && path_key(&x.root) == path_key(&r.root)
                    }) {
                        drivers.push(r);
                    }
                }
            }
        }
        SteamVrInstall {
            runtime,
            drivers,
            sources: Vec::new(),
            files: Files::Disk,
        }
    }

    /// An install backed by an art pack instead of a live SteamVR folder, so
    /// OpenVRX shows every device with no SteamVR present.
    pub fn from_pack(pack: Arc<ArtPack>) -> SteamVrInstall {
        SteamVrInstall {
            runtime: Some(ArtPack::runtime()),
            drivers: pack.drivers(),
            sources: vec![format!("art pack {}", pack.path().display())],
            files: Files::Pack(pack),
        }
    }

    /// Add what `live` has and this install hasn't: the drivers installed on
    /// this PC after a pack was made keep their own icons and models, which
    /// are read from their folders as SteamVR does.
    pub fn with_live(mut self, live: SteamVrInstall) -> SteamVrInstall {
        let known = |name: &str, drivers: &[DriverResources]| drivers.iter().any(|d| d.name.eq_ignore_ascii_case(name));
        let added: Vec<DriverResources> = live.drivers.into_iter().filter(|d| !known(&d.name, &self.drivers)).collect();
        if !added.is_empty() {
            let names: Vec<&str> = added.iter().map(|d| d.name.as_str()).collect();
            tracing::info!(drivers = ?names, "device art of drivers on this PC that the pack doesn't have");
        }
        self.drivers.extend(added);
        self.sources.extend(live.sources);
        self
    }

    /// Add the drivers in these folders, each in a folder of its own, that
    /// aren't known yet: OpenVRX's own, which SteamVR doesn't list.
    pub fn with_driver_folders(mut self, parents: &[PathBuf]) -> SteamVrInstall {
        for parent in parents {
            let Ok(entries) = std::fs::read_dir(parent) else { continue };
            let mut folders: Vec<PathBuf> = entries.flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect();
            folders.sort();
            for folder in folders {
                let Some(driver) = DriverResources::load(&folder, false) else { continue };
                if self.driver(&driver.name).is_none() {
                    tracing::info!(driver = %driver.name, folder = %folder.display(), "device art of a driver installed for OpenVRX");
                    self.drivers.push(driver);
                }
            }
        }
        self
    }

    /// A driver by its manifest name (case-insensitive).
    pub fn driver(&self, name: &str) -> Option<&DriverResources> {
        self.drivers
            .iter()
            .find(|d| d.name.eq_ignore_ascii_case(name))
    }

    /// SteamVR's own `resources` folder.
    pub fn runtime_resources(&self) -> Option<PathBuf> {
        self.runtime.as_ref().map(|r| r.join("resources"))
    }

    /// Resolve a resource path such as `{htc}/icons/headset_status_ready.png`
    /// to a file.  Paths without a `{driver}` prefix are taken relative to
    /// `current`'s resources folder (or used as-is when absolute).
    pub fn resolve(&self, path: &str, current: Option<&str>) -> Option<PathBuf> {
        let path = path.trim();
        if path.is_empty() {
            return None;
        }
        if let Some(rest) = path.strip_prefix('{') {
            let (name, tail) = rest.split_once('}')?;
            let tail = tail.trim_start_matches(['/', '\\']);
            // Only Windows takes both kinds of slashes.
            #[cfg(not(windows))]
            let tail = &tail.replace('\\', "/");
            let base = match name.to_ascii_lowercase().as_str() {
                "system" | "steamvr" => self.runtime_resources()?,
                _ => self.driver(name)?.resources(),
            };
            return Some(base.join(tail));
        }
        let p = Path::new(path);
        if p.is_absolute() {
            return Some(p.to_path_buf());
        }
        current
            .and_then(|c| self.driver(c))
            .map(|d| d.resources().join(p))
    }

    /// Find a render model folder.  `name` may carry a `{driver}` prefix (as
    /// in `Prop_RenderModelName_String`); that driver is searched first, then
    /// SteamVR's own models, then every other driver.
    ///
    /// Drivers also name a model by its folder: `{vrlink}/rendermodels/x`,
    /// or a full path.  Both are found as SteamVR finds them.
    pub fn find_render_model(&self, name: &str) -> Option<(PathBuf, String)> {
        let (driver, rest) = split_driver_prefix(name);
        if rest.is_empty() || rest.contains("..") {
            return None;
        }
        if rest.contains(['/', '\\']) {
            let folder = match driver {
                Some(driver) => self.resolve(&format!("{{{driver}}}/{rest}"), None)?,
                None => PathBuf::from(rest),
            };
            let folder = PathBuf::from(folder.to_string_lossy().trim_end_matches(['/', '\\']));
            let bare = folder.file_name()?.to_string_lossy().into_owned();
            if self.files.has_model(&folder, &bare) {
                return Some((folder, bare));
            }
            // Only the last part may still be a known model's name.
            return self.find_render_model(&match driver {
                Some(driver) => format!("{{{driver}}}{bare}"),
                None => bare,
            });
        }
        let bare = rest;
        let mut candidates = Vec::new();
        if let Some(d) = driver.and_then(|d| self.driver(d)) {
            candidates.push(d.resources().join("rendermodels").join(bare));
        }
        if let Some(r) = self.runtime_resources() {
            candidates.push(r.join("rendermodels").join(bare));
        }
        for d in &self.drivers {
            candidates.push(d.resources().join("rendermodels").join(bare));
        }
        candidates
            .into_iter()
            .find(|c| self.files.has_model(c, bare))
            .map(|c| (c, bare.to_owned()))
    }

    /// Every render model available: `(source, name)` where source is
    /// `steamvr` or a driver name.
    pub fn render_models(&self) -> Vec<(String, String)> {
        let mut out = Vec::new();
        let files = &self.files;
        let mut scan = |source: &str, dir: PathBuf| {
            let mut names = match files {
                Files::Pack(pack) if files.is_packed(&dir) => pack.models_in(&dir),
                _ => std::fs::read_dir(&dir)
                    .map(|entries| {
                        entries
                            .flatten()
                            .filter(|e| has_obj(&e.path()))
                            .map(|e| e.file_name().to_string_lossy().into_owned())
                            .collect::<Vec<String>>()
                    })
                    .unwrap_or_default(),
            };
            names.sort();
            out.extend(names.into_iter().map(|n| (source.to_owned(), n)));
        };
        if let Some(r) = self.runtime_resources() {
            scan("steamvr", r.join("rendermodels"));
        }
        for d in &self.drivers {
            scan(&d.name, d.resources().join("rendermodels"));
        }
        out
    }
}

/// Split `{driver}name` into `(Some("driver"), "name")`.
pub fn split_driver_prefix(name: &str) -> (Option<&str>, &str) {
    let name = name.trim();
    if let Some(rest) = name.strip_prefix('{') {
        if let Some((d, bare)) = rest.split_once('}') {
            return (Some(d), bare.trim_start_matches(['/', '\\']));
        }
    }
    (None, name)
}

pub(crate) fn has_obj(dir: &Path) -> bool {
    std::fs::read_dir(dir)
        .map(|it| {
            it.flatten().any(|e| {
                e.path()
                    .extension()
                    .is_some_and(|x| x.eq_ignore_ascii_case("obj"))
            })
        })
        .unwrap_or(false)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    #[test]
    fn drivers_installed_for_openvrx_have_their_art() {
        let root = std::env::temp_dir().join(format!("openvrx-assets-own-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let install = fake_install(&root);
        let own = root.join("client").join("drivers");
        let mine = own.join("mine");
        std::fs::create_dir_all(&mine).unwrap();
        std::fs::write(mine.join("driver.vrdrivermanifest"), r#"{ "name": "mine" }"#).unwrap();
        // A copy of a known driver doesn't hide the one that is registered.
        let again = own.join("htc-copy");
        std::fs::create_dir_all(&again).unwrap();
        std::fs::write(again.join("driver.vrdrivermanifest"), r#"{ "name": "htc" }"#).unwrap();
        let known = install.drivers.len();
        let htc = install.driver("htc").unwrap().root.clone();
        let install = install.with_driver_folders(&[root.join("missing"), own]);
        assert_eq!(install.drivers.len(), known + 1);
        assert_eq!(install.driver("mine").unwrap().root, mine);
        assert_eq!(install.driver("htc").unwrap().root, htc);
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// A fake SteamVR install in a temp folder.
    pub(crate) fn fake_install(root: &Path) -> SteamVrInstall {
        let rt = root.join("SteamVR");
        let htc = rt.join("drivers").join("htc");
        std::fs::create_dir_all(htc.join("resources").join("icons")).unwrap();
        std::fs::create_dir_all(rt.join("resources").join("icons")).unwrap();
        std::fs::write(
            htc.join("driver.vrdrivermanifest"),
            r#"{ "name" : "htc", }"#,
        )
        .unwrap();
        std::fs::write(
            htc.join("resources").join("driver.vrresources"),
            r#"{ "jsonid" : "vrresources", "statusicons" : { "HMD" : {
                "Prop_NamedIconPathDeviceReady_String" : "{htc}/icons/headset_status_ready.png",
                "Prop_NamedIconPathDeviceSearching_String" : "{htc}/icons/headset_status_searching.gif",
                "Prop_NamedIconPathDeviceAlertLow_String" : "", }, }, }"#,
        )
        .unwrap();
        let ext = root.join("ext").join("psvr2");
        std::fs::create_dir_all(
            ext.join("resources")
                .join("rendermodels")
                .join("sense_left"),
        )
        .unwrap();
        std::fs::write(
            ext.join("driver.vrdrivermanifest"),
            r#"{ "name": "playstation_vr2" }"#,
        )
        .unwrap();
        std::fs::write(
            ext.join("resources")
                .join("rendermodels")
                .join("sense_left")
                .join("sense_left.obj"),
            "v 0 0 0\n",
        )
        .unwrap();
        // Registered twice with different spelling: must appear once.
        let ext_upper = PathBuf::from(ext.to_string_lossy().to_uppercase());
        let externals = if cfg!(windows) {
            vec![ext.clone(), ext_upper]
        } else {
            vec![ext.clone()]
        };
        SteamVrInstall::from_locations(Some(rt), &externals)
    }

    #[test]
    fn finds_drivers_resolves_paths_and_models() {
        let dir =
            std::env::temp_dir().join(format!("openvrx-assets-steamvr-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let install = fake_install(&dir);
        assert_eq!(install.drivers.len(), 2, "{:?}", install.drivers);
        let htc = install.driver("HTC").unwrap();
        assert!(htc.builtin);
        assert_eq!(
            htc.status_icons["HMD"]["Prop_NamedIconPathDeviceReady_String"],
            "{htc}/icons/headset_status_ready.png"
        );
        let p = install
            .resolve("{htc}/icons/headset_status_ready.png", None)
            .unwrap();
        assert!(p.ends_with(
            Path::new("htc")
                .join("resources")
                .join("icons")
                .join("headset_status_ready.png")
        ));
        assert!(install.resolve("{nope}/x.png", None).is_none());
        let (folder, bare) = install
            .find_render_model("{playstation_vr2}sense_left")
            .unwrap();
        assert_eq!(bare, "sense_left");
        assert!(folder.ends_with("sense_left"));
        assert!(install.find_render_model("sense_left").is_some());
        // Drivers also name the folder of a model, as SteamVR's own drivers do.
        let by_folder = install.find_render_model("{playstation_vr2}/rendermodels/sense_left").unwrap();
        assert_eq!((by_folder.0.clone(), by_folder.1.as_str()), (folder.clone(), "sense_left"));
        let full = folder.to_string_lossy().into_owned();
        assert_eq!(install.find_render_model(&full).map(|f| f.1), Some("sense_left".to_owned()));
        assert!(install.find_render_model("{playstation_vr2}/rendermodels/nothing_here").is_none());
        assert!(install.find_render_model("../escape").is_none());
        assert_eq!(
            install.render_models(),
            vec![("playstation_vr2".to_owned(), "sense_left".to_owned())]
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn splits_driver_prefixes() {
        assert_eq!(
            split_driver_prefix("{indexcontroller}valve_controller_knu_1_0_left"),
            (Some("indexcontroller"), "valve_controller_knu_1_0_left")
        );
        assert_eq!(split_driver_prefix("generic_hmd"), (None, "generic_hmd"));
        assert_eq!(split_driver_prefix("{vrlink}/rendermodels/x"), (Some("vrlink"), "rendermodels/x"));
    }
}
