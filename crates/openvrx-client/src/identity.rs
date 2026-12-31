//! Who the program is that loaded the library.

use std::path::PathBuf;

#[cfg(target_os = "linux")]
mod linux;

/// Environment variable with which OpenVRX tells a program it starts what
/// key its settings are stored under.
pub const APP_KEY_VARIABLE: &str = "OPENVRX_APP_KEY";

/// The program this library was loaded into.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppIdentity {
    /// Name for the user.
    pub name: String,
    /// Its executable.
    pub executable: PathBuf,
    /// Key its settings are stored under.
    pub app_key: String,
}

impl AppIdentity {
    /// The current process.
    pub fn current() -> Self {
        #[cfg(windows)]
        let executable = std::env::current_exe().unwrap_or_default();
        #[cfg(target_os = "linux")]
        let executable = linux::executable();
        let variable = |name: &str| std::env::var(name).ok();
        Self::new(executable, variable(APP_KEY_VARIABLE), variable("SteamAppId"))
    }

    fn new(executable: PathBuf, key: Option<String>, steam_id: Option<String>) -> Self {
        let file = executable.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "unknown.exe".into());
        let name = executable.file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "Unknown".into());
        let app_key = key
            .map(|k| k.trim().to_owned())
            .filter(|k| !k.is_empty())
            .or_else(|| {
                // Steam sets it for the games it starts; 0 means none.
                let id: u32 = steam_id?.trim().parse().ok()?;
                (id != 0).then(|| format!("steam.app.{id}"))
            })
            .unwrap_or_else(|| file.to_lowercase());
        Self { name, executable, app_key }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_come_from_the_launcher_then_steam_then_the_file() {
        let exe = || PathBuf::from(if cfg!(windows) { r"C:\Games\Cube World\CubeWorld.exe" } else { "/games/Cube World/CubeWorld.exe" });
        let key = |key: Option<&str>, steam: Option<&str>| AppIdentity::new(exe(), key.map(Into::into), steam.map(Into::into)).app_key;
        assert_eq!(key(Some("my.cube"), Some("480")), "my.cube");
        assert_eq!(key(None, Some("620980")), "steam.app.620980");
        assert_eq!(key(Some(" "), Some("0")), "cubeworld.exe");
        assert_eq!(key(None, Some("not a number")), "cubeworld.exe");
        assert_eq!(AppIdentity::new(exe(), None, None).name, "CubeWorld");
        assert_eq!(AppIdentity::new(PathBuf::new(), None, None).app_key, "unknown.exe");
    }
}
