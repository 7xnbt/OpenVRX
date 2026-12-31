//! All of this happens in files of the tests, the registry included; nothing
//! here reaches the PC's own defaults.

#[cfg(windows)]
use std::ffi::OsStr;

use super::*;
use crate::testing::TempFolder;
#[cfg(windows)]
use crate::win::registry::{private_registry, RegistryValue};

/// The layout that SteamVR writes.
const STEAMVR: &str = "{\r\n\t\"config\" : \r\n\t[\r\n\t\t\"C:\\\\Steam\\\\config/\"\r\n\t],\
\r\n\t\"external_drivers\" : \r\n\t[\r\n\t\t\"C:\\\\Treiber\\\\würfel\"\
\r\n\t],\r\n\t\"jsonid\" : \"vrpathreg\",\r\n\t\"log\" : \r\n\t[\r\n\t\t\"C:\\\\Steam\\\\logs/\"\r\n\t],\
\r\n\t\"runtime\" : \r\n\t[\r\n\t\t\"C:\\\\Steam\\\\SteamVR\",\
\r\n\t\t\"c:\\\\steam\\\\SteamVR\"\r\n\t],\r\n\t\"version\" : 1\r\n}";

pub(super) struct Pc {
    // In this order: the registry's file has to be closed before its folder
    // can be removed.
    pub defaults: Defaults,
    pub files: RuntimeFiles,
    pub folder: TempFolder,
}

impl Pc {
    pub fn new(name: &str) -> Self {
        let folder = TempFolder::new(name);
        let defaults = Defaults {
            path_file: folder.at(r"openvr\openvrpaths.vrpath"),
            #[cfg(windows)]
            machine: private_registry(&folder.path().join("registry.dat")).unwrap(),
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            machine: openxr::Place { user: folder.at("home/openxr/1"), system: vec![folder.at("etc/openxr/1")] },
            data: folder.path().join("data"),
        };
        let files = files(&folder, "program");
        Self { folder, defaults, files }
    }

    fn set_paths(&self, text: &str) {
        self.folder.write(r"openvr\openvrpaths.vrpath", text);
    }

    fn paths(&self) -> String {
        std::fs::read_to_string(&self.defaults.path_file).unwrap()
    }

    #[cfg(windows)]
    fn set_openxr(&self, value: &RegistryValue) {
        self.defaults.machine.write(openxr::KEY, openxr::VALUE, value).unwrap();
    }

