//! Controller bindings of one application, as SteamVR's "Manage Controller
//! Bindings" has them: for each kind of controller the user chooses which
//! binding file the application uses, or makes one of their own in
//! [`super::binding_editor`].
//!
//! The choice is kept in the application's profile
//! ([`ApplicationProfile::bindings`]).  The runtime hands it to the program
//! as SteamVR's setting `<controller type>_CurrentURL`, which the program's
//! OpenVR library asks for; a program that runs looks again every second, so
//! a new choice or a changed file counts without a restart.
//!
//! Files made here go to `bindings\<application>` in OpenVRX's folder, never
//! to SteamVR's or Steam's.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver, TryRecvError};
use std::time::{Duration, Instant};

use egui::{Align, Layout, RichText, Ui};
use openvrx_brand::icons;
use openvrx_brand::theme::{font, palette, Tone};
use openvrx_brand::widgets::{self, Btn};
use openvrx_config::{ApplicationProfile, RuntimeConfig};
use openvrx_input::editing::{controller_label, CONTROLLER_TYPES};
use openvrx_input::{ActionManifest, Binding};

use super::binding_editor::Editor;
use crate::platform;

/// How deep below a program's folder its list of actions is looked for.
const SEARCH_DEPTH: usize = 7;
/// How many files and folders are looked at at most, so that a huge game
/// doesn't keep the search going for long.
const SEARCH_ENTRIES: usize = 40_000;
/// Larger files are no list of actions.
const LARGEST_MANIFEST: u64 = 2 << 20;
/// How long the list of binding files is shown before the folder is read
/// again, for files that were added or changed elsewhere.
const LIST_AGAIN: Duration = Duration::from_secs(3);

/// A program's list of actions, and where it is.
#[derive(Clone)]
pub struct Manifest {
    /// The file.
    pub path: PathBuf,
    /// What is in it.
    pub actions: ActionManifest,
}

/// What the bindings part of an application's page remembers.
#[derive(Default)]
pub struct State {
    /// The application it is about; the rest is forgotten for another one.
    key: String,
    /// The kind of controller shown.
    controller: String,
    /// The program's list of actions, once it is known.
    manifest: Option<Manifest>,
    /// The search for it in the program's folder, while it runs.
    search: Option<Receiver<Vec<PathBuf>>>,
    /// The search has ended.
    searched: bool,
    /// The list of actions of the profile has been read, or tried.
    read_profile: bool,
    /// The dialog for the list of actions, while it is open.
    picking_manifest: Option<Receiver<Option<PathBuf>>>,
    /// The dialog for a binding file, while it is open.
    picking_binding: Option<Receiver<Option<PathBuf>>>,
    /// What went wrong last, for the user.
    problem: Option<String>,
    /// The binding being made or changed.
    pub editor: Option<Editor>,
    /// The binding files offered last, what for, and when they were read.
    listed: Option<Listed>,
}

/// Binding files that were read for the list.
struct Listed {
    /// The kind of controller, and the file chosen for it then.
    about: (String, Option<PathBuf>),
    /// The files that can be chosen.
    offered: Vec<Candidate>,
    /// Why the chosen file can't be used, if it can't.
    problem: Option<String>,
    when: Instant,
}

impl Listed {
    /// Read the files for a kind of controller of an application.
    fn read(key: &str, controller: &str, chosen: Option<&PathBuf>) -> Self {
        let mut offered = candidates(&folder_for(&bindings_root(), key), controller);
        let mut problem = None;
        if let Some(file) = chosen.filter(|file| !offered.iter().any(|c| &c.file == *file)) {
            match read_binding(file) {
                Ok(binding) => offered.insert(0, Candidate::of(file, &binding)),
                Err(why) => problem = Some(why),
            }
        }
        Self { about: (controller.to_owned(), chosen.cloned()), offered, problem, when: Instant::now() }
    }
}

impl State {
    /// Start over for another application.
    fn about(&mut self, key: &str) {
        if self.key != key {
            *self = Self { key: key.to_owned(), ..Self::default() };
        }
    }
}

