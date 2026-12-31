//! Starting an application so that it uses OpenVRX, whatever the PC's default
//! runtime is.
//!
//! The libraries that VR programs bring along look at a few environment
//! variables before they look for the default runtime:
//!
//! * OpenXR's loader takes the runtime whose manifest `XR_RUNTIME_JSON` names.
//!   In a program with administrator rights newer ones (1.0.34 and later)
//!   ignore it.
//! * `openvr_api.dll` takes the runtime in the folder `VR_OVERRIDE`.  With
//!   `VR_CONFIG_PATH` and `VR_LOG_PATH` it doesn't need SteamVR's own files
//!   at all.  It reads all three in the system's old character set and takes
//!   them for UTF-8, so only ASCII arrives as it was sent.
//!
//! A game from Steam may not want to run without Steam:
//! `SteamAPI_RestartAppIfNecessary` ends it and lets Steam start it again,
//! with Steam's environment instead of this one.  It doesn't do that when
//! `SteamAppId` is set, which is what Steam's documentation says about its
//! file `steam_appid.txt`, and what the code of fifteen versions of the
//! library (2015 to 2026) does for both.  Steam's copy protection can have
//! the same effect by other means.  Nothing is done about that, but it can be
//! recognised afterwards: [`Launched::restarted_by_steam`].

#[cfg(windows)]
mod ahead;
#[cfg(any(target_os = "linux", target_os = "macos"))]
mod linux;
#[cfg(windows)]
mod process;
#[cfg(windows)]
mod windows;

#[cfg(windows)]
pub use ahead::{open_ahead, open_ahead_of};
#[cfg(any(target_os = "linux", target_os = "macos"))]
use linux as system;
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub use linux::{open_ahead, open_ahead_of};
pub use system::Launched;
pub(crate) use system::{check, start, STEAM_STARTS_ITS_GAMES};
#[cfg(windows)]
use windows as system;

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use openvrx_ipc::session::AppApi;

use crate::MAX_KEY;

/// What OpenVRX's library in a program asks for its key
/// (`openvrx_client::identity::APP_KEY_VARIABLE`).
const APP_KEY: &str = "OPENVRX_APP_KEY";

/// Variables that would lead a program elsewhere, or that belong to another
/// game: OpenVRX may have been started by one.
const FOREIGN: [&str; 14] = [
    APP_KEY,
    "XR_RUNTIME_JSON",
    "VR_OVERRIDE",
    "VR_CONFIG_PATH",
    "VR_LOG_PATH",
    "VR_PATHREG_OVERRIDE",
    "STEAMVR_APPKEY",
    "SteamAppId",
    "SteamGameId",
    "SteamOverlayGameId",
    "SteamAppUser",
    "SteamClientLaunch",
    "SteamEnv",
    "SteamPath",
];

/// Where OpenVRX's own libraries are, for the applications that are to use
/// them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuntimeFiles {
    /// The OpenXR runtime's manifest (`*.json`).
    pub openxr_manifest: PathBuf,
    /// The folder of the OpenVR runtime, which has `bin\vrclient_x64.dll`,
    /// or `bin/linux64/vrclient.so` on Linux.
    pub openvr_folder: PathBuf,
    /// Folder that OpenVR programs are told to be the one for settings.
    pub config: PathBuf,
    /// Folder that OpenVR programs are told to be the one for logs.
    pub logs: PathBuf,
}

impl RuntimeFiles {
    /// OpenVR's library.
    pub(crate) fn openvr_library(&self) -> PathBuf {
        let bin = self.openvr_folder.join("bin");
        if cfg!(windows) { bin.join("vrclient_x64.dll") } else { bin.join("linux64").join("vrclient.so") }
    }
}

/// What is to be started.
#[derive(Debug)]
pub(crate) struct Order<'a> {
    pub key: &'a str,
    pub program: &'a Path,
    pub arguments: String,
    pub folder: &'a Path,
    /// The Steam app it belongs to, with that app's folder.
    pub steam: Option<(u32, &'a Path)>,
    /// The interfaces it is known to use; empty when nothing is known.
    pub apis: &'a [AppApi],
}

/// What the environment needs, once everything is there that is needed.
fn prepare(order: &Order, runtime: &RuntimeFiles, notes: &mut Vec<String>) -> Result<Vec<(&'static str, Option<OsString>)>, String> {
    if order.key.is_empty() || order.key.len() > MAX_KEY {
        return Err(format!("Its key has to have between 1 and {MAX_KEY} characters."));
    }
    if !order.program.is_file() {
        return Err(format!("Its program {} is missing.", order.program.display()));
    }
    if !order.folder.is_dir() {
        return Err(format!("The folder {} that it starts in is missing.", order.folder.display()));
    }
    changes(order, runtime, notes)
}

