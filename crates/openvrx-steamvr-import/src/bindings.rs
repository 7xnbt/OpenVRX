//! The controller bindings that are chosen in SteamVR.
//!
//! `steamvr.vrsettings` has a section for each application, with the address
//! of a binding for each kind of controller:
//! `<controller type>_250820_CurrentURL_<way of input>`.  Older versions of
//! SteamVR left out one or both of the last parts.  The address is
//! `vr-input-workshop://<number>`, `file:///<path>` or a path.
//!
//! SteamVR uploads what somebody makes or changes in it, and that gets such
//! a number too (`AutosaveURL`), but the newest copy is in the user's
//! documents.  `PreviousURL` is what was used before; without a `CurrentURL`
//! the application uses its own binding.

use std::path::{Path, PathBuf};

use openvrx_input::editing::controller_label;
use openvrx_input::{parse_json, unsupported, Binding};
use serde_json::{Map, Value};

use crate::names::name_of;
use crate::{files, workshop, Places};

/// The key of SteamVR's own panel in the headset.
const DASHBOARD: &str = "openvr.component.vrcompositor";
const WORKSHOP: &str = "vr-input-workshop://";

/// Where a binding is from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    /// Made or changed in SteamVR, which saved it in the user's documents.
    Saved,
    /// Somebody shared it in the Steam Workshop.
    Workshop,
    /// A file somewhere on this PC.
    File,
}

/// A binding that can be taken over.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Usable {
    /// The file as it is.
    pub text: String,
    /// Its name for people; may be empty.
    pub title: String,
    /// What is different with OpenVRX, in words.
    pub notes: Vec<String>,
}

/// A binding that SteamVR has for an application and a kind of controller.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    /// The application, as SteamVR and OpenVRX both call it.
    pub app_key: String,
    /// Its name for people, if it has one.
    pub name: Option<String>,
    /// The kind of controller, such as `knuckles`.
    pub controller: String,
    /// It is the one that SteamVR uses.  Others were only saved.
    pub in_use: bool,
    /// Where it is from.
    pub source: Source,
    /// The binding, or why it can't be taken over.
    pub binding: Result<Usable, String>,
}

/// How a program asks for its input.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Way {
    /// Actions of OpenVR.
    Actions,
    OpenXr,
    /// Buttons and axes, from before there were actions.
    Old,
}

impl Way {
    /// From the end of a setting's name, or a file's `category`.
    fn parse(name: &str) -> Option<Self> {
        match name.to_ascii_lowercase().replace('_', "").as_str() {
            "" | "steamvrinput" => Some(Self::Actions),
            "openxr" => Some(Self::OpenXr),
            "legacy" => Some(Self::Old),
            _ => None,
        }
    }

    /// Why OpenVRX has no use for a binding.
    fn problem(self) -> Option<&'static str> {
        match self {
            Self::Actions => None,
            Self::OpenXr => Some("It is for an OpenXR application. With OpenVRX those use the bindings they bring along."),
            Self::Old => Some("It is for an application without SteamVR Input. OpenVRX gives those the buttons directly, without a binding."),
        }
    }
}

/// One application and kind of controller in SteamVR's settings.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Choice {
    app_key: String,
    controller: String,
    /// The end of the setting's name.
    way: String,
    current: String,
    /// The address of what SteamVR saved by itself.
    saved: Option<String>,
}

/// A file in the user's documents.
struct SavedFile {
    app_key: String,
    controller: String,
    way: Option<Way>,
    text: String,
}