    #[cfg(windows)]
    fn openxr(&self) -> Option<RegistryValue> {
        self.defaults.machine.read(openxr::KEY, openxr::VALUE).unwrap()
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    fn openxr(&self) -> Option<PathBuf> {
        std::fs::read_link(self.defaults.machine.user.join("active_runtime.json")).ok()
    }

    pub fn nothing_is_saved(&self) -> bool {
        !self.defaults.data.join(FILE).exists()
    }
}

/// An installation of OpenVRX.
pub(super) fn files(folder: &TempFolder, name: &str) -> RuntimeFiles {
    folder.write(&format!(r"{name}\openvr\bin\version.txt"), "1");
    folder.write(&format!(r"{name}\openvr\bin\{}", if cfg!(windows) { "vrclient_x64.dll" } else { r"linux64\vrclient.so" }), "");
    RuntimeFiles {
        openxr_manifest: folder.write(&format!(r"{name}\openxr.json"), "{}"),
        openvr_folder: folder.path().join(name).join("openvr"),
        config: folder.path().join(name).join("config"),
        logs: folder.path().join(name).join("logs"),
    }
}

#[test]
fn openvr_gets_openvrx_in_front_and_everything_back_afterwards() {
    let pc = Pc::new("defaults-openvr");
    pc.set_paths(STEAMVR);
    assert_eq!(pc.defaults.present().openvr.as_deref(), Some(Path::new(r"C:\Steam\SteamVR")));
    pc.defaults.make(DefaultOf::OpenVr, &pc.files).unwrap();
    assert_eq!(pc.defaults.present().openvr.as_deref(), Some(pc.files.openvr_folder.as_path()));
    // Only that one entry is new, in the layout of the others.
    let entry = format!("\r\n\t\t{},", serde_json::json!(pc.files.openvr_folder));
    assert_eq!(pc.paths().replace(&entry, ""), STEAMVR);
    // Once more changes nothing, not even what was saved.
    let after = pc.paths();
    pc.defaults.make(DefaultOf::OpenVr, &pc.files).unwrap();
    assert_eq!(pc.paths(), after);
    assert_eq!(pc.defaults.restore(DefaultOf::OpenVr).unwrap(), Restored::AsItWas);
    assert_eq!(pc.paths(), STEAMVR);
    assert!(pc.nothing_is_saved());
    assert!(matches!(pc.defaults.restore(DefaultOf::OpenVr), Err(DefaultError::NothingToRestore)));
}

#[test]
fn changes_of_others_to_the_same_file_survive() {
    let pc = Pc::new("defaults-others");
    pc.set_paths(STEAMVR);
    pc.defaults.make(DefaultOf::OpenVr, &pc.files).unwrap();
    // A driver was installed.
    let driver = |text: &str| text.replace("würfel\"", "würfel\",\r\n\t\t\"D:\\\\New\"");
    pc.set_paths(&driver(&pc.paths()));
    assert_eq!(pc.defaults.restore(DefaultOf::OpenVr).unwrap(), Restored::AsItWas);
    assert_eq!(pc.paths(), driver(STEAMVR));

    // Somebody made another runtime the default.
    pc.defaults.make(DefaultOf::OpenVr, &pc.files).unwrap();
    let ours = serde_json::json!(pc.files.openvr_folder).to_string();
    pc.set_paths(&format!("{{ \"runtime\" : [ \"X:\\\\Other\", {ours} ], \"version\" : 1 }}"));
    assert_eq!(pc.defaults.restore(DefaultOf::OpenVr).unwrap(), Restored::ChangedByOthers);
    assert_eq!(pc.paths(), "{ \"runtime\" : [\n\t\t\"X:\\\\Other\"\n\t], \"version\" : 1 }");
    assert!(pc.nothing_is_saved());

    // SteamVR took the default back.
    pc.defaults.make(DefaultOf::OpenVr, &pc.files).unwrap();
    pc.set_paths(STEAMVR);
    assert_eq!(pc.defaults.restore(DefaultOf::OpenVr).unwrap(), Restored::ChangedByOthers);
    assert_eq!(pc.paths(), STEAMVR);
}

#[test]
fn what_is_put_back_is_what_was_there_last_before_openvrx() {
    let pc = Pc::new("defaults-again");
    pc.set_paths(STEAMVR);
    pc.defaults.make(DefaultOf::OpenVr, &pc.files).unwrap();
    // OpenVRX was installed into another folder.
    let newer = files(&pc.folder, "newer");
    pc.defaults.make(DefaultOf::OpenVr, &newer).unwrap();
    assert_eq!(pc.defaults.present().openvr.as_ref(), Some(&newer.openvr_folder));
    assert!(!pc.paths().contains("program"));
    assert_eq!(pc.defaults.restore(DefaultOf::OpenVr).unwrap(), Restored::AsItWas);
    assert_eq!(pc.paths(), STEAMVR);

    // Another runtime took over, and then the user chose OpenVRX again.
    pc.defaults.make(DefaultOf::OpenVr, &pc.files).unwrap();
    let other = STEAMVR.replace("SteamVR", "OtherVR");
    pc.set_paths(&other);
    pc.defaults.make(DefaultOf::OpenVr, &pc.files).unwrap();
    pc.defaults.restore(DefaultOf::OpenVr).unwrap();
    assert_eq!(pc.paths(), other);
}

#[test]
fn openvrx_taken_back_in_front_leaves_nothing_of_itself_afterwards() {
    let pc = Pc::new("defaults-in-front-again");
    pc.set_paths(STEAMVR);
    pc.defaults.make(DefaultOf::OpenVr, &pc.files).unwrap();
    // SteamVR started and went in front of OpenVRX, which stays in the list.
    let ours = format!("\r\n\t\t{},", serde_json::json!(pc.files.openvr_folder));
    let steamvr_first = pc.paths().replace(&ours, "").replace("SteamVR\"\r\n", &format!("SteamVR\",{}\r\n", &ours[..ours.len() - 1]));
    assert!(steamvr_first.contains("program"), "{steamvr_first}");
    pc.set_paths(&steamvr_first);
    assert_eq!(pc.defaults.present().openvr.as_deref(), Some(Path::new(r"C:\Steam\SteamVR")));
    // OpenVRX goes in front again, and later ends.
    pc.defaults.make(DefaultOf::OpenVr, &pc.files).unwrap();
    assert_eq!(pc.defaults.present().openvr.as_ref(), Some(&pc.files.openvr_folder));
    assert_eq!(pc.defaults.restore(DefaultOf::OpenVr).unwrap(), Restored::AsItWas);
    assert!(!pc.paths().contains("program"), "{}", pc.paths());
    assert_eq!(pc.defaults.present().openvr.as_deref(), Some(Path::new(r"C:\Steam\SteamVR")));
    assert!(pc.nothing_is_saved());
}

#[test]
fn a_file_without_the_list_or_no_file_at_all_is_fine() {
    let pc = Pc::new("defaults-bare");
    assert_eq!(pc.defaults.present(), DefaultRuntimes::default());
    pc.defaults.make(DefaultOf::OpenVr, &pc.files).unwrap();
    let content: serde_json::Value = serde_json::from_str(&pc.paths()).unwrap();
    assert_eq!(content["config"][0], serde_json::json!(pc.files.config));
    assert_eq!((&content["version"], &content["jsonid"]), (&serde_json::json!(1), &serde_json::json!("vrpathreg")));
    assert_eq!(pc.defaults.present().openvr.as_ref(), Some(&pc.files.openvr_folder));
    assert_eq!(pc.defaults.restore(DefaultOf::OpenVr).unwrap(), Restored::AsItWas);
    assert!(!pc.defaults.path_file.exists());

    for text in ["{}", "{ \"version\" : 1 }", "\u{feff}{ \"runtime\" : [] }"] {
        pc.set_paths(text);
        pc.defaults.make(DefaultOf::OpenVr, &pc.files).unwrap();
        assert_eq!(pc.defaults.present().openvr.as_ref(), Some(&pc.files.openvr_folder), "{text}");
        pc.defaults.restore(DefaultOf::OpenVr).unwrap();
        assert_eq!(pc.paths(), text);
    }
}

#[test]
fn a_file_that_cannot_be_understood_is_never_touched() {
    let pc = Pc::new("defaults-broken");
    for text in ["", "{ \"runtime\" : ", "{ \"runtime\" : 5 }", "[]", "[ {} ]"] {
        pc.set_paths(text);
        assert!(matches!(pc.defaults.make(DefaultOf::OpenVr, &pc.files), Err(DefaultError::Broken { .. })), "{text}");
        assert_eq!(pc.paths(), text);
        assert_eq!(pc.defaults.present().openvr, None);
    }
    // The same goes for what was saved: it would be lost.
    pc.set_paths(STEAMVR);
    pc.folder.write(&format!(r"data\{FILE}"), "{ half");
    assert!(matches!(pc.defaults.make(DefaultOf::OpenVr, &pc.files), Err(DefaultError::Broken { .. })));
    assert_eq!(pc.paths(), STEAMVR);
}

#[test]
fn an_incomplete_runtime_never_becomes_the_default() {
    let pc = Pc::new("defaults-incomplete");
    pc.set_paths(STEAMVR);
    std::fs::remove_file(pc.files.openvr_folder.join("bin").join("version.txt")).unwrap();
    let error = pc.defaults.make(DefaultOf::OpenVr, &pc.files).unwrap_err();
    assert!(error.to_string().contains("version.txt"), "{error}");
    std::fs::remove_file(&pc.files.openxr_manifest).unwrap();
    assert!(matches!(pc.defaults.make(DefaultOf::OpenXr, &pc.files), Err(DefaultError::Incomplete { .. })));
    assert_eq!((pc.paths().as_str(), pc.openxr()), (STEAMVR, None));
    assert!(pc.nothing_is_saved());
}

#[cfg(windows)]
#[test]
fn openxr_gets_its_value_back_with_its_type() {
    let pc = Pc::new("defaults-openxr");
    // REG_EXPAND_SZ, and without the zero that should be at its end.
    let data: Vec<u8> = r"%ProgramFiles%\Other\runtime.json".encode_utf16().flat_map(u16::to_le_bytes).collect();
    let original = RegistryValue { kind: 2, data };
    pc.set_openxr(&original);
    let program_files = PathBuf::from(std::env::var_os("ProgramFiles").unwrap());
    assert_eq!(pc.defaults.present().openxr, Some(program_files.join(r"Other\runtime.json")));
    pc.defaults.make(DefaultOf::OpenXr, &pc.files).unwrap();
    assert_eq!(pc.defaults.present(), DefaultRuntimes { openxr: Some(pc.files.openxr_manifest.clone()), ..Default::default() });
    let newer = files(&pc.folder, "newer");
    pc.defaults.make(DefaultOf::OpenXr, &newer).unwrap();
    pc.defaults.make(DefaultOf::OpenXr, &newer).unwrap();
    assert_eq!(pc.defaults.restore(DefaultOf::OpenXr).unwrap(), Restored::AsItWas);
    assert_eq!(pc.openxr(), Some(original));
    assert!(pc.nothing_is_saved());
}

#[test]
fn openxr_without_a_default_has_none_afterwards() {
    let pc = Pc::new("defaults-openxr-none");
    pc.defaults.make(DefaultOf::OpenXr, &pc.files).unwrap();
    assert_eq!(pc.defaults.restore(DefaultOf::OpenXr).unwrap(), Restored::AsItWas);
    assert_eq!(pc.openxr(), None);
    assert_eq!(pc.defaults.present(), DefaultRuntimes::default());
}

#[cfg(windows)]
#[test]
fn another_openxr_runtime_that_took_over_stays() {
    let pc = Pc::new("defaults-openxr-others");
    pc.defaults.make(DefaultOf::OpenXr, &pc.files).unwrap();
    let other = RegistryValue::string(OsStr::new(r"C:\Other\runtime.json"));
    pc.set_openxr(&other);
    assert_eq!(pc.defaults.restore(DefaultOf::OpenXr).unwrap(), Restored::ChangedByOthers);
    assert_eq!(pc.openxr(), Some(other));
    assert!(pc.nothing_is_saved());
}

#[test]
fn the_two_defaults_are_independent() {
    let pc = Pc::new("defaults-both");
    pc.set_paths(STEAMVR);
    pc.defaults.make(DefaultOf::OpenVr, &pc.files).unwrap();
    assert_eq!(pc.openxr(), None);
    pc.defaults.make(DefaultOf::OpenXr, &pc.files).unwrap();
    pc.defaults.restore(DefaultOf::OpenVr).unwrap();
    assert_eq!(pc.paths(), STEAMVR);
    assert!(pc.openxr().is_some());
    pc.defaults.restore(DefaultOf::OpenXr).unwrap();
    assert!(pc.nothing_is_saved());
}

#[cfg(windows)]
#[test]
fn without_the_rights_the_caller_learns_that_it_needs_them() {
    let mut pc = Pc::new("defaults-rights");
    let original = RegistryValue::string(OsStr::new(r"C:\Other\runtime.json"));
    pc.set_openxr(&original);
    pc.defaults.machine = pc.defaults.machine.read_only().unwrap();
    assert!(matches!(pc.defaults.make(DefaultOf::OpenXr, &pc.files), Err(DefaultError::NeedsAdministrator)));
    assert_eq!(pc.openxr(), Some(original));
    assert!(pc.nothing_is_saved(), "there is nothing to take back");
}

#[cfg(windows)]
#[test]
fn the_defaults_of_this_pc_can_be_read() {
    // Whatever they are, or if there are none: reading works without rights.
    let runtimes = default_runtimes();
    for path in [runtimes.openxr, runtimes.openxr_32, runtimes.openvr].into_iter().flatten() {
        assert!(path.is_absolute(), "{path:?}");
    }
}
