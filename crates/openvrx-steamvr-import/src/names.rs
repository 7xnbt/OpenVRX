//! Names for people of the applications that SteamVR knows by a key.

use std::path::PathBuf;

use crate::files;

/// The name of the application with this key, as far as the key or Steam's
/// files say it.  Steam only keeps names of what is installed.
pub fn name_of(key: &str, libraries: &[PathBuf]) -> Option<String> {
    if let Some(program) = key.strip_prefix("system.generated.") {
        return Some(program.strip_suffix(".exe").unwrap_or(program).to_owned()).filter(|name| !name.is_empty());
    }
    let number = key.strip_prefix("steam.app.").or_else(|| key.strip_prefix("steam.overlay."))?;
    if number.is_empty() || !number.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    libraries.iter().find_map(|library| {
        let state = files::text(&library.join(format!("appmanifest_{number}.acf"))).ok()?;
        files::values(&state, "name").into_iter().next().filter(|name| !name.is_empty())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::Folder;

    #[test]
    fn applications_are_called_what_steam_calls_them() {
        let library = Folder::new("names");
        library.write("appmanifest_7.acf", r#""AppState" { "appid" "7" "name" "Sample game" }"#);
        let libraries = [PathBuf::from("X:/gone"), library.path().to_owned()];
        assert_eq!(name_of("steam.app.7", &libraries).as_deref(), Some("Sample game"));
        assert_eq!(name_of("steam.overlay.7", &libraries).as_deref(), Some("Sample game"));
        assert_eq!(name_of("system.generated.my tool.exe", &libraries).as_deref(), Some("my tool"));
        for unknown in ["steam.app.8", "steam.app.", "steam.app.../7", "somebody.tool", "system.generated."] {
            assert_eq!(name_of(unknown, &libraries), None, "{unknown}");
        }
    }
}