/// The folder for the bindings made in OpenVRX.
pub fn bindings_root() -> PathBuf {
    openvrx_core::logging::runtime_dir().join("bindings")
}

/// The folder below `root` for the bindings of an application: its key, with
/// what can't be in a file name replaced.
pub fn folder_for(root: &Path, app_key: &str) -> PathBuf {
    root.join(file_word(app_key, "application"))
}

/// Text that can be part of a file name; `empty` when nothing is left.
fn file_word(text: &str, empty: &str) -> String {
    let word: String = text.trim().chars().map(|c| if c.is_alphanumeric() || matches!(c, '.' | '-' | '_') { c } else { '_' }).collect();
    let word = word.trim_matches('.').to_owned();
    if word.is_empty() {
        empty.to_owned()
    } else {
        word
    }
}

/// A file name in `folder` for a new binding: `<controller>_<name>.json`,
/// with a number added when that is taken.
pub fn new_file(folder: &Path, controller: &str, name: &str) -> PathBuf {
    let stem = format!("{}_{}", file_word(controller, "controller"), file_word(&name.to_lowercase(), "binding"));
    let mut file = folder.join(format!("{stem}.json"));
    let mut number = 2;
    while file.exists() {
        file = folder.join(format!("{stem}_{number}.json"));
        number += 1;
    }
    file
}

/// Save a binding to `file` for the program `app_key`, making its folder.
pub fn save(binding: &Binding, app_key: &str, file: &Path) -> Result<(), String> {
    if let Some(folder) = file.parent() {
        std::fs::create_dir_all(folder).map_err(|e| format!("{} can't be made: {e}", folder.display()))?;
    }
    std::fs::write(file, binding.to_json(app_key)).map_err(|e| format!("{} can't be written: {e}", file.display()))
}

/// Read a binding file.
pub fn read_binding(file: &Path) -> Result<Binding, String> {
    let bytes = std::fs::read(file).map_err(|e| format!("{} can't be read: {e}", file.display()))?;
    Binding::parse(&String::from_utf8_lossy(&bytes)).map_err(|e| format!("{} is no binding: {e}", file.display()))
}

/// Read a list of actions.
pub fn read_manifest(file: &Path) -> Result<Manifest, String> {
    let bytes = std::fs::read(file).map_err(|e| format!("{} can't be read: {e}", file.display()))?;
    let actions = ActionManifest::parse(&String::from_utf8_lossy(&bytes)).map_err(|e| format!("{} is no list of actions: {e}", file.display()))?;
    Ok(Manifest { path: file.to_owned(), actions })
}

/// The program's own binding file for a kind of controller, if it has one.
pub fn own_binding(manifest: &Manifest, controller: &str) -> Option<PathBuf> {
    let file = &manifest.actions.default_binding(controller)?.file;
    Some(manifest.path.parent()?.join(file.replace('\\', "/")))
}

/// Make `file` the binding an application uses for a kind of controller, or
/// with `None` let it use its own again.  A profile that has nothing left
/// goes.
pub fn choose(config: &mut RuntimeConfig, app_key: &str, controller: &str, file: Option<PathBuf>) {
    let mut profile = config.applications.get(app_key).cloned().unwrap_or_default();
    match file {
        Some(file) => profile.bindings.insert(controller.to_owned(), file),
        None => profile.bindings.remove(controller),
    };
    if profile == ApplicationProfile::default() {
        config.applications.remove(app_key);
    } else {
        config.applications.insert(app_key.to_owned(), profile);
    }
}

/// A binding file that can be chosen.
#[derive(Debug, Clone, PartialEq)]
pub struct Candidate {
    /// The file.
    pub file: PathBuf,
    /// Its name for people.
    pub name: String,
    /// What it says about itself.
    pub description: String,
    /// The kind of controller it was made for; may be empty.
    pub made_for: String,
}

impl Candidate {
    fn of(file: &Path, binding: &Binding) -> Self {
        let stem = file.file_stem().unwrap_or_default().to_string_lossy().into_owned();
        let name = if binding.name.is_empty() { stem } else { binding.name.clone() };
        Self { file: file.to_owned(), name, description: binding.description.clone(), made_for: binding.controller_type.clone() }
    }
}