/// True when an application may use `api`, as far as anybody knows.
fn uses(apis: &[AppApi], api: AppApi) -> bool {
    apis.is_empty() || apis.contains(&api)
}

/// What has to be different in the application's environment.
fn changes(order: &Order, runtime: &RuntimeFiles, notes: &mut Vec<String>) -> Result<Vec<(&'static str, Option<OsString>)>, String> {
    let mut changes: Vec<(&str, Option<OsString>)> = FOREIGN.map(|name| (name, None)).to_vec();
    let mut set = |name: &'static str, value: OsString| changes.push((name, Some(value)));
    set(APP_KEY, order.key.into());
    if let Some((id, _)) = order.steam {
        for name in ["SteamAppId", "SteamGameId", "SteamOverlayGameId"] {
            set(name, id.to_string().into());
        }
    }

    let (has_openxr, has_openvr) = (runtime.openxr_manifest.is_file(), runtime.openvr_library().is_file());
    if has_openxr {
        let path = readable(&runtime.openxr_manifest).unwrap_or_else(|| {
            if uses(order.apis, AppApi::OpenXr) {
                notes.push(format!("Older OpenXR programs may not find {}, because of the letters in its path.", runtime.openxr_manifest.display()));
            }
            runtime.openxr_manifest.clone()
        });
        set("XR_RUNTIME_JSON", path.into());
    }
    if has_openvr {
        for (name, folder) in [("VR_OVERRIDE", &runtime.openvr_folder), ("VR_CONFIG_PATH", &runtime.config), ("VR_LOG_PATH", &runtime.logs)] {
            std::fs::create_dir_all(folder).map_err(|error| format!("OpenVRX's folder {} can't be made: {error}", folder.display()))?;
            match readable(folder) {
                Some(path) => set(name, path.into()),
                None if uses(order.apis, AppApi::OpenVr) => {
                    return Err(format!(
                        "OpenVR programs can't read the path {}. Install OpenVRX in a folder whose path has only English letters.",
                        folder.display()
                    ));
                }
                // It isn't an OpenVR program, so this is only a precaution.
                None => {}
            }
        }
    }

    let missing: Vec<&str> = [(AppApi::OpenVr, has_openvr, "OpenVR"), (AppApi::OpenXr, has_openxr, "OpenXR")]
        .into_iter()
        .filter(|(api, there, _)| !there && uses(order.apis, *api))
        .map(|(.., name)| name)
        .collect();
    let possible = if order.apis.is_empty() { 2 } else { order.apis.iter().filter(|api| **api != AppApi::Native).count() };
    if !missing.is_empty() {
        if missing.len() >= possible {
            return Err(format!("OpenVRX's own files for {} are missing. Install OpenVRX again.", missing.join(" and ")));
        }
        notes.push(format!("OpenVRX's own files for {} are missing. If it uses that interface, it runs on the PC's default runtime.", missing[0]));
    }
    Ok(changes)
}

/// A path in the form in which the libraries in programs read it from their
/// environment.  `None` when there is none.
fn readable(path: &Path) -> Option<PathBuf> {
    #[cfg(windows)]
    return windows::ascii(path);
    // They take it as it is, in UTF-8.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    path.to_str().map(PathBuf::from)
}

#[cfg(all(test, windows))]
mod tests {
    use super::windows::{ascii, refusal};
    use super::*;
    use std::io;
    use crate::testing::TempFolder;
    use openvrx_ipc::session::AppApi::{OpenVr, OpenXr};

    fn runtime(folder: &TempFolder) -> RuntimeFiles {
        RuntimeFiles {
            openxr_manifest: folder.write(r"runtime\openxr.json", "{}"),
            openvr_folder: folder.write(r"runtime\openvr\bin\vrclient_x64.dll", "").ancestors().nth(2).unwrap().to_owned(),
            config: folder.path().join(r"runtime\config"),
            logs: folder.path().join(r"runtime\logs"),
        }
    }