/// Everything that SteamVR has, those in use first for each application.
/// Without its settings there is an error, which says why.
pub fn read(places: &Places) -> Result<Vec<Found>, String> {
    let settings = files::text(&places.settings_file())?;
    let settings = parse_json(&settings).map_err(|e| format!("SteamVR's settings can't be understood: {e}."))?;
    let settings = settings.as_object().ok_or("SteamVR's settings can't be understood.")?;
    let libraries = places.libraries();
    let saved = saved_files(places.saved_bindings().as_deref());
    let mut found = Vec::new();
    // Which of the files are the ones in use.
    let mut used = Vec::new();
    for choice in choices(settings) {
        let own = saved.iter().position(|file| {
            let same = file.app_key.eq_ignore_ascii_case(&choice.app_key) && file.controller == choice.controller;
            same && file.way == Way::parse(&choice.way) && choice.saved.as_deref() == Some(choice.current.as_str())
        });
        let source = match () {
            () if own.is_some() || choice.saved.as_deref() == Some(choice.current.as_str()) => Source::Saved,
            () if choice.current.starts_with(WORKSHOP) => Source::Workshop,
            () => Source::File,
        };
        let binding = match (reason(&choice.app_key, Way::parse(&choice.way)), own) {
            (Some(reason), _) => Err(reason),
            (None, Some(own)) => check(&saved[own].text, &choice.controller),
            (None, None) => at_address(&choice.current, &choice.controller, &libraries).and_then(|text| check(&text, &choice.controller)),
        };
        used.extend(own);
        let name = name_of(&choice.app_key, &libraries);
        found.push(Found { app_key: choice.app_key, name, controller: choice.controller, in_use: true, source, binding });
    }
    for (at, file) in saved.into_iter().enumerate() {
        if used.contains(&at) {
            continue;
        }
        let binding = match reason(&file.app_key, file.way) {
            Some(reason) => Err(reason),
            None => check(&file.text, &file.controller),
        };
        let name = name_of(&file.app_key, &libraries);
        found.push(Found { app_key: file.app_key, name, controller: file.controller, in_use: false, source: Source::Saved, binding });
    }
    let title = |found: &Found| found.name.as_ref().unwrap_or(&found.app_key).to_lowercase();
    found.sort_by_cached_key(|found| (title(found), found.app_key.clone(), found.controller.clone(), !found.in_use));
    Ok(found)
}

/// Why OpenVRX has no use for any binding of this kind.
fn reason(app_key: &str, way: Option<Way>) -> Option<String> {
    if app_key.eq_ignore_ascii_case(DASHBOARD) {
        return Some("It is for SteamVR's own dashboard. OpenVRX has another one.".to_owned());
    }
    match way {
        Some(way) => way.problem().map(str::to_owned),
        None => Some("It is for a way of input that OpenVRX doesn't know.".to_owned()),
    }
}

/// What the user chose, from all sections.
fn choices(settings: &Map<String, Value>) -> Vec<Choice> {
    const CURRENT: &str = "_currenturl";
    let mut choices = Vec::new();
    for (app_key, section) in settings {
        let Some(section) = section.as_object() else { continue };
        for (name, address) in section {
            // Letters of other alphabets can change their length.
            let lower = name.to_ascii_lowercase();
            let Some(at) = lower.find(CURRENT) else { continue };
            let Some(current) = address.as_str().map(str::trim).filter(|address| !address.is_empty()) else { continue };
            let end = &name[at + CURRENT.len()..];
            let kind = &lower[..at];
            // The number of the application that saved it, SteamVR's.
            let controller = kind.rsplit_once('_').filter(|(_, number)| number.bytes().all(|b| b.is_ascii_digit())).map_or(kind, |(kind, _)| kind);
            if controller.is_empty() {
                continue;
            }
            let saved = format!("{kind}_autosaveurl{}", end.to_ascii_lowercase());
            let saved = section.iter().find(|(name, _)| name.eq_ignore_ascii_case(&saved)).and_then(|(_, address)| address.as_str());
            choices.push(Choice {
                app_key: app_key.clone(),
                controller: controller.to_owned(),
                way: end.to_owned(),
                current: current.to_owned(),
                saved: saved.map(|address| address.trim().to_owned()),
            });
        }
    }
    choices
}

/// The bindings that SteamVR saved.  Files that are something else are left
/// out.
fn saved_files(folder: Option<&Path>) -> Vec<SavedFile> {
    let Some(entries) = folder.and_then(|folder| std::fs::read_dir(folder).ok()) else { return Vec::new() };
    let mut files: Vec<PathBuf> = entries.flatten().map(|entry| entry.path()).collect();
    files.retain(|path| path.extension().is_some_and(|e| e.eq_ignore_ascii_case("json")));
    files.sort();
    let read = |file: PathBuf| {
        let saved = files::text(&file).ok().and_then(|text| {
            let content = parse_json(&text).ok()?;
            let word = |key: &str| content.get(key).and_then(Value::as_str).map(str::trim).filter(|word| !word.is_empty());
            let (app_key, controller) = (word("app_key")?.to_owned(), word("controller_type")?.to_lowercase());
            let way = Way::parse(word("category").unwrap_or_default());
            Some(SavedFile { app_key, controller, way, text })
        });
        if saved.is_none() {
            tracing::debug!(file = %file.display(), "it isn't a binding that says what it is for");
        }
        saved
    };
    files.into_iter().filter_map(read).collect()
}