/// The bindings in `folder` for a kind of controller (or for none in
/// particular), by name.  Files that are no bindings are left out.
pub fn candidates(folder: &Path, controller: &str) -> Vec<Candidate> {
    let Ok(entries) = std::fs::read_dir(folder) else { return Vec::new() };
    let mut found: Vec<Candidate> = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|e| e.eq_ignore_ascii_case("json")))
        .filter_map(|path| {
            let binding = read_binding(&path).ok()?;
            (binding.controller_type.is_empty() || binding.controller_type == controller).then(|| Candidate::of(&path, &binding))
        })
        .collect();
    found.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()).then_with(|| a.file.cmp(&b.file)));
    found
}

/// Lists of actions below `start` (a program's folder), the likeliest first:
/// JSON files whose name says `action` or `manifest` and that are one.
pub fn find_manifests(start: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let mut folders = vec![(start.to_owned(), 0usize)];
    let mut looked = 0;
    while let Some((folder, depth)) = folders.pop() {
        let Ok(entries) = std::fs::read_dir(&folder) else { continue };
        for entry in entries.flatten() {
            looked += 1;
            if looked > SEARCH_ENTRIES {
                tracing::debug!(folder = %start.display(), "stopped looking for the list of actions: too many files");
                return rank(found);
            }
            let path = entry.path();
            let Ok(kind) = entry.file_type() else { continue };
            if kind.is_dir() {
                if depth < SEARCH_DEPTH {
                    folders.push((path, depth + 1));
                }
                continue;
            }
            let name = entry.file_name().to_string_lossy().to_lowercase();
            let small = entry.metadata().is_ok_and(|meta| meta.len() <= LARGEST_MANIFEST);
            if name.ends_with(".json") && (name.contains("action") || name.contains("manifest")) && small && read_manifest(&path).is_ok() {
                found.push(path);
            }
        }
    }
    rank(found)
}

/// `actions.json` first, then by path.
fn rank(mut found: Vec<PathBuf>) -> Vec<PathBuf> {
    found.sort_by_key(|path| (!path.file_name().is_some_and(|name| name.eq_ignore_ascii_case("actions.json")), path.clone()));
    found
}

/// Where a program's list of actions is looked for: the folder of its
/// program, and the one above, which holds the game's data when the program
/// is in a folder such as `Binaries\Win64` or `bin/linux64`.
fn search_start(executable: &Path) -> Option<PathBuf> {
    let folder = executable.parent()?;
    let deep = folder.file_name().is_some_and(|name| {
        let name = name.to_string_lossy().to_lowercase();
        let of_linux = cfg!(target_os = "linux") && matches!(name.as_str(), "linux64" | "linux");
        of_linux || matches!(name.as_str(), "win64" | "win32" | "bin" | "x64" | "binaries")
    });
    let mut start = folder;
    for _ in 0..if deep { 2 } else { 0 } {
        // Never the whole of Steam's library, nor a whole drive.
        let library = |up: &Path| up.parent().is_none() || up.file_name().is_some_and(|name| name.eq_ignore_ascii_case("common"));
        match start.parent() {
            Some(up) if !library(up) => start = up,
            _ => break,
        }
    }
    Some(start.to_owned())
}

/// The kinds of controllers to offer: those the program has bindings for,
/// those the user chose one for, then the usual ones.
fn controller_types(manifest: Option<&Manifest>, profile: Option<&ApplicationProfile>) -> Vec<String> {
    let mut kinds: Vec<String> = Vec::new();
    let own = manifest.into_iter().flat_map(|m| m.actions.default_bindings.iter().map(|b| b.controller_type.clone()));
    let chosen = profile.into_iter().flat_map(|p| p.bindings.keys().cloned());
    let usual = CONTROLLER_TYPES.iter().map(|(name, _)| (*name).to_owned());
    for kind in own.chain(chosen).chain(usual) {
        if !kinds.contains(&kind) {
            kinds.push(kind);
        }
    }
    kinds
}

