//! The library on a PC that the tests make up.

use openvrx_ipc::session::{AppApi, AppErrorCode, AppKind};
use openvrx_ipc::status::ApplicationSource;
use serde_json::json;

use super::*;
use crate::inspect::samples::{x64, x86};
use crate::steam::samples::{information, install};
use crate::testing::TempFolder;

/// Steam with three apps, SteamVR with three manifests.
///
/// * 1 is a game, 2 an overlay, 3 has nothing to do with VR as far as Steam
///   knows, but a manifest describes a program of it.
/// * A launcher is registered with one entry for each game that it starts.
fn pc(name: &str) -> TempFolder {
    let pc = TempFolder::new(name);
    install(&pc, "", 1, "Cube", "Cube", 4);
    install(&pc, "", 2, "Panel", "Panel", 4);
    install(&pc, "", 3, "Tracker", "Tracker", 4);
    information(
        &pc,
        &[
            (1, "name Cube openvrsupport 1", "0 { executable cube.exe arguments \"-vr\" type vr }"),
            (2, "name Panel openvroverlaysupport 1", "0 { executable panel.exe type openvroverlay }"),
            (3, "name Tracker", "0 { executable tracker.exe }"),
        ],
    );
    for program in ["Cube\\cube.exe", "Panel\\panel.exe", "Tracker\\tracker.exe"] {
        pc.write(&format!(r"steamapps\common\{program}"), x64());
    }
    pc.write(r"steamapps\common\Cube\openvr_api.dll", x64());
    pc.write(
        r"config\steamapps.vrmanifest",
        r#"{ "source": "steam", "applications": [
            { "app_key": "steam.app.1", "launch_type": "url", "url": "steam://launch/1/VR" },
            { "app_key": "steam.app.99", "launch_type": "url", "url": "steam://launch/99/VR" }
        ] }"#,
    );
    manifest(&pc, r"steamapps\common\Tracker\app.vrmanifest", &[entry("maker.tracker", "tracker.exe", "Tracker")]);
    pc.write(r"launcher\launcher.exe", x64());
    let game = |key: &str, name: &str| with(entry(key, "launcher.exe", name), "arguments", &format!("/app \"{name}\""));
    manifest(&pc, r"launcher\games.vrmanifest", &[game("launcher.one", "One"), game("launcher.two", "Two")]);
    let paths = [r"config\steamapps.vrmanifest", r"steamapps\common\Tracker\app.vrmanifest", r"launcher\games.vrmanifest"];
    let paths: Vec<PathBuf> = paths.iter().map(|path| pc.path().join(path)).collect();
    pc.write(r"config\appconfig.json", json!({ "manifest_paths": paths }).to_string());
    pc.write("openvrpaths.vrpath", json!({ "config": [pc.path().join("config")], "runtime": [], "version": 1 }).to_string());
    pc
}

/// The runtime asks from many threads.
const _: fn() = || {
    fn shared<T: Send + Sync>() {}
    shared::<AppLibrary>();
    shared::<Launched>();
};

type Properties = serde_json::Map<String, serde_json::Value>;

fn entry(key: &str, program: &str, name: &str) -> Properties {
    let entry = json!({ "app_key": key, "launch_type": "binary", "binary_path_windows": program, "strings": { "en_us": { "name": name } } });
    entry.as_object().unwrap().clone()
}

fn with(mut entry: Properties, name: &str, value: &str) -> Properties {
    entry.insert(name.into(), value.into());
    entry
}

fn manifest(pc: &TempFolder, path: &str, entries: &[Properties]) -> PathBuf {
    pc.write(path, json!({ "applications": entries }).to_string())
}

fn open(pc: &TempFolder) -> AppLibrary {
    let options = LibraryOptions {
        data: pc.path().join("data"),
        steam: Place::At(pc.path().to_owned()),
        openvr_paths: Place::At(pc.path().join("openvrpaths.vrpath")),
    };
    let library = AppLibrary::new(options);
    assert!(library.applications().is_empty() && library.registered().is_empty());
    assert_eq!(library.refresh(), []);
    library
}

fn keys(library: &AppLibrary) -> Vec<String> {
    library.applications().into_iter().map(|application| application.key).collect()
}