    fn look(runtime: &RuntimeFiles, steam: Option<u32>, apis: &[AppApi]) -> (Result<Vec<String>, String>, Vec<String>) {
        let order = Order {
            key: "my.key",
            program: Path::new("a.exe"),
            arguments: String::new(),
            folder: Path::new(""),
            steam: steam.map(|id| (id, Path::new(""))),
            apis,
        };
        let mut notes = Vec::new();
        let foreign = FOREIGN.iter().map(|name| (OsString::from(name.to_uppercase()), OsString::from("foreign")));
        let present = foreign.chain([("OPENVRX_HOME".into(), "h".into())]);
        let variables = changes(&order, runtime, &mut notes).map(|changes| process::variables(&process::environment(present, &changes).unwrap()));
        (variables, notes)
    }

    #[test]
    fn the_environment_leads_both_interfaces_to_openvrx_and_nothing_foreign_stays() {
        let folder = TempFolder::new("launch");
        let runtime = runtime(&folder);
        let (variables, notes) = look(&runtime, None, &[]);
        let path = |path: &Path| path.display().to_string();
        let mut expected = vec![
            "OPENVRX_APP_KEY=my.key".to_owned(),
            "OPENVRX_HOME=h".to_owned(),
            format!("VR_CONFIG_PATH={}", path(&runtime.config)),
            format!("VR_LOG_PATH={}", path(&runtime.logs)),
            format!("VR_OVERRIDE={}", path(&runtime.openvr_folder)),
            format!("XR_RUNTIME_JSON={}", path(&runtime.openxr_manifest)),
        ];
        assert_eq!((variables.unwrap(), notes.len()), (expected.clone(), 0));
        assert!(runtime.config.is_dir() && runtime.logs.is_dir());
        let (variables, _) = look(&runtime, Some(12), &[OpenVr]);
        expected.splice(2..2, ["SteamAppId=12", "SteamGameId=12", "SteamOverlayGameId=12"].map(str::to_owned));
        assert_eq!(variables.unwrap(), expected);
    }

    #[test]
    fn a_library_that_is_missing_matters_to_those_who_need_it() {
        let folder = TempFolder::new("launch-missing");
        let full = runtime(&folder);
        let only_openxr = RuntimeFiles { openvr_folder: folder.path().join("none"), ..full.clone() };
        assert_eq!(look(&only_openxr, None, &[OpenXr]).1.len(), 0);
        assert!(look(&only_openxr, None, &[OpenVr]).0.unwrap_err().contains("OpenVR are missing"));
        for apis in [&[OpenVr, OpenXr][..], &[]] {
            let (variables, notes) = look(&only_openxr, None, apis);
            assert!(notes[0].contains("OpenVR are missing"));
            assert!(!variables.unwrap().iter().any(|variable| variable.starts_with("VR_")));
        }
        assert!(!folder.path().join("none").exists());
        let nothing = RuntimeFiles { openxr_manifest: folder.path().join("none.json"), ..only_openxr };
        assert!(look(&nothing, None, &[]).0.unwrap_err().contains("OpenVR and OpenXR"));
    }

    #[test]
    fn paths_with_other_letters_are_sent_by_their_short_names() {
        let folder = TempFolder::new("launch-ascii");
        let file = folder.write("Ünïcode folder\\runtime.json", "{}");
        assert_eq!(ascii(folder.path()).as_deref(), Some(folder.path()));
        // Windows can be told to make no short names.
        match ascii(&file) {
            Some(short) => assert!(short.is_file() && short.as_os_str().is_ascii() && short.ends_with("runtime.json"), "{short:?}"),
            None => eprintln!("skipped: this drive has no short names"),
        }
        assert_eq!(ascii(&folder.path().join("fehlt nicht nur für uns")), None);
    }

    #[test]
    fn the_key_is_told_where_openvrx_library_looks_for_it() {
        assert_eq!(APP_KEY, openvrx_client::identity::APP_KEY_VARIABLE);
    }

    #[test]
    fn what_cannot_be_started_is_explained() {
        let folder = TempFolder::new("launch-errors");
        let runtime = runtime(&folder);
        let text = folder.write("text.exe", "this is no program");
        let order = |program, inside| Order { key: "k", program, arguments: String::new(), folder: inside, steam: None, apis: &[] };
        let missing = folder.path().join("none");
        assert!(start(order(&missing, folder.path()), &runtime).unwrap_err().contains("none is missing"));
        assert!(start(order(&text, &missing), &runtime).unwrap_err().contains("folder"));
        assert!(start(order(&text, folder.path()), &runtime).unwrap_err().starts_with("Windows can't start it"));
        assert!(refusal(&io::Error::from_raw_os_error(740)).contains("administrator"));
    }
}
