//! Application manifests (`*.vrmanifest`), with which programs describe
//! themselves and others to an OpenVR runtime.
//!
//! The names of the properties are those of Valve's public documentation and
//! of the files that programs ship.  What makes SteamVR refuse an entry was
//! read from SteamVR 2.19, and the same is refused here, so that a manifest
//! means the same to both.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::files::relative_to;
use crate::json;
use crate::steam::Registration;
use crate::system::NAME;
use crate::ScanProblem;

/// Longest key, in bytes.  The buffers of programs have room for one more.
pub(crate) const MAX_KEY: usize = 127;

/// The property with the program for this system.
const BINARY_PATH: &str = if cfg!(windows) { "binary_path_windows" } else { "binary_path_linux" };
/// The property with arguments that are only for this system.
const ARGUMENTS: &str = if cfg!(windows) { "arguments_windows" } else { "arguments_linux" };

/// What a manifest says.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub(crate) struct Manifest {
    /// Where it is.
    pub path: PathBuf,
    /// The applications that it describes completely.
    pub entries: Vec<Entry>,
    /// Steam's games, in the manifest that Steam writes for SteamVR.  Steam
    /// would start them, and then without OpenVRX, so this is only evidence.
    pub steam: BTreeMap<u32, Registration>,
    /// What is wrong with other entries.
    #[serde(skip)]
    pub problems: Vec<ScanProblem>,
}

/// An application in a manifest.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct Entry {
    /// Its key.
    pub key: String,
    /// Its name in the user's language or in English; the key if it has none.
    pub name: String,
    /// What it does.
    pub description: String,
    /// How it is started.
    pub start: Start,
    /// A picture: a file or a URL.
    pub image: String,
    /// Its action manifest.
    pub action_manifest: String,
    /// Where it comes from, as the manifest says it.
    pub source: String,
    /// It adds something to the dashboard.
    pub overlay: bool,
    /// Only applications made from it can be started.
    pub template: bool,
    /// Not to be shown to the user.
    pub hidden: bool,
    /// Its properties as they are written, for what is made from a template.
    properties: Map<String, Value>,
}

/// How an application is started.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum Start {
    /// As a program.
    Program {
        /// The program.  It exists, except for a template.
        program: PathBuf,
        /// The rest of its command line.
        arguments: String,
        /// Folder to start it in.
        folder: PathBuf,
    },
    /// By opening a URL.
    Url(String),
}

impl Manifest {
    /// Read a manifest.  `language` is the user's, like `de_de`.
    pub fn read(path: &Path, language: &str) -> Result<Self, String> {
        let content: Value = json::read(path)?;
        let applications = content.get("applications").and_then(Value::as_array).ok_or("it has no list of applications")?;
        let source = text(content.get("source")).unwrap_or("unknown");
        let mut manifest = Self { path: path.to_owned(), ..Self::default() };
        for (index, application) in applications.iter().enumerate() {
            let Some(properties) = application.as_object() else {
                manifest.problems.push(ScanProblem::new(path, format!("Entry {} isn't a description of an application.", index + 1)));
                continue;
            };
            if let Some((id, registration)) = of_steam(properties, language) {
                manifest.steam.insert(id, registration);
                continue;
            }
            match Entry::new(path, source, properties.clone(), language) {
                Ok(entry) if manifest.entries.iter().any(|other| other.key == entry.key) => {
                    manifest.problems.push(ScanProblem::new(path, format!("It describes {} more than once.", entry.key)));
                }
                Ok(entry) => manifest.entries.push(entry),
                Err(reason) => {
                    let name = text(properties.get("app_key")).map_or_else(|| format!("entry {}", index + 1), str::to_owned);
                    manifest.problems.push(ScanProblem::new(path, format!("It registers {name}, which can't be used: {reason}")));
                }
            }
        }
        Ok(manifest)
    }
}