fn registered(library: &AppLibrary, key: &str) -> Option<RegisteredApplication> {
    let mut all = library.registered();
    let mut names: Vec<_> = all.iter().map(|one| one.key.clone()).collect();
    names.sort();
    names.dedup();
    assert_eq!(names.len(), all.len(), "two with the same key");
    all.iter().position(|one| one.key == key).map(|index| all.swap_remove(index))
}

#[test]
fn everything_that_is_installed_is_in_the_list_once() {
    let pc = pc("library");
    let library = open(&pc);
    let names: Vec<_> = library.applications().iter().map(|application| application.name.clone()).collect();
    assert_eq!(names, ["Cube", "One", "Panel", "Tracker", "Two"]);
    assert_eq!(keys(&library), ["steam.app.1", "launcher.one", "steam.app.2", "maker.tracker", "launcher.two"]);

    let cube = library.application("steam.app.1").unwrap();
    assert_eq!((cube.source, cube.kind, cube.apis.as_slice()), (ApplicationSource::Steam, AppKind::Scene, &[AppApi::OpenVr][..]));
    assert!(cube.is_called("cube.exe"));
    // It belongs to a Steam app, and Steam would start it under that name.
    let tracker = library.application("steam.app.3").unwrap();
    assert_eq!((tracker.key.as_str(), tracker.steam_id, tracker.source), ("maker.tracker", Some(3), ApplicationSource::Manifest));
    // What two may call themselves says nothing.
    assert_eq!(library.application("launcher.exe"), None);
    assert!(!library.application("launcher.one").unwrap().is_called("launcher.exe"));
    assert_eq!(library.application("steam.app.99"), None, "SteamVR's list still has a game that is gone");
}

