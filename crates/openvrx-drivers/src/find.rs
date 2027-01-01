//! Finding the drivers that are installed on this PC.
//!
//! SteamVR's own drivers are in the `drivers` folder of its installation.
//! Others register a folder of theirs in `openvrpaths.vrpath`.  OpenVRX loads
//! both from where they are, and copies nothing.  A third place, a folder of
//! OpenVRX's own, is for drivers that SteamVR shouldn't see; so is the
//! `drivers` folder of OpenVRX's runtime folder, where installers put their
//! driver while OpenVRX acts as SteamVR.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use openvrx_assets::{json, SteamVrInstall};
use serde_json::Value;

#[cfg(not(windows))]
mod linux;
#[cfg(windows)]
mod windows;

#[cfg(not(windows))]
pub use linux::program_folders;
#[cfg(not(windows))]
use linux::{library_name, named_folder, path_key, registrations, BIN};
#[cfg(windows)]
pub use windows::program_folders;
#[cfg(windows)]
use windows::{library_name, named_folder, path_key, registrations, BIN};

/// The file that makes a folder a driver.
const MANIFEST: &str = "driver.vrdrivermanifest";

/// Where drivers may be.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DriverPlaces {
    /// SteamVR's folder, the one with `bin` and `drivers` in it.
    pub steamvr: Option<PathBuf>,
    /// Folders of drivers that registered with SteamVR, in its order.
    pub external: Vec<PathBuf>,
    /// Folders in which every folder is a driver for OpenVRX only.
    pub own: Vec<PathBuf>,
    /// SteamVR's settings folder, with `steamvr.vrsettings` and a folder for
    /// each driver.  It's only ever read.
    pub steamvr_config: Option<PathBuf>,
}

impl DriverPlaces {
    /// Look where SteamVR keeps track of these things.  Without SteamVR
    /// only OpenVRX's own folder remains.
    pub fn discover() -> Self {
        let mut places = Self {
            steamvr: SteamVrInstall::discover(None).runtime,
            own: vec![openvrx_core::logging::driver_dir(), openvrx_core::logging::client_driver_dir()],
            ..Self::default()
        };
        let Some(file) = registrations() else {
            return places;
        };
        if !file.is_file() {
            return places;
        }
        match json::read(&file) {
            Ok(paths) => {
                places.external = path_list(&paths, "external_drivers");
                places.steamvr_config = path_list(&paths, "config").into_iter().find(|path| path.is_dir());
            }
            Err(error) => tracing::warn!(%error, "the drivers registered with SteamVR can't be read"),
        }
        places
    }

    /// The folder with SteamVR's own programs and libraries, which some
    /// drivers use too.
    pub(crate) fn steamvr_programs(&self) -> Option<PathBuf> {
        self.steamvr.as_ref().map(|path| path.join("bin").join(BIN))
    }
}

fn path_list(paths: &Value, key: &str) -> Vec<PathBuf> {
    paths.get(key).and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str).map(named_folder).collect()
}

/// Who installed a driver.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DriverSource {
    /// It came with SteamVR.
    SteamVr,
    /// Another program registered it with SteamVR.
    External,
    /// It's in OpenVRX's own folder.
    Own,
}

/// What a driver says about itself in `driver.vrdrivermanifest`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DriverManifest {
    /// It wants to run whatever headset is connected.
    pub always_activate: bool,
    /// It has only icons, models and settings, and nothing to load.
    pub resource_only: bool,
    /// USB ids of the headsets it's for, such as `28DE.2000`, `2833.*` or
    /// `*.*`.
    pub hmd_presence: Vec<String>,
    /// USB ids of other hardware it's for.
    pub other_presence: Vec<String>,
    /// It sends another driver's picture to the headset, as a wireless
    /// adapter does.
    pub redirects_display: bool,
    /// Whether SteamVR offers a switch for it.
    pub show_enable_in_settings: bool,
}

impl Default for DriverManifest {
    fn default() -> Self {
        Self {
            always_activate: false,
            resource_only: false,
            hmd_presence: Vec::new(),
            other_presence: Vec::new(),
            redirects_display: false,
            show_enable_in_settings: true,
        }
    }
}