/// Take what an open dialog or the search brought.
fn collect(state: &mut State, manifest_from_profile: Option<&Path>) {
    if let Some(search) = &state.search {
        match search.try_recv() {
            Ok(found) => {
                state.search = None;
                state.searched = true;
                if state.manifest.is_none() {
                    state.manifest = found.first().and_then(|file| read_manifest(file).ok());
                }
            }
            Err(TryRecvError::Disconnected) => (state.search, state.searched) = (None, true),
            Err(TryRecvError::Empty) => {}
        }
    }
    if let Some(picking) = &state.picking_manifest {
        match picking.try_recv() {
            Ok(Some(file)) => {
                state.picking_manifest = None;
                match read_manifest(&file) {
                    Ok(manifest) => (state.manifest, state.problem) = (Some(manifest), None),
                    Err(why) => state.problem = Some(why),
                }
            }
            Ok(None) | Err(TryRecvError::Disconnected) => state.picking_manifest = None,
            Err(TryRecvError::Empty) => {}
        }
    }
    if !state.read_profile {
        state.read_profile = true;
        if let Some(file) = manifest_from_profile.filter(|_| state.manifest.is_none()) {
            match read_manifest(file) {
                Ok(manifest) => state.manifest = Some(manifest),
                Err(why) => state.problem = Some(why),
            }
        }
    }
}

/// The card on an application's page.
pub fn card(ui: &mut Ui, state: &mut State, config: &mut RuntimeConfig, key: &str, executable: Option<&str>) {
    state.about(key);
    let profile = config.applications.get(key).cloned();
    collect(state, profile.as_ref().and_then(|p| p.action_manifest.as_deref()));
    if state.manifest.is_none() && state.search.is_none() && !state.searched {
        match executable.map(Path::new).and_then(search_start) {
            Some(start) => {
                let (tx, rx) = channel();
                std::thread::spawn(move || {
                    let _ = tx.send(find_manifests(&start));
                });
                state.search = Some(rx);
            }
            None => state.searched = true,
        }
    }
    if let Some(editor) = &mut state.editor {
        match super::binding_editor::show(ui, editor) {
            super::binding_editor::Outcome::Editing => {}
            super::binding_editor::Outcome::Cancelled => state.editor = None,
            super::binding_editor::Outcome::Save => {
                let (file, binding) = (editor.target(&bindings_root(), key), editor.binding.clone());
                match save(&binding, key, &file) {
                    Ok(()) => {
                        tracing::info!(app = key, file = %file.display(), "saved a binding");
                        choose(config, key, &binding.controller_type, Some(file));
                        (state.editor, state.listed) = (None, None);
                    }
                    Err(why) => editor.problem = Some(why),
                }
            }
        }
        return;
    }
    chooser(ui, state, config, key, profile.as_ref());
}

