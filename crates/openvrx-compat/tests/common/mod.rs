//! A PC of the tests: OpenVRX's folder, the file of OpenVR runtimes and a
//! SteamVR folder, all in a temporary folder.  The process' environment
//! points there (`OPENVRX_HOME`, `OPENVRX_INSTANCE`, `VR_PATHREG_OVERRIDE`),
//! so only one test at a time can have one.

#![allow(dead_code)]

use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};

/// The file as SteamVR writes it, with `{steamvr}` for its folder.
const PATH_FILE: &str = "{\r\n\t\"config\" : \r\n\t[\r\n\t\t\"{config}\"\r\n\t],\r\n\t\"external_drivers\" : \r\n\t[\r\n\t\t\"D:\\\\Driver\"\
\r\n\t],\r\n\t\"jsonid\" : \"vrpathreg\",\r\n\t\"log\" : \r\n\t[\r\n\t\t\"{log}\"\r\n\t],\r\n\t\"runtime\" : \r\n\t[\r\n\t\t\"{steamvr}\"\
\r\n\t],\r\n\t\"version\" : 1\r\n}";

static ONLY_ONE: Mutex<()> = Mutex::new(());

pub struct Pc {
    pub folder: PathBuf,
    /// The file of OpenVR runtimes.
    pub path_file: PathBuf,
    /// What it had at the start.
    pub original: String,
    /// The made-up SteamVR.
    pub steamvr: PathBuf,
    _only_one: MutexGuard<'static, ()>,
}

impl Pc {
    pub fn new(name: &str) -> Self {
        let only_one = ONLY_ONE.lock().unwrap_or_else(PoisonError::into_inner);
        let folder = std::env::temp_dir().join(format!("openvrx-compat-{name}-{}", std::process::id()));
        // What an earlier run left behind.
        let _ = std::fs::remove_dir_all(&folder);
        let steamvr = folder.join("SteamVR");
        std::fs::create_dir_all(steamvr.join(r"bin\win64")).unwrap();
        std::fs::write(steamvr.join(r"bin\win64\vrserver.exe"), b"").unwrap();
        let home = folder.join("OpenVRX");
        std::fs::create_dir_all(home.join(r"client\bin")).unwrap();
        std::fs::write(home.join(r"client\bin\version.txt"), b"1").unwrap();
        std::fs::write(home.join(r"client\bin\vrclient_x64.dll"), b"").unwrap();
        let escaped = |path: &Path| path.display().to_string().replace('\\', "\\\\");
        let original = PATH_FILE
            .replace("{steamvr}", &escaped(&steamvr))
            .replace("{config}", &escaped(&folder.join("config")))
            .replace("{log}", &escaped(&folder.join("logs")));
        let path_file = folder.join(r"openvr\openvrpaths.vrpath");
        std::fs::create_dir_all(path_file.parent().unwrap()).unwrap();
        std::fs::write(&path_file, &original).unwrap();
        std::env::set_var("OPENVRX_HOME", &home);
        std::env::set_var("OPENVRX_INSTANCE", format!("compat-{name}-{}", std::process::id()));
        std::env::set_var("VR_PATHREG_OVERRIDE", &path_file);
        Self { folder, path_file, original, steamvr, _only_one: only_one }
    }

    pub fn paths(&self) -> String {
        std::fs::read_to_string(&self.path_file).unwrap()
    }

    pub fn set_paths(&self, text: &str) {
        std::fs::write(&self.path_file, text).unwrap();
    }

    /// The file as SteamVR leaves it when it starts while OpenVRX is in
    /// front: SteamVR first, OpenVRX behind it.
    pub fn steamvr_in_front(&self) -> String {
        let text = self.paths();
        let entry = |path: &Path| format!("\"{}\"", path.display().to_string().replace('\\', "\\\\"));
        let (ours, steamvr) = (entry(&openvrx_compat::runtime_files().openvr_folder), entry(&self.steamvr));
        assert!(text.contains(&ours), "{text}");
        text.replace(&ours, "@").replace(&steamvr, &ours).replace('@', &steamvr)
    }
}

impl Drop for Pc {
    fn drop(&mut self) {
        // Every test ends with nothing held, so this is only tidying up.
        let _ = std::fs::remove_dir_all(&self.folder);
    }
}