impl Entry {
    fn new(manifest: &Path, source: &str, properties: Map<String, Value>, language: &str) -> Result<Self, String> {
        let folder = manifest.parent().unwrap_or(Path::new(""));
        let property = |name: &str| text(properties.get(name));
        let key = property("app_key").ok_or("it has no key")?.to_owned();
        check_key(&key)?;
        let template = flag(properties.get("is_template"));
        let start = match property("launch_type") {
            Some("url") => Start::Url(property("url").ok_or("it has no URL")?.to_owned()),
            Some("binary") => {
                let program = match property(BINARY_PATH) {
                    Some(program) => relative_to(folder, program),
                    // Whoever makes an application from it says which.
                    None if template => PathBuf::new(),
                    None => return Err(format!("it has no program for {NAME}")),
                };
                if !template && !program.is_file() {
                    return Err(format!("its program {} is missing", program.display()));
                }
                let working = match property("working_directory") {
                    Some(working) => relative_to(folder, working),
                    None => program.parent().unwrap_or(folder).to_owned(),
                };
                if !template && !working.is_dir() {
                    return Err(format!("the folder {} that it is to be started in is missing", working.display()));
                }
                let arguments = property(ARGUMENTS).or_else(|| property("arguments")).unwrap_or_default().trim().to_owned();
                Start::Program { program, arguments, folder: working }
            }
            Some(other) => return Err(format!("\"{other}\" is no way to start something on {NAME}")),
            None => return Err("it doesn't say how it is started".into()),
        };
        let file = |name: &str| match property(name) {
            Some(path) if !path.contains("://") => relative_to(folder, path).to_string_lossy().into_owned(),
            url => url.unwrap_or_default().to_owned(),
        };
        Ok(Self {
            name: localized(&properties, language, "name").unwrap_or_else(|| key.clone()),
            description: localized(&properties, language, "description").unwrap_or_default(),
            start,
            image: file("image_path"),
            action_manifest: file("action_manifest_path"),
            source: source.to_owned(),
            overlay: flag(properties.get("is_dashboard_overlay")),
            template,
            hidden: flag(properties.get("is_hidden")) || flag(properties.get("is_internal")),
            key,
            properties,
        })
    }

    /// Make an application from this template, which is in `manifest`.
    /// `overrides` are properties by the names that a manifest has for them.
    pub fn instance(&self, manifest: &Path, key: &str, overrides: &[(String, String)], language: &str) -> Result<Self, String> {
        let mut properties = self.properties.clone();
        for (name, value) in overrides {
            let value = Value::String(value.clone());
            if matches!(name.as_str(), "name" | "description") {
                // The new name counts in every language.
                let list = properties.entry("strings").or_insert_with(|| Value::Object(Map::new()));
                if list.as_object().is_none_or(Map::is_empty) {
                    *list = Value::Object(Map::from_iter([("en_us".to_owned(), Value::Object(Map::new()))]));
                }
                let languages = list.as_object_mut().into_iter().flat_map(Map::values_mut).filter_map(Value::as_object_mut);
                languages.for_each(|language| {
                    language.insert(name.clone(), value.clone());
                });
            } else {
                properties.insert(name.clone(), value);
            }
        }
        properties.insert("app_key".into(), key.into());
        properties.insert("is_template".into(), false.into());
        Self::new(manifest, &self.source, properties, language)
    }
}

/// Why `key` can't be one; SteamVR refuses the same ones.
pub(crate) fn check_key(key: &str) -> Result<(), String> {
    if key.is_empty() || key.len() > MAX_KEY {
        return Err(format!("a key has between 1 and {MAX_KEY} characters"));
    }
    if !key.bytes().all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-' | b'_')) {
        return Err("a key has only letters, digits, dots, dashes and underscores".into());
    }
    Ok(())
}

/// A game in the manifest that Steam writes for SteamVR.
fn of_steam(properties: &Map<String, Value>, language: &str) -> Option<(u32, Registration)> {
    let key = text(properties.get("app_key"))?;
    let (id, overlay) = match key.strip_prefix("steam.app.") {
        Some(id) => (id, false),
        None => (key.strip_prefix("steam.overlay.")?, true),
    };
    if !text(properties.get("url"))?.starts_with("steam://") {
        return None;
    }
    Some((id.parse().ok()?, Registration { name: localized(properties, language, "name"), overlay, openxr: flag(properties.get("is_openxr")) }))
}

/// A string that isn't empty.
fn text(value: Option<&Value>) -> Option<&str> {
    value.and_then(Value::as_str).map(str::trim).filter(|text| !text.is_empty())
}

/// Programs write `true`, `1` and `"true"`.
fn flag(value: Option<&Value>) -> bool {
    match value {
        Some(Value::Bool(flag)) => *flag,
        Some(Value::Number(number)) => number.as_f64().is_some_and(|number| number != 0.0),
        Some(Value::String(text)) => text.eq_ignore_ascii_case("true") || text == "1",
        _ => false,
    }
}

