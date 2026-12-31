//! Bindings from the Steam Workshop: Steam keeps those it downloaded in
//! `steamapps/workshop/content/250820/<number>`, as a `.json` file, as a
//! `.bin` file with the same in it, or in a `.vpk` archive.

use std::path::{Path, PathBuf};

use openvrx_input::Binding;

use crate::{files, vpk};

/// SteamVR's number in Steam.
const STEAMVR: &str = "250820";
/// How deep below an item's folder files are looked for.
const DEEPEST: usize = 3;
/// Items with more files than this are models or environments.
const MOST_FILES: usize = 200;

/// The text of the binding that is the Workshop item with this number; if
/// there are several, the one for this kind of controller.
pub fn binding(number: &str, controller: &str, libraries: &[PathBuf]) -> Result<String, String> {
    if number.is_empty() || !number.bytes().all(|b| b.is_ascii_digit()) {
        return Err("Its address in the Steam Workshop is broken.".to_owned());
    }
    let folders = libraries.iter().map(|library| library.join("workshop").join("content").join(STEAMVR).join(number));
    let mut is_there = false;
    let mut other = None;
    for folder in folders.filter(|folder| folder.is_dir()) {
        let mut found = Vec::new();
        list(&folder, 0, &mut found);
        // Steam leaves empty folders behind.
        is_there |= !found.is_empty();
        for text in found.iter().flat_map(|file| texts(file)) {
            match Binding::parse(&text) {
                Ok(binding) if binding.controller_type == controller => return Ok(text),
                Ok(_) => other = other.or(Some(text)),
                Err(_) => {}
            }
        }
    }
    other.ok_or_else(|| {
        let reason = if is_there {
            "Steam has its Workshop item on this PC, but there is no binding in it that OpenVRX can read."
        } else {
            "It is in the Steam Workshop, and Steam has no copy of it on this PC."
        };
        reason.to_owned()
    })
}

fn list(folder: &Path, depth: usize, found: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(folder) else { return };
    let mut entries: Vec<PathBuf> = entries.flatten().map(|entry| entry.path()).collect();
    entries.sort();
    for path in entries {
        if found.len() >= MOST_FILES {
            return;
        }
        if path.is_dir() {
            if depth < DEEPEST {
                list(&path, depth + 1, found);
            }
        } else {
            found.push(path);
        }
    }
}

/// What may be a binding in a file.
fn texts(file: &Path) -> Vec<String> {
    let extension = file.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    let found = match extension.as_str() {
        "json" | "bin" => files::text(file).map(|text| vec![text]),
        "vpk" => vpk::files(file, "json").map(|files| files.iter().map(|bytes| String::from_utf8_lossy(bytes).into_owned()).collect()),
        _ => return Vec::new(),
    };
    found.unwrap_or_else(|reason| {
        tracing::debug!(reason, "a file of a Workshop item is left out");
        Vec::new()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::Folder;

    fn sample(controller: &str) -> String {
        format!(r#"{{"controller_type": "{controller}", "bindings": {{}}}}"#)
    }

    #[test]
    fn items_are_read_in_every_form_that_steam_keeps_them() {
        let library = Folder::new("workshop");
        let item = |number: &str, name: &str| format!("workshop/content/250820/{number}/{name}");
        library.write(&item("1", "binding.json"), sample("knuckles"));
        library.write(&item("2", "123_legacy.bin"), sample("knuckles"));
        library.write(&item("3", "3.vpk"), vpk::made_up(2, &[("json", "a", sample("oculus_touch").as_bytes()), ("json", "b", sample("knuckles").as_bytes())]));
        library.write(&item("4", "model/model.json"), r#"{"components": {}}"#);
        library.write(&item("5", "a.json"), sample("generic"));
        let libraries = [PathBuf::from("X:/gone"), library.path().to_owned()];
        for number in ["1", "2", "3"] {
            assert_eq!(binding(number, "knuckles", &libraries).as_deref(), Ok(sample("knuckles").as_str()), "{number}");
        }
        assert_eq!(binding("5", "knuckles", &libraries), Ok(sample("generic")), "better than nothing");
        assert!(binding("4", "knuckles", &libraries).unwrap_err().contains("no binding in it"));
        std::fs::create_dir_all(library.path().join(item("6", ""))).unwrap();
        for number in ["6", "7"] {
            assert!(binding(number, "knuckles", &libraries).unwrap_err().contains("no copy"));
        }
        assert!(binding("../1", "knuckles", &libraries).unwrap_err().contains("broken"));
    }
}