#[test]
fn programs_see_the_keys_that_they_know_from_steamvr() {
    let pc = pc("library-registered");
    pc.write(r"config\vrappconfig\launcher.one.vrappconfig", r#"{ "autolaunch": true, "last_launch_time": "1766000000" }"#);
    let library = open(&pc);
    let cube = registered(&library, "steam.app.1").unwrap();
    let folder = pc.path().join(r"steamapps\common\Cube");
    assert_eq!((cube.name.as_str(), cube.source.as_str(), cube.arguments.as_str(), cube.hidden), ("Cube", "steam", "-vr", false));
    assert_eq!((cube.binary, cube.working_directory), (text(&folder.join("cube.exe")), text(&folder)));
    let (shown, hidden) = (registered(&library, "steam.overlay.2").unwrap(), registered(&library, "steam.app.2").unwrap());
    assert!(shown.dashboard_overlay && !shown.hidden && hidden.hidden);
    let one = registered(&library, "launcher.one").unwrap();
    assert_eq!((one.manifest, one.arguments.as_str()), (text(&pc.path().join(r"launcher\games.vrmanifest")), "/app \"One\""));
    // What SteamVR has noted is shown, but it isn't followed.
    assert_eq!((one.last_launch, one.auto_launch), (1_766_000_000, false));
    assert!(library.application("launcher.one").unwrap().starts_with_steamvr);
    assert!(!library.application("launcher.two").unwrap().starts_with_steamvr);
    assert!(library.auto_launched().is_empty());
}

fn text(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

#[test]
fn a_program_that_describes_itself_is_the_one_that_is_listed_already() {
    let pc = pc("library-same");
    let library = open(&pc);
    let entry = with(entry("maker.panel", "panel.exe", "Panel by Maker"), "arguments", "--from-vr");
    let same_key = with(super::tests::entry("steam.app.1", r"..\Cube\cube.exe", "Cube"), "action_manifest_path", "actions.json");
    let path = manifest(&pc, r"steamapps\common\Panel\app.vrmanifest", &[entry, same_key]);
    library.add_manifest(&path, true).unwrap();
    assert_eq!(library.applications().len(), 5);
    let panel = library.application("maker.panel").unwrap();
    assert_eq!((panel.key.as_str(), panel.name.as_str()), ("steam.app.2", "Panel"));
    assert_eq!(registered(&library, "maker.panel").unwrap().arguments, "--from-vr");
    let cube = registered(&library, "steam.app.1").unwrap();
    assert_eq!((cube.source.as_str(), cube.manifest), ("steam", text(&path)));
    assert!(cube.action_manifest.ends_with("actions.json"));
    // One application, one switch.
    library.set_auto_launch("maker.panel", true).unwrap();
    assert!(registered(&library, "steam.overlay.2").unwrap().auto_launch && registered(&library, "maker.panel").unwrap().auto_launch);
    assert_eq!(library.auto_launched(), ["steam.app.2"]);
    library.set_auto_launch("steam.overlay.2", false).unwrap();
    assert!(library.auto_launched().is_empty());
}

#[test]
fn manifests_are_remembered_unless_they_are_temporary() {
    let pc = pc("library-manifests");
    let library = open(&pc);
    pc.write(r"tool\tool.exe", x64());
    pc.write(r"tool\other.exe", x64());
    let kept = manifest(&pc, r"tool\kept.vrmanifest", &[entry("maker.kept", "tool.exe", "Kept")]);
    let brief = manifest(&pc, r"tool\brief.vrmanifest", &[entry("maker.brief", "other.exe", "Brief")]);
    library.add_manifest(&kept, false).unwrap();
    library.add_manifest(&brief, true).unwrap();
    assert!(registered(&library, "maker.kept").is_some() && registered(&library, "maker.brief").is_some());
    assert_eq!(library.refresh(), []);
    assert!(registered(&library, "maker.brief").is_some(), "lost by looking again");
    let again = open(&pc);
    assert!(registered(&again, "maker.kept").is_some() && registered(&again, "maker.brief").is_none());

    // Registered again, it replaces what it had.
    manifest(&pc, r"tool\kept.vrmanifest", &[entry("maker.new", "tool.exe", "New")]);
    library.add_manifest(Path::new(&text(&kept).replace('\\', "/")), true).unwrap();
    assert!(registered(&library, "maker.kept").is_none() && registered(&library, "maker.new").is_some());
    assert!(registered(&open(&pc), "maker.new").is_some(), "a kept manifest became a temporary one");

    library.remove_manifest(&kept).unwrap();
    library.remove_manifest(&brief).unwrap();
    assert!(registered(&library, "maker.new").is_none() && registered(&library, "maker.brief").is_none());
    assert_eq!(library.remove_manifest(&kept).unwrap_err().code(), AppErrorCode::NotFound);
    assert!(registered(&open(&pc), "maker.new").is_none());
}

#[test]
fn a_manifest_of_steamvr_can_be_left_out_without_changing_steamvr() {
    let pc = pc("library-forgotten");
    let library = open(&pc);
    let before = std::fs::read(pc.path().join(r"config\appconfig.json")).unwrap();
    let path = pc.path().join(r"launcher\games.vrmanifest");
    library.remove_manifest(&path).unwrap();
    assert!(registered(&library, "launcher.one").is_none());
    assert!(registered(&open(&pc), "launcher.one").is_none());
    assert!(library.remove_manifest(&path).is_err());
    library.add_manifest(&path, false).unwrap();
    assert!(registered(&open(&pc), "launcher.one").is_some());
    assert_eq!(std::fs::read(pc.path().join(r"config\appconfig.json")).unwrap(), before);
}

#[test]
fn of_two_manifests_with_the_same_key_the_latest_counts() {
    let pc = pc("library-latest");
    let library = open(&pc);
    for version in ["1", "2"] {
        pc.write(&format!(r"tool {version}\tool.exe"), x64());
        let path = manifest(&pc, &format!(r"tool {version}\app.vrmanifest"), &[entry("maker.tool", "tool.exe", version)]);
        library.add_manifest(&path, false).unwrap();
    }
    assert_eq!(registered(&library, "maker.tool").unwrap().name, "2");
    assert_eq!(registered(&open(&pc), "maker.tool").unwrap().name, "2");
}

#[test]
fn a_manifest_that_says_nothing_usable_is_refused() {
    let pc = pc("library-broken");
    let library = open(&pc);
    let refused = |path: &Path, says: &str| {
        let error = library.add_manifest(path, false).unwrap_err();
        assert_eq!(error.code(), AppErrorCode::Invalid);
        assert!(error.to_string().contains(says), "{error}");
    };
    refused(&pc.write("a.vrmanifest", "{"), "line 1");
    refused(&pc.write("b.vrmanifest", r#"{ "applications": [] }"#), "no application");
    refused(&manifest(&pc, "c.vrmanifest", &[entry("a", "gone.exe", "Gone")]), "gone.exe is missing");
    refused(Path::new("d.vrmanifest"), "full path");
    refused(&pc.path().join("e.vrmanifest"), "can't be used");
    assert!(!pc.path().join(r"data\applications.json").exists(), "something was remembered");
}

#[test]
fn the_users_programs_are_remembered_until_they_are_removed() {
    let pc = pc("library-own");
    let library = open(&pc);
    let game = pc.write(r"Games\Cube World\CubeWorld.exe", x64());
    let other = pc.write(r"Games\Copy\CUBEWORLD.EXE", x64());
    let added = library.add(&game, None).unwrap();
    assert_eq!((added.key.as_str(), added.name.as_str(), added.source), ("cubeworld.exe", "CubeWorld", ApplicationSource::User));
    assert_eq!(added.working_folder.as_deref(), game.parent());
    let second = library.add(&other, Some("  Copy ")).unwrap();
    assert_eq!((second.key.as_str(), second.name.as_str()), ("cubeworld.exe#2", "Copy"));
    // Adding it again can only give it another name.
    assert_eq!(library.add(&game, Some("Cubes")).unwrap().name, "Cubes");
    assert_eq!(library.add(&game, None).unwrap().name, "Cubes");
    library.set_auto_launch("cubeworld.exe", true).unwrap();
    let again = open(&pc);
    assert_eq!(again.application("cubeworld.exe").unwrap().name, "Cubes");
    assert_eq!((again.applications().len(), again.auto_launched()), (7, vec!["cubeworld.exe".to_owned()]));
    assert_eq!(registered(&again, "cubeworld.exe").unwrap().source, "user");

    library.remove("cubeworld.exe").unwrap();
    // Now only the other one can be meant by what both call themselves.
    assert_eq!(library.application("cubeworld.exe").unwrap().key, "cubeworld.exe#2");
    assert!(library.auto_launched().is_empty());
    assert_eq!(library.remove("cubeworld.exe").unwrap_err().code(), AppErrorCode::NotFound);
    assert_eq!(library.remove("steam.app.1").unwrap_err().code(), AppErrorCode::Invalid);
    assert_eq!(open(&pc).applications().len(), 6);
}

#[test]
fn only_what_can_be_started_is_added() {
    let pc = pc("library-add");
    let library = open(&pc);
    let reason = |path: &Path| library.add(path, None).unwrap_err().to_string();
    assert!(reason(&pc.write("old.exe", x86())).contains("32-bit"));
    assert!(reason(&pc.write("run.bat", "")).contains("only start programs"));
    assert!(reason(&pc.path().join("gone.exe")).contains("missing"));
    assert!(reason(Path::new("cube.exe")).contains("full path"));
    // What is there already doesn't get a second entry.
    for (program, key) in [(r"Panel\panel.exe", "steam.app.2"), (r"Cube\cube.exe", "steam.app.1"), (r"Tracker\tracker.exe", "maker.tracker")] {
        let path = pc.path().join(r"steamapps\common").join(program);
        assert_eq!(library.add(&path, Some("Mine")).unwrap().key, key);
    }
    assert!(!pc.path().join(r"data\applications.json").exists());
    // The launcher itself is something else than the games it starts.
    assert_eq!(library.add(&pc.path().join(r"launcher\launcher.exe"), None).unwrap().key, "launcher.exe");
    // A game that Steam doesn't call a VR application has the key that it
    // gets from Steam.
    install(&pc, "", 4, "Editor", "Editor", 4);
    let editor = pc.write(r"steamapps\common\Editor\editor.exe", x64());
    library.refresh();
    let added = library.add(&editor, None).unwrap();
    assert_eq!((added.key.as_str(), added.steam_id), ("steam.app.4", Some(4)));
    let tool = pc.write(r"steamapps\common\Editor\tool.exe", x64());
    assert_eq!(library.add(&tool, None).unwrap().key, "tool.exe");
}

#[test]
fn a_program_that_steam_calls_vr_later_is_in_the_list_once() {
    let pc = pc("library-later");
    install(&pc, "", 4, "Editor", "Editor", 4);
    let library = open(&pc);
    let (editor, tool) = (pc.write(r"steamapps\common\Editor\editor.exe", x64()), pc.write(r"steamapps\common\Editor\tool.exe", x64()));
    let apps = |executable: &str| information(&pc, &[(4, "name Editor openxrsupport 1", &format!("0 {{ executable {executable} }}"))]);
    assert_eq!(library.add(&editor, Some("Mine")).unwrap().key, "steam.app.4");
    apps("editor.exe");
    library.refresh();
    let one = library.application("steam.app.4").unwrap();
    assert_eq!((one.name.as_str(), one.source), ("Editor", ApplicationSource::Steam));
    assert_eq!(registered(&library, "steam.app.4").unwrap().source, "steam");
    // The same key, but Steam means another program by it now.
    apps("tool.exe");
    library.refresh();
    assert_eq!(library.application("steam.app.4").unwrap().program, Some(tool));
    let mine = library.application("steam.app.4#2").unwrap();
    assert_eq!((mine.name.as_str(), mine.program), ("Mine", Some(editor.clone())));
    assert_eq!(library.add(&editor, Some("Still mine")).unwrap().name, "Still mine");
    library.remove("steam.app.4#2").unwrap();
    assert_eq!(library.application("steam.app.4#2"), None);
}

#[test]
fn removing_what_steam_has_too_leaves_steams_entry_alone() {
    let pc = pc("library-both");
    install(&pc, "", 4, "Editor", "Editor", 4);
    let library = open(&pc);
    library.add(&pc.write(r"steamapps\common\Editor\editor.exe", x64()), None).unwrap();
    information(&pc, &[(4, "name Editor openxrsupport 1", "0 { executable editor.exe }")]);
    library.refresh();
    library.set_auto_launch("steam.app.4", true).unwrap();
    library.remove("steam.app.4").unwrap();
    assert_eq!(library.auto_launched(), ["steam.app.4"]);
    assert!(matches!(library.remove("steam.app.4"), Err(AppError::Invalid(_))));
}

#[test]
fn a_program_that_has_gone_stays_in_the_users_list_with_a_reason() {
    let pc = pc("library-gone");
    let library = open(&pc);
    let game = pc.write(r"Games\game.exe", x64());
    library.add(&game, None).unwrap();
    std::fs::remove_file(&game).unwrap();
    library.refresh();
    assert!(library.application("game.exe").unwrap().problem.unwrap().contains("missing"));
    library.remove("game.exe").unwrap();
}

#[test]
fn without_steam_there_are_the_users_programs() {
    let pc = TempFolder::new("library-empty");
    let options = LibraryOptions { data: pc.path().join("data"), steam: Place::Nowhere, openvr_paths: Place::Nowhere };
    let library = AppLibrary::new(options);
    assert_eq!((library.refresh(), library.applications().len()), (Vec::new(), 0));
    library.add(&pc.write("game.exe", x64()), None).unwrap();
    assert_eq!(keys(&library), ["game.exe"]);
}

#[test]
fn the_next_start_knows_what_was_found_before_it_has_searched() {
    let pc = pc("library-recall");
    let first = open(&pc);
    let own = manifest(&pc, r"launcher\more.vrmanifest", &[entry("maker.more", "launcher.exe", "More")]);
    first.add_manifest(&own, false).unwrap();
    first.add(&pc.write("game.exe", x64()), Some("Game")).unwrap();
    assert_eq!(first.refresh(), []);
    let known = (first.applications(), first.registered());
    // It must not need any of this for it.
    std::fs::rename(pc.path().join("steamapps"), pc.path().join("away")).unwrap();
    std::fs::rename(pc.path().join("config"), pc.path().join("config-away")).unwrap();

    let again = || AppLibrary::new(first.options.clone());
    let next = again();
    assert!(next.applications().is_empty());
    assert!(next.recall());
    assert_eq!((next.applications(), next.registered()), known);
    // The search has the last word.
    next.refresh();
    assert_eq!(next.application("steam.app.1"), None);
    assert!(next.recall());
    assert_eq!(next.application("steam.app.1"), None, "what this search found is not replaced");

    // A manifest that was taken back after the search doesn't come back.
    next.remove_manifest(&own).unwrap();
    let last = again();
    assert!(last.recall());
    assert_eq!(last.application("maker.more"), None);
}

#[test]
fn a_damaged_or_foreign_memory_of_the_last_search_is_not_used() {
    let pc = pc("library-recall-broken");
    let first = open(&pc);
    let file = pc.path().join("data").join("found.json");
    let text = std::fs::read_to_string(&file).unwrap();
    let recalls = || AppLibrary::new(first.options.clone()).recall();
    assert!(recalls());
    let version = format!("\"version\":\"{}\"", env!("CARGO_PKG_VERSION"));
    assert!(text.contains(&version));
    for broken in [text.replace(&version, "\"version\":\"0.0.0\""), text[..text.len() / 2].to_owned(), String::new()] {
        std::fs::write(&file, broken).unwrap();
        assert!(!recalls());
    }
    std::fs::remove_file(&file).unwrap();
    assert!(!recalls());
    first.refresh();
    assert!(recalls());
}

#[test]
fn reading_never_waits_for_a_search() {
    let pc = pc("library-locks");
    let library = open(&pc);
    let _searching = lock(&library.sources);
    assert_eq!(library.applications().len(), 5);
    assert_eq!(library.registered().len(), 6);
    library.set_auto_launch("steam.app.1", true).unwrap();
    assert_eq!(library.auto_launched(), ["steam.app.1"]);
}

#[test]
fn a_change_that_cannot_be_written_is_not_made() {
    let pc = pc("library-unwritable");
    let library = open(&pc);
    // A file where the folder would have to be.
    std::fs::remove_dir_all(pc.path().join("data")).unwrap();
    pc.write("data", "");
    let error = library.set_auto_launch("steam.app.1", true).unwrap_err();
    assert_eq!(error.code(), AppErrorCode::Internal);
    assert!(library.auto_launched().is_empty());
    assert!(library.add(&pc.write("game.exe", x64()), None).is_err());
    assert_eq!(library.application("game.exe"), None);
}

#[test]
fn what_cannot_be_started_says_why() {
    let pc = pc("library-launch");
    let library = open(&pc);
    pc.write(r"tool\tool.exe", x64());
    let link = json!({ "app_key": "maker.link", "launch_type": "url", "url": "maker://x" }).as_object().unwrap().clone();
    let mut template = entry("maker.template", "tool.exe", "Template");
    template.insert("is_template".into(), true.into());
    let mut hidden = with(entry("maker.hidden", "tool.exe", "Hidden"), "arguments", "-h");
    hidden.insert("is_hidden".into(), true.into());
    library.add_manifest(&manifest(&pc, r"tool\app.vrmanifest", &[link, template, hidden]), true).unwrap();
    assert!(keys(&library).contains(&"maker.link".to_owned()));
    assert!(!keys(&library).iter().any(|key| key == "maker.template" || key == "maker.hidden"));
    assert!(registered(&library, "maker.template").unwrap().template && registered(&library, "maker.hidden").unwrap().hidden);

    let runtime = RuntimeFiles { openxr_manifest: "x".into(), openvr_folder: "x".into(), config: "x".into(), logs: "x".into() };
    let code = |key: &str, instance: Option<&str>| library.launch_registered(key, instance, &[], "", &runtime).unwrap_err().code();
    assert_eq!(code("nobody", None), AppErrorCode::NotFound);
    assert_eq!(code("maker.link", None), AppErrorCode::NotImplemented);
    assert_eq!(code("maker.template", None), AppErrorCode::Invalid);
    assert_eq!(code("maker.hidden", Some("x")), AppErrorCode::Invalid, "it is no template");
    assert_eq!(code("maker.template", Some("a b")), AppErrorCode::Invalid);
    assert_eq!(code("maker.template", Some("steam.app.1")), AppErrorCode::AlreadyExists);
    assert_eq!(library.set_auto_launch("maker.template", true).unwrap_err().code(), AppErrorCode::Invalid);
    let error = library.launch_registered("steam.app.1", None, &[("arguments".into(), "x".into())], "", &runtime).unwrap_err();
    assert_eq!(error.code(), AppErrorCode::Invalid);
    let error = library.launch("steam.app.1", &runtime).unwrap_err();
    assert_eq!(error.code(), AppErrorCode::Internal);
    assert!(error.to_string().contains("Cube can't be started. OpenVRX's own files for OpenVR"), "{error}");
    assert_eq!(registered(&library, "steam.app.1").unwrap().last_launch, 0);
}