/// The choice of a binding for each kind of controller.
fn chooser(ui: &mut Ui, state: &mut State, config: &mut RuntimeConfig, key: &str, profile: Option<&ApplicationProfile>) {
    let p = palette();
    widgets::card(ui, |ui| {
        let detail = "Which buttons do what in this application, for each kind of controller";
        widgets::card_header(ui, icons::GAME_CONTROLLER, "Controller bindings", Some(detail), |_| {});
        ui.add_space(4.0);

        // The program's actions.
        ui.horizontal(|ui| {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let button = Btn::secondary("Choose…").icon(icons::FOLDER_OPEN).small();
                let hint = "The application's list of actions, often actions.json in its folder";
                if ui.add_enabled(state.picking_manifest.is_none(), button).on_hover_text(hint).clicked() {
                    state.picking_manifest = Some(platform::pick_file("Choose the application's actions", &[("Actions", "*.json")], None));
                }
                ui.with_layout(Layout::top_down(Align::Min), |ui| {
                    ui.spacing_mut().item_spacing.y = 1.0;
                    ui.label(RichText::new("Actions").font(font::semibold(13.5)).color(p.text));
                    let text = match (&state.manifest, &state.search) {
                        (Some(manifest), _) => format!("{} actions · {}", manifest.actions.actions.len(), manifest.path.display()),
                        (None, Some(_)) => "Looking in the application's folder…".to_owned(),
                        (None, None) => "Not found. Bindings can still be chosen; to make one, choose the actions file.".to_owned(),
                    };
                    ui.add(egui::Label::new(RichText::new(text).font(font::regular(12.0)).color(p.text_dim)).truncate());
                });
            });
        });
        ui.separator();

        // The kind of controller.
        let kinds = controller_types(state.manifest.as_ref(), profile);
        if state.controller.is_empty() || !kinds.contains(&state.controller) {
            state.controller = kinds.first().cloned().unwrap_or_default();
        }
        widgets::setting_row(ui, "Controller", "The kind of controller the choice below is for", |ui| {
            egui::ComboBox::from_id_salt(("binding-controller", key)).selected_text(controller_label(&state.controller)).width(font::grown(230.0)).show_ui(
                ui,
                |ui| {
                    for kind in &kinds {
                        ui.selectable_value(&mut state.controller, kind.clone(), controller_label(kind));
                    }
                },
            );
        });
        let controller = state.controller.clone();
        ui.add_space(4.0);

        // The bindings there are.
        let chosen = profile.and_then(|p| p.bindings.get(&controller)).cloned();
        let own = state.manifest.as_ref().and_then(|m| own_binding(m, &controller));
        let about = (controller.clone(), chosen.clone());
        let stale = state.listed.as_ref().is_none_or(|listed| listed.about != about || listed.when.elapsed() > LIST_AGAIN);
        if stale {
            state.listed = Some(Listed::read(key, &controller, chosen.as_ref()));
        }
        let listed = state.listed.as_ref().map(|listed| (listed.offered.clone(), listed.problem.clone()));
        let (offered, unusable) = listed.unwrap_or_default();
        if let Some(why) = unusable {
            widgets::callout(ui, icons::WARNING, Tone::Warn, &format!("The chosen binding can't be used, so the application's own counts: {why}"));
        }
        let own_text = match &own {
            Some(file) => file.file_name().unwrap_or_default().to_string_lossy().into_owned(),
            None if state.manifest.is_some() => "It has none for this controller; the one for the most similar is used".to_owned(),
            None => "The one it brings for this controller, if any".to_owned(),
        };
        let mut new_choice: Option<Option<PathBuf>> = None;
        if option_row(ui, chosen.is_none(), "The application's own", &own_text) {
            new_choice = Some(None);
        }
        let mut edit = None;
        for candidate in &offered {
            let mut text = candidate.file.display().to_string();
            if !candidate.made_for.is_empty() && candidate.made_for != controller {
                text = format!("Made for {} · {text}", controller_label(&candidate.made_for));
            }
            if !candidate.description.is_empty() {
                text = format!("{} · {text}", candidate.description);
            }
            let selected = chosen.as_ref() == Some(&candidate.file);
            let row = ui.horizontal(|ui| {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let can_edit = state.manifest.is_some();
                    let response = ui.add_enabled(can_edit, Btn::ghost("Edit").icon(icons::PENCIL_SIMPLE).small());
                    if response.clicked() {
                        edit = Some(candidate.file.clone());
                    }
                    if !can_edit {
                        response.on_disabled_hover_text("Choose the application's actions first");
                    }
                    option_row(ui, selected, &candidate.name, &text)
                })
                .inner
            });
            if row.inner {
                new_choice = Some(Some(candidate.file.clone()));
            }
        }
        ui.add_space(4.0);

        // Making and finding bindings.
        ui.horizontal_wrapped(|ui| {
            let can_make = state.manifest.is_some();
            let response = ui.add_enabled(can_make, Btn::primary("New binding").icon(icons::PLUS).small());
            if response.clicked() {
                if let Some(manifest) = &state.manifest {
                    // A start from what is in use now; empty without anything.
                    let start = chosen.clone().or(own.clone()).and_then(|file| read_binding(&file).ok());
                    let mut binding = start.unwrap_or_else(|| Binding::new(&controller));
                    binding.controller_type = controller.clone();
                    binding.name = "My binding".to_owned();
                    state.editor = Some(Editor::new(manifest.clone(), binding, None));
                }
            }
            if !can_make {
                response.on_disabled_hover_text("Choose the application's actions first");
            }
            let button = Btn::secondary("Use a file…").icon(icons::FOLDER_OPEN).small();
            if ui.add_enabled(state.picking_binding.is_none(), button).on_hover_text("A binding file from somewhere else").clicked() {
                state.picking_binding = Some(platform::pick_file("Choose a binding", &[("Bindings", "*.json")], None));
            }
            let folder = folder_for(&bindings_root(), key);
            if folder.is_dir() && ui.add(Btn::ghost("Show folder").icon(icons::FOLDER_OPEN).small()).clicked() {
                if let Err(why) = platform::reveal_path(&folder) {
                    state.problem = Some(why);
                }
            }
        });
        if let Some(picking) = &state.picking_binding {
            match picking.try_recv() {
                Ok(Some(file)) => {
                    state.picking_binding = None;
                    match read_binding(&file) {
                        Ok(_) => new_choice = Some(Some(file)),
                        Err(why) => state.problem = Some(why),
                    }
                }
                Ok(None) | Err(TryRecvError::Disconnected) => state.picking_binding = None,
                Err(TryRecvError::Empty) => {}
            }
        }
        if let Some(file) = edit {
            match (read_binding(&file), &state.manifest) {
                (Ok(mut binding), Some(manifest)) => {
                    binding.controller_type = controller.clone();
                    // Files of OpenVRX's are changed; others are copied.
                    let mine = file.starts_with(folder_for(&bindings_root(), key)).then_some(file);
                    state.editor = Some(Editor::new(manifest.clone(), binding, mine));
                }
                (Err(why), _) => state.problem = Some(why),
                (Ok(_), None) => {}
            }
        }
        if let Some(choice) = new_choice {
            choose(config, key, &controller, choice);
        }
        if let Some(problem) = &state.problem {
            widgets::callout(ui, icons::WARNING_CIRCLE, Tone::Bad, problem);
        }
        ui.label(
            RichText::new("A running application takes a new choice, or a changed file, within a second.").font(font::regular(12.0)).color(p.text_faint),
        );
    });
}