/// The text of the binding at an address.
fn at_address(address: &str, controller: &str, libraries: &[PathBuf]) -> Result<String, String> {
    if let Some(number) = address.strip_prefix(WORKSHOP) {
        return workshop::binding(number.trim_end_matches('/'), controller, libraries);
    }
    let path = match address.strip_prefix("file:///") {
        // A path of Linux begins with the third slash.
        Some(rest) => decoded(if cfg!(windows) { rest } else { &address["file://".len()..] }),
        None if address.contains("://") => return Err(format!("OpenVRX doesn't know this kind of address: {address}")),
        None => address.to_owned(),
    };
    let path = PathBuf::from(path);
    if !path.is_absolute() {
        return Err(format!("Its address is not complete: {address}"));
    }
    files::text(&path)
}

/// An address with `%20` and the like as what they stand for.
fn decoded(address: &str) -> String {
    let mut bytes = Vec::with_capacity(address.len());
    let mut left = address.as_bytes();
    while let [first, rest @ ..] = left {
        let digits = rest.get(..2).and_then(|digits| std::str::from_utf8(digits).ok()).filter(|_| *first == b'%');
        let (byte, after) = match digits.and_then(|digits| u8::from_str_radix(digits, 16).ok()) {
            Some(byte) => (byte, &rest[2..]),
            None => (*first, rest),
        };
        bytes.push(byte);
        left = after;
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

/// Whether OpenVRX can use a binding, and what is different then.
fn check(text: &str, controller: &str) -> Result<Usable, String> {
    let binding = Binding::parse(text).map_err(|why| format!("OpenVRX can't read it: {why}."))?;
    let is_empty = |set: &openvrx_input::SetBindings| {
        set.sources.iter().all(|source| source.inputs.is_empty())
            && set.poses.is_empty()
            && set.haptics.is_empty()
            && set.skeletons.is_empty()
            && set.chords.is_empty()
    };
    if binding.sets.iter().all(is_empty) {
        return Err("There is nothing in it: no button does anything.".to_owned());
    }
    Ok(Usable { text: text.to_owned(), title: binding.name.clone(), notes: notes(text, &binding, controller) })
}

/// What OpenVRX doesn't do of what a binding asks for.
fn notes(text: &str, binding: &Binding, controller: &str) -> Vec<String> {
    let mut notes = Vec::new();
    if !binding.controller_type.is_empty() && binding.controller_type != controller {
        notes.push(format!("It was made for another controller ({}).", controller_label(&binding.controller_type)));
    }
    let missing = unsupported(text).unwrap_or_default();
    if !missing.modes.is_empty() {
        notes.push(format!("OpenVRX has no mode {}, so what uses it does nothing.", missing.modes.join(", ")));
    }
    if !missing.inputs.is_empty() {
        let inputs: Vec<String> = missing.inputs.iter().map(|(mode, input)| format!("{input} ({mode})")).collect();
        notes.push(format!("OpenVRX has no input {}, so what uses it does nothing.", inputs.join(", ")));
    }
    if !missing.parameters.is_empty() {
        notes.push(format!("Fine tuning that has no effect: {}.", missing.parameters.join(", ")));
    }
    let content = parse_json(text).unwrap_or_default();
    let option = |key: &str| content.get("options").and_then(|options| options.get(key));
    let is_on = |key: &str| option(key).and_then(Value::as_bool) == Some(true);
    if let Some(other) = option("simulated_controller_type").and_then(Value::as_str).filter(|other| !other.is_empty() && *other != controller) {
        let other = controller_label(other);
        notes.push(format!("SteamVR tells the application that it is another controller ({other}). OpenVRX always names the real one."));
    } else if is_on("simulate_hmd") || is_on("compatibility_mode") {
        notes.push("SteamVR tells the application that other hardware is used. OpenVRX always names the real one.".to_owned());
    }
    let is_moved = |offset: &Value| offset.as_object().into_iter().flat_map(Map::values).filter_map(Value::as_array).flatten().any(|v| v.as_f64().is_some_and(|v| v != 0.0));
    if option("device_offsets").and_then(Value::as_array).is_some_and(|offsets| offsets.iter().any(is_moved)) {
        notes.push("SteamVR moves or turns the hands a little. OpenVRX leaves them where the controllers are.".to_owned());
    }
    if content.get("simulated_actions").and_then(Value::as_array).is_some_and(|actions| !actions.is_empty()) {
        notes.push("Actions that SteamVR simulates are left out.".to_owned());
    }
    notes
}

#[cfg(test)]
mod tests;