impl DriverManifest {
    /// Read the manifest of the driver in `root`, and its name.  Everything
    /// in it is optional; a driver without a name is called like its folder.
    fn read(root: &Path) -> Result<(String, Self), String> {
        let value = json::read(&root.join(MANIFEST)).map_err(|e| e.to_string())?;
        if !value.is_object() {
            return Err("it isn't a JSON object".into());
        }
        let flag = |key: &str, default: bool| value.get(key).and_then(Value::as_bool).unwrap_or(default);
        let texts = |key: &str| -> Vec<String> {
            value.get(key).and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str).map(str::to_owned).collect()
        };
        let name = value.get("name").and_then(Value::as_str).map(str::trim).filter(|name| !name.is_empty()).map(str::to_owned);
        let name = name.or_else(|| root.file_name().map(|name| name.to_string_lossy().into_owned())).unwrap_or_default();
        if name.is_empty() || name.contains(['/', '\\', ':', '\0']) || name.contains("..") {
            return Err(format!("`{name}` can't be the name of a driver"));
        }
        let manifest = Self {
            always_activate: flag("alwaysActivate", false),
            resource_only: flag("resourceOnly", false),
            hmd_presence: texts("hmd_presence"),
            other_presence: texts("other_presence"),
            redirects_display: flag("redirectsDisplay", false),
            show_enable_in_settings: flag("showEnableInSettings", true),
        };
        Ok((name, manifest))
    }
}

/// A driver's folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstalledDriver {
    /// Its name, from the manifest.  Settings, resources and libraries are
    /// named after it.
    pub name: String,
    /// The folder with the manifest.
    pub root: PathBuf,
    /// What it says about itself.
    pub manifest: DriverManifest,
    /// Who installed it.
    pub source: DriverSource,
}

impl InstalledDriver {
    /// Read a driver's folder.  `None` if there is no manifest in it;
    /// an error text if there is one that can't be used.
    pub fn read(root: &Path, source: DriverSource) -> Option<Result<Self, String>> {
        if !root.join(MANIFEST).is_file() {
            return None;
        }
        // Windows only loads what a library needs from next to it when it's
        // told the whole path.  This fails for no path but an empty one.
        let whole = std::path::absolute(root).unwrap_or_else(|_| root.to_path_buf());
        Some(DriverManifest::read(root).map(|(name, manifest)| Self { name, root: whole, manifest, source }))
    }

    /// The library with the driver's code.
    pub fn library(&self) -> PathBuf {
        self.root.join("bin").join(BIN).join(library_name(&self.name))
    }

    /// The folder with its icons, models and input profiles.
    pub fn resources(&self) -> PathBuf {
        self.root.join("resources")
    }

    /// The section with its settings.
    pub fn settings_section(&self) -> String {
        format!("driver_{}", self.name)
    }
}

/// Every installed driver, in the order in which SteamVR looks for them,
/// after the ones in OpenVRX's own folder.  Of two with the same name only
/// the first counts, as in SteamVR.
pub fn find_drivers(places: &DriverPlaces) -> Vec<InstalledDriver> {
    let mut candidates: Vec<(PathBuf, DriverSource)> = Vec::new();
    for folder in &places.own {
        candidates.extend(folders_in(folder).into_iter().map(|path| (path, DriverSource::Own)));
    }
    if let Some(steamvr) = &places.steamvr {
        candidates.extend(folders_in(&steamvr.join("drivers")).into_iter().map(|path| (path, DriverSource::SteamVr)));
    }
    candidates.extend(places.external.iter().map(|path| (path.clone(), DriverSource::External)));

    let mut found: Vec<InstalledDriver> = Vec::new();
    let mut seen = HashSet::new();
    for (root, source) in candidates {
        // Programs tend to register their folder twice, spelled differently.
        if !seen.insert(path_key(&root)) {
            continue;
        }
        let driver = match InstalledDriver::read(&root, source) {
            Some(Ok(driver)) => driver,
            Some(Err(problem)) => {
                tracing::warn!(folder = %root.display(), problem, "a driver is left out because its manifest can't be used");
                continue;
            }
            None => {
                if source == DriverSource::External {
                    tracing::debug!(folder = %root.display(), "a folder registered as a driver isn't one");
                }
                continue;
            }
        };
        if let Some(first) = found.iter().find(|other| other.name.eq_ignore_ascii_case(&driver.name)) {
            let (name, second, first) = (&driver.name, root.display(), first.root.display());
            tracing::info!(name, %second, %first, "a driver is left out because there is another one of that name");
            continue;
        }
        found.push(driver);
    }
    found
}

/// How deep below a place drivers are looked for: `Program Files\ALVR\
/// steamvr\alvr_server` is three folders down.
pub const SEARCH_DEPTH: usize = 4;

/// Look for drivers in `places`, up to [`SEARCH_DEPTH`] folders down: every
/// folder with a `driver.vrdrivermanifest` that names a driver OpenVRX can
/// load.  Nothing below a driver's folder, nor `skip` (SteamVR, OpenVRX's
/// copy of it), is looked at.  Takes a moment: call it off the way.
pub fn search(places: &[PathBuf], skip: &[PathBuf]) -> Vec<PathBuf> {
    let skip: HashSet<String> = skip.iter().map(|path| path_key(path)).collect();
    let mut found = Vec::new();
    let mut seen = HashSet::new();
    for place in places {
        look_in(place, SEARCH_DEPTH, &skip, &mut seen, &mut found);
    }
    found
}