/// A row that can be chosen; `true` when it was clicked.
fn option_row(ui: &mut Ui, selected: bool, title: &str, detail: &str) -> bool {
    let p = palette();
    let mut clicked = false;
    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
        let mut on = selected;
        if ui.radio_value(&mut on, true, "").clicked() && !selected {
            clicked = true;
        }
        ui.with_layout(Layout::top_down(Align::Min), |ui| {
            ui.spacing_mut().item_spacing.y = 1.0;
            let name = ui.add(egui::Label::new(RichText::new(title).font(font::semibold(13.5)).color(p.text)).truncate().sense(egui::Sense::click()));
            ui.add(egui::Label::new(RichText::new(detail).font(font::regular(12.0)).color(p.text_dim)).truncate()).on_hover_text(detail);
            if name.clicked() && !selected {
                clicked = true;
            }
        });
    });
    clicked
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A folder of its own; it vanishes with this.
    struct Folder(PathBuf);

    impl Folder {
        fn new(name: &str) -> Self {
            let path = std::env::temp_dir().join(format!("openvrx-ui-bindings-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&path);
            std::fs::create_dir_all(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    const ACTIONS: &str = r#"{"actions": [{"name": "/actions/main/in/fire", "type": "boolean"}],
        "default_bindings": [{"controller_type": "knuckles", "binding_url": "bindings\\index.json"}]}"#;

    #[test]
    fn a_choice_is_kept_in_the_profile_and_taken_back() {
        let mut config = RuntimeConfig::default();
        choose(&mut config, "steam.app.1", "knuckles", Some(PathBuf::from(r"C:\b\mine.json")));
        assert_eq!(config.applications["steam.app.1"].bindings["knuckles"], PathBuf::from(r"C:\b\mine.json"));
        config.applications.get_mut("steam.app.1").unwrap().world_scale = Some(2.0);
        choose(&mut config, "steam.app.1", "knuckles", None);
        assert!(config.applications["steam.app.1"].bindings.is_empty(), "the rest of the profile stays");
        config.applications.get_mut("steam.app.1").unwrap().world_scale = None;
        choose(&mut config, "steam.app.1", "knuckles", Some(PathBuf::from("x.json")));
        choose(&mut config, "steam.app.1", "knuckles", None);
        assert!(!config.applications.contains_key("steam.app.1"), "an empty profile goes");
        // It goes into the settings file the runtime reads.
        choose(&mut config, "steam.app.1", "oculus_touch", Some(PathBuf::from(r"C:\b\touch.json")));
        let text = toml::to_string(&config).unwrap();
        assert_eq!(openvrx_config::parse(&text).unwrap().applications["steam.app.1"].bindings["oculus_touch"], PathBuf::from(r"C:\b\touch.json"));
    }

    #[test]
    fn saved_bindings_are_offered_for_their_controller() {
        let root = Folder::new("saved");
        let folder = folder_for(&root.0, "steam.app.1 / odd:key");
        assert_eq!(folder.file_name().unwrap(), "steam.app.1___odd_key");
        let mut binding = Binding::new("knuckles");
        binding.name = "Fire with A".into();
        binding.add("/actions/main/in/fire", openvrx_input::editing::Use::Input {
            path: "/user/hand/left/input/a".into(),
            mode: openvrx_input::Mode::Button,
            input: "click".into(),
        });
        let file = new_file(&folder, "knuckles", &binding.name);
        assert_eq!(file.file_name().unwrap(), "knuckles_fire_with_a.json");
        save(&binding, "steam.app.1", &file).unwrap();
        assert_eq!(new_file(&folder, "knuckles", "Fire with A").file_name().unwrap(), "knuckles_fire_with_a_2.json", "the first is taken");
        save(&Binding::new("vive_controller"), "steam.app.1", &folder.join("vive.json")).unwrap();
        std::fs::write(folder.join("notes.json"), "not a binding").unwrap();

        let offered = candidates(&folder, "knuckles");
        assert_eq!(offered.len(), 1);
        assert_eq!((offered[0].name.as_str(), offered[0].file.as_path()), ("Fire with A", file.as_path()));
        assert_eq!(read_binding(&file).unwrap(), binding, "it reads as it was saved");
        assert_eq!(candidates(&folder, "vive_controller")[0].name, "vive");
        assert!(candidates(&root.0.join("none"), "knuckles").is_empty());
    }

    #[test]
    fn the_list_of_actions_is_found_in_the_programs_folder() {
        let root = Folder::new("search");
        let data = root.0.join("Game/Game_Data/StreamingAssets/SteamVR");
        std::fs::create_dir_all(&data).unwrap();
        std::fs::write(data.join("actions.json"), ACTIONS).unwrap();
        std::fs::write(data.join("bindings_knuckles.json"), "{}").unwrap();
        std::fs::write(data.join("action_notes.json"), "{ not json").unwrap();
        std::fs::write(root.0.join("Game/Game.exe"), "").unwrap();
        let start = search_start(&root.0.join("Game/Game.exe")).unwrap();
        assert_eq!(find_manifests(&start), [data.join("actions.json")]);
        // Unreal keeps its program two folders down.
        for (program, folder) in [
            ("/Games/Cube/Binaries/Win64/Cube.exe", "/Games/Cube"),
            ("/Steam/steamapps/common/Win64/x.exe", "/Steam/steamapps/common/Win64"),
            ("/Steam/steamapps/common/Cube/bin/x.exe", "/Steam/steamapps/common/Cube"),
            ("/x64/x.exe", "/x64"),
        ] {
            let path = |text: &str| if cfg!(windows) { PathBuf::from(format!("C:{}", text.replace('/', "\\"))) } else { text.into() };
            assert_eq!(search_start(&path(program)).unwrap(), path(folder));
        }

        let manifest = read_manifest(&data.join("actions.json")).unwrap();
        assert_eq!(own_binding(&manifest, "knuckles").unwrap(), data.join("bindings/index.json"));
        assert_eq!(own_binding(&manifest, "oculus_touch"), None);
        let kinds = controller_types(Some(&manifest), None);
        assert_eq!(kinds[0], "knuckles");
        assert_eq!(kinds.iter().filter(|kind| *kind == "knuckles").count(), 1);
    }
}