/// A text in the user's language, or one close to it, or in English, or in
/// whatever language there is.
fn localized(properties: &Map<String, Value>, language: &str, name: &str) -> Option<String> {
    let languages = properties.get("strings")?.as_object()?;
    let related = language.split('_').next().unwrap_or_default();
    let rank = |key: &str| {
        let key = key.to_ascii_lowercase();
        let begins = |with: &str| key.split('_').next() == Some(with);
        match () {
            _ if key == language => 0,
            _ if begins(related) => 1,
            _ if key == "en_us" => 2,
            _ if begins("en") => 3,
            _ => 4,
        }
    };
    let texts = languages.iter().filter_map(|(key, texts)| Some((rank(key), text(texts.get(name))?)));
    texts.min_by_key(|(rank, _)| *rank).map(|(_, text)| text.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::TempFolder;

    /// The manifests here are written for Windows; for Linux the two change
    /// places.
    fn read(folder: &TempFolder, text: &str) -> Manifest {
        let text = if cfg!(windows) { text.to_owned() } else { text.replace("_linux\"", "_other\"").replace("_windows\"", "_linux\"") };
        Manifest::read(&folder.write("app.vrmanifest", text), "de_de").unwrap()
    }

    #[test]
    fn an_application_is_described_as_openvr_does_it() {
        let folder = TempFolder::new("manifest");
        let program = folder.write(r"bin\panel.exe", b"MZ");
        folder.write(r"data\x", b"");
        let manifest = read(
            &folder,
            r#"{ "source": "builtin", "applications": [ {
                "app_key": "maker.Panel-1_x", "launch_type": "binary", "binary_path_windows": "bin/panel.exe", "arguments": " --vr \"a b\" ",
                "image_path": "icon.png", "action_manifest_path": "./input/actions.json", "is_dashboard_overlay": 1,
                "strings": { "en_us": { "name": "Panel", "description": "Shows it" }, "de_at": { "name": "Tafel" }, "fr_fr": { "name": "Tableau" } }
            }, {
                "app_key": "maker.link", "launch_type": "url", "url": "maker://run/1", "binary_path_windows": "bin/panel.exe", "is_internal": true,
                "image_path": "https://maker.example/icon.png", "strings": { "fr_fr": { "name": "Lien" } }
            }, {
                "app_key": "maker.other", "launch_type": "binary", "binary_path_windows": "bin/panel.exe", "working_directory": "data",
                "arguments": "all", "arguments_windows": "windows"
            } ] }"#,
        );
        assert_eq!(manifest.problems, []);
        let [panel, link, other] = &manifest.entries[..] else { panic!("{:?}", manifest.entries) };
        assert_eq!((panel.key.as_str(), panel.name.as_str(), panel.description.as_str()), ("maker.Panel-1_x", "Tafel", "Shows it"));
        let start = Start::Program { program: program.clone(), arguments: "--vr \"a b\"".into(), folder: folder.path().join("bin") };
        assert_eq!((&panel.start, panel.source.as_str()), (&start, "builtin"));
        assert_eq!(panel.image, folder.path().join("icon.png").to_string_lossy());
        assert_eq!(panel.action_manifest, folder.at(r"input\actions.json").to_string_lossy());
        assert_eq!((panel.overlay, panel.hidden, panel.template), (true, false, false));
        assert_eq!((&link.start, link.hidden, link.overlay), (&Start::Url("maker://run/1".into()), true, false));
        assert_eq!((link.name.as_str(), link.image.as_str()), ("Lien", "https://maker.example/icon.png"));
        assert_eq!(other.start, Start::Program { program, arguments: "windows".into(), folder: folder.path().join("data") });
        // Without any name there is still something to show.
        assert_eq!(other.name, "maker.other");
    }

    #[test]
    fn an_entry_that_cannot_work_is_left_out_and_reported() {
        let folder = TempFolder::new("manifest-broken");
        folder.write("a.exe", b"MZ");
        let long = "x".repeat(MAX_KEY + 1);
        let entries = [
            (r#"{ "launch_type": "binary", "binary_path_windows": "a.exe" }"#.to_owned(), "no key"),
            (r#"{ "app_key": "a b", "launch_type": "binary", "binary_path_windows": "a.exe" }"#.to_owned(), "only letters"),
            (format!(r#"{{ "app_key": "{long}", "launch_type": "binary", "binary_path_windows": "a.exe" }}"#), "between 1 and 127"),
            (r#"{ "app_key": "a", "binary_path_windows": "a.exe" }"#.to_owned(), "how it is started"),
            (r#"{ "app_key": "a", "launch_type": "binary", "binary_path_linux": "a" }"#.to_owned(), "no program for"),
            (r#"{ "app_key": "a", "launch_type": "binary", "binary_path_windows": "b.exe" }"#.to_owned(), "b.exe is missing"),
            (r#"{ "app_key": "a", "launch_type": "binary", "binary_path_windows": "a.exe", "working_directory": "none" }"#.to_owned(), "none"),
            (r#"{ "app_key": "a", "launch_type": "url" }"#.to_owned(), "no URL"),
            (r#"{ "app_key": "a", "launch_type": "magic" }"#.to_owned(), "magic"),
            ("7".to_owned(), "isn't a description"),
        ];
        let list: Vec<&str> = entries.iter().map(|(entry, _)| entry.as_str()).collect();
        let good = r#"{ "app_key": "good", "launch_type": "binary", "binary_path_windows": "a.exe" }"#;
        let manifest = read(&folder, &format!(r#"{{ "applications": [ {}, {good}, {good} ] }}"#, list.join(",")));
        assert_eq!(manifest.entries.iter().map(|entry| entry.key.as_str()).collect::<Vec<_>>(), ["good"]);
        assert_eq!(manifest.entries[0].source, "unknown");
        assert_eq!(manifest.problems.len(), entries.len() + 1);
        for (problem, says) in manifest.problems.iter().zip(entries.iter().map(|(_, says)| *says).chain(["more than once"])) {
            assert!(problem.message.contains(says), "{problem} doesn't say {says:?}");
        }
    }

    #[test]
    fn a_file_that_is_no_manifest_is_an_error() {
        let folder = TempFolder::new("manifest-none");
        for (text, says) in [("{", "line 1"), ("[]", "no list"), (r#"{ "applications": {} }"#, "no list")] {
            let path = folder.write("app.vrmanifest", text);
            assert!(Manifest::read(&path, "en_us").unwrap_err().contains(says), "{text}");
        }
        assert!(Manifest::read(&folder.path().join("missing"), "en_us").is_err());
        assert!(Manifest::read(folder.path(), "en_us").is_err());
    }

    #[test]
    fn steams_games_are_only_evidence() {
        let folder = TempFolder::new("manifest-steam");
        let manifest = read(
            &folder,
            r#"{ "source": "steam", "applications": [
                { "app_key": "steam.app.12", "launch_type": "url", "url": "steam://launch/12/openxr", "is_openxr": 1,
                  "strings": { "en_us": { "name": "Cube" } } },
                { "app_key": "steam.overlay.34", "launch_type": "url", "url": "steam://launch/34/openvroverlay", "is_dashboard_overlay": 1 }
            ] }"#,
        );
        assert!(manifest.entries.is_empty() && manifest.problems.is_empty());
        let cube = Registration { name: Some("Cube".into()), overlay: false, openxr: true };
        let panel = Registration { name: None, overlay: true, openxr: false };
        assert_eq!(manifest.steam, BTreeMap::from([(12, cube), (34, panel)]));
    }

    #[test]
    fn an_application_is_made_from_a_template() {
        let folder = TempFolder::new("manifest-template");
        let program = folder.write("player.exe", b"MZ");
        let manifest = read(
            &folder,
            r#"{ "applications": [ { "app_key": "player", "launch_type": "binary", "is_template": true, "arguments": "--none",
                "strings": { "de_de": { "name": "Spieler" }, "en_us": { "name": "Player" } } } ] }"#,
        );
        let template = &manifest.entries[0];
        assert!(template.template);
        let overrides = [(BINARY_PATH, "player.exe"), ("arguments", "\"film 1\""), ("name", "Film 1"), ("description", "A film")];
        let overrides = overrides.map(|(name, value)| (name.to_owned(), value.to_owned()));
        let film = template.instance(&manifest.path, "player.film1", &overrides, "de_de").unwrap();
        assert_eq!((film.key.as_str(), film.name.as_str(), film.description.as_str(), film.template), ("player.film1", "Film 1", "A film", false));
        assert_eq!(film.start, Start::Program { program, arguments: "\"film 1\"".into(), folder: folder.path().to_owned() });
        assert!(template.instance(&manifest.path, "player.film2", &[], "de_de").unwrap_err().contains("no program"));
        assert!(template.instance(&manifest.path, "a/b", &overrides, "de_de").unwrap_err().contains("only letters"));
    }
}