fn look_in(folder: &Path, depth: usize, skip: &HashSet<String>, seen: &mut HashSet<String>, found: &mut Vec<PathBuf>) {
    let key = path_key(folder);
    if skip.contains(&key) || !seen.insert(key) {
        return;
    }
    if folder.join(MANIFEST).is_file() {
        // Folders with a manifest that isn't a usable driver are passed by.
        if matches!(InstalledDriver::read(folder, DriverSource::External), Some(Ok(driver)) if driver.manifest.resource_only || driver.library().is_file()) {
            found.push(folder.to_owned());
        }
        return;
    }
    if depth == 0 {
        return;
    }
    for child in folders_in(folder) {
        // Windows' own and hidden folders hold no drivers, and some can't be
        // read.
        let name = child.file_name().map(|name| name.to_string_lossy().to_lowercase()).unwrap_or_default();
        if name.starts_with('.') || name.starts_with('$') || name == "windowsapps" || name == "windows defender" {
            continue;
        }
        look_in(&child, depth - 1, skip, seen, found);
    }
}

/// The folders in a folder, by name.  A place that doesn't exist has none.
fn folders_in(folder: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(folder) else {
        return Vec::new();
    };
    // The listing says already which entries are folders.  Asking for each one
    // again opens every file there is in `Program Files`.
    let is_folder = |entry: &std::fs::DirEntry| match entry.file_type() {
        Ok(kind) if kind.is_symlink() => entry.path().is_dir(),
        Ok(kind) => kind.is_dir(),
        Err(_) => false,
    };
    let mut folders: Vec<PathBuf> = entries.flatten().filter(is_folder).map(|entry| entry.path()).collect();
    folders.sort();
    folders
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::testing::TempFolder;

    /// Make a driver's folder with this manifest.
    pub fn install(folder: &Path, manifest: &str) -> PathBuf {
        std::fs::create_dir_all(folder).unwrap();
        std::fs::write(folder.join(MANIFEST), manifest).unwrap();
        folder.to_path_buf()
    }

    #[test]
    fn the_device_art_looks_in_the_same_own_folders() {
        let data = openvrx_core::logging::runtime_dir();
        let own = [openvrx_core::logging::driver_dir(), openvrx_core::logging::client_driver_dir()];
        assert_eq!(openvrx_assets::source::own_driver_folders(&data), own);
        assert!(DriverPlaces::discover().own.ends_with(&own));
    }

    #[test]
    fn a_real_manifest_is_understood() {
        let temp = TempFolder::new("manifest");
        let root = install(
            &temp.path().join("lighthouse"),
            r#"{
                "alwaysActivate": false, // a comment
                "name" : "lighthouse",
                "directory" : "",
                "resourceOnly" : false,
                "hmd_presence" : [ "28DE.2000", "C251.*", ]
            }"#,
        );
        let driver = InstalledDriver::read(&root, DriverSource::SteamVr).unwrap().unwrap();
        assert_eq!(driver.name, "lighthouse");
        assert_eq!(driver.manifest.hmd_presence, ["28DE.2000", "C251.*"]);
        assert!(!driver.manifest.resource_only && !driver.manifest.always_activate && driver.manifest.show_enable_in_settings);
        let library = if cfg!(windows) { "bin/win64/driver_lighthouse.dll" } else { "bin/linux64/driver_lighthouse.so" };
        assert_eq!(driver.library(), root.join(library));
        assert_eq!(driver.settings_section(), "driver_lighthouse");
    }

    #[test]
    fn everything_in_a_manifest_is_optional() {
        let temp = TempFolder::new("empty-manifest");
        let root = install(&temp.path().join("Beacon Thing"), "{}");
        let driver = InstalledDriver::read(&root, DriverSource::External).unwrap().unwrap();
        assert_eq!(driver.name, "Beacon Thing");
        let library = if cfg!(windows) { "driver_Beacon Thing.dll" } else { "driver_Beacon Thing.so" };
        assert_eq!(driver.library().file_name().unwrap(), library);
    }

    #[test]
    fn broken_manifests_are_left_out() {
        let temp = TempFolder::new("broken-manifests");
        install(&temp.path().join("drivers/a"), "{ \"name\": ");
        install(&temp.path().join("drivers/b"), "[]");
        install(&temp.path().join("drivers/c"), "{ \"name\": \"../../evil\" }");
        install(&temp.path().join("drivers/d"), "{ \"name\": \"good\" }");
        std::fs::create_dir_all(temp.path().join("drivers/no-manifest")).unwrap();
        let places = DriverPlaces { steamvr: Some(temp.path().to_path_buf()), ..DriverPlaces::default() };
        let names: Vec<String> = find_drivers(&places).into_iter().map(|d| d.name).collect();
        assert_eq!(names, ["good"]);
    }

    #[test]
    fn the_first_of_two_drivers_with_one_name_wins() {
        let temp = TempFolder::new("same-name");
        let first = install(&temp.path().join("steamvr/drivers/spacesync"), "{ \"name\": \"spacesync\" }");
        let second = install(&temp.path().join("elsewhere/one"), "{ \"name\": \"SpaceSync\" }");
        let third = install(&temp.path().join("elsewhere/two"), "{ \"name\": \"two\" }");
        // The same folder in another spelling.
        let again = if cfg!(windows) {
            PathBuf::from(third.to_string_lossy().to_uppercase().replace('\\', "/"))
        } else {
            PathBuf::from(format!("{}//", third.display()).replace("elsewhere/", "elsewhere/./"))
        };
        let places = DriverPlaces {
            steamvr: Some(temp.path().join("steamvr")),
            external: vec![second, third.clone(), again, temp.path().join("gone")],
            ..DriverPlaces::default()
        };
        let drivers = find_drivers(&places);
        assert_eq!(drivers.iter().map(|d| d.name.as_str()).collect::<Vec<_>>(), ["spacesync", "two"]);
        assert_eq!((&drivers[0].root, drivers[0].source), (&first, DriverSource::SteamVr));
        assert_eq!((&drivers[1].root, drivers[1].source), (&third, DriverSource::External));
    }

    #[test]
    fn drivers_that_nothing_registered_are_found_where_programs_are() {
        let temp = TempFolder::new("search");
        let programs = temp.path().join("Program Files");
        let deep = install(&programs.join("ALVR/steamvr/alvr_server"), "{ \"name\": \"alvr_server\" }");
        let library = deep.join("bin").join(BIN).join(library_name("alvr_server"));
        std::fs::create_dir_all(library.parent().unwrap()).unwrap();
        std::fs::write(library, "").unwrap();
        let art = install(&programs.join("Art/resources_only"), "{ \"name\": \"art\", \"resourceOnly\": true }");
        // No library: it can't be loaded.
        install(&programs.join("Broken/driver"), "{ \"name\": \"broken\" }");
        // Too deep.
        install(&programs.join("a/b/c/d/e"), "{ \"name\": \"deep\", \"resourceOnly\": true }");
        let steamvr = temp.path().join("SteamVR");
        install(&steamvr.join("drivers/lighthouse"), "{ \"name\": \"lighthouse\", \"resourceOnly\": true }");
        let found: Vec<String> = search(&[programs, temp.path().to_owned()], &[steamvr]).iter().map(|path| path_key(path)).collect();
        assert_eq!(found, [path_key(&deep), path_key(&art)]);
    }

    /// Somebody who keeps programs on another disk has links to them, and the
    /// listing of a folder doesn't say that such a link leads to a folder.
    #[test]
    fn a_link_to_a_folder_is_followed_and_a_file_is_no_folder() {
        let temp = TempFolder::new("links");
        let real = install(&temp.path().join("Other Disk/driver"), "{ \"name\": \"linked\", \"resourceOnly\": true }");
        let programs = temp.path().join("Programs");
        std::fs::create_dir_all(&programs).unwrap();
        std::fs::write(programs.join("readme.txt"), "").unwrap();
        #[cfg(windows)]
        {
            // A junction, which needs no rights.
            let made = std::process::Command::new("cmd.exe")
                .args(["/c", "mklink", "/J"])
                .args([programs.join("linked"), real])
                .stdout(std::process::Stdio::null())
                .status()
                .unwrap();
            assert!(made.success());
        }
        #[cfg(not(windows))]
        std::os::unix::fs::symlink(real, programs.join("linked")).unwrap();
        assert_eq!(folders_in(&programs), [programs.join("linked")]);
        assert_eq!(search(std::slice::from_ref(&programs), &[]), [programs.join("linked")]);
    }

    /// How long a search of this PC takes: `cargo test -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn search_this_pc() {
        let started = std::time::Instant::now();
        let found = search(&program_folders(), &[]);
        eprintln!("{:?} in {:?}", found, started.elapsed());
    }

    #[test]
    fn own_drivers_come_first() {
        let temp = TempFolder::new("own-first");
        install(&temp.path().join("steamvr/drivers/null"), "{ \"name\": \"null\" }");
        install(&temp.path().join("own/null"), "{ \"name\": \"null\" }");
        let places = DriverPlaces {
            steamvr: Some(temp.path().join("steamvr")),
            own: vec![temp.path().join("own")],
            ..DriverPlaces::default()
        };
        let drivers = find_drivers(&places);
        assert_eq!(drivers.len(), 1);
        assert_eq!(drivers[0].source, DriverSource::Own);
    }
}
