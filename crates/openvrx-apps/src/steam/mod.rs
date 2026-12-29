//! VR applications installed through Steam, read from Steam's own files.
//! Steam itself isn't asked, and doesn't have to run.

mod appinfo;
mod launch_option;
pub(crate) mod pictures;

use std::collections::{BTreeMap, BTreeSet};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use openvrx_ipc::session::{AppApi, AppKind};
use openvrx_ipc::status::ApplicationSource;
use serde::{Deserialize, Serialize};

use crate::application::{same_path, steam_key, Application};
use crate::files::{below, read_text};
use crate::inspect::{files, inspect, shown, Findings};
use crate::keyvalues::{parse_text, Node};
use crate::together;
use crate::win::registry::Root;
use crate::win::Process;
use crate::ScanProblem;

/// SteamVR itself, which is the other runtime and nothing to start on this
/// one.  Steam's code looks for it under both numbers.
const STEAMVR: [u32; 2] = [250820, 330050];
/// Bit in `StateFlags` of an app that is completely installed.
const FULLY_INSTALLED: u64 = 4;

/// What Steam noted about an app in the manifest it writes for SteamVR.  Only
/// needed for apps that its information is missing about.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct Registration {
    /// Name of the app.
    pub name: Option<String>,
    /// A panel in front of other applications.
    pub overlay: bool,
    /// Uses OpenXR rather than OpenVR.
    pub openxr: bool,
}

/// What was found in Steam.
#[derive(Debug, Default, Serialize, Deserialize)]
pub(crate) struct SteamScan {
    /// The VR applications.
    pub applications: Vec<Application>,
    /// The folders of all installed apps, also of those that have nothing to
    /// do with VR.
    pub folders: Vec<(u32, PathBuf)>,
}

/// An app that Steam has installed.
#[derive(Debug, PartialEq)]
struct Installed {
    id: u32,
    name: Option<String>,
    folder: PathBuf,
    complete: bool,
    /// Branch that is installed; empty for the public one.
    branch: String,
}

/// Steam's folder, as Steam notes it in the registry.
pub(crate) fn find() -> Option<PathBuf> {
    let noted = [
        (Root::CurrentUser, r"Software\Valve\Steam", "SteamPath"),
        (Root::LocalMachine, r"SOFTWARE\WOW6432Node\Valve\Steam", "InstallPath"),
        (Root::LocalMachine, r"SOFTWARE\Valve\Steam", "InstallPath"),
    ];
    let noted: Vec<PathBuf> = noted
        .iter()
        .filter_map(|(root, key, name)| root.read_text(key, name))
        // Steam writes it with the wrong kind of slashes.
        .map(|path| Path::new(&path).components().collect())
        .collect();
    let found = noted.iter().find(|path| path.join("steamapps").is_dir())?;
    // It also writes it in lower case there, and properly in the other places.
    let proper = |path: &&PathBuf| same_path(path, found) && path.to_string_lossy().chars().any(char::is_uppercase);
    Some(noted.iter().skip(1).find(proper).unwrap_or(found).clone())
}

/// True when Steam is running.  Games that use Steam's library look at the
/// same note to find out.
pub(crate) fn is_running() -> bool {
    let id = match Root::CurrentUser.read(r"Software\Valve\Steam\ActiveProcess", "pid") {
        Ok(value) => value.and_then(|value| value.number()).unwrap_or(0),
        Err(error) => {
            tracing::debug!(%error, "it is unknown whether Steam is running");
            0
        }
    };
    // Windows may have given the number to another process since.
    let program = (id != 0).then(|| Process::open(id)?.program()).flatten();
    program.is_some_and(|program| shown(&program).eq_ignore_ascii_case("steam.exe"))
}

/// Find the VR applications below Steam's folder and in its other libraries.
pub(crate) fn scan(steam: &Path, registered: &BTreeMap<u32, Registration>, problems: &mut Vec<ScanProblem>) -> SteamScan {
    let mut installed: BTreeMap<u32, Installed> = BTreeMap::new();
    for library in libraries(steam, problems) {
        for app in installed_in(&library, problems) {
            // Moving an app to another drive can leave its old entry behind.
            let better = installed.get(&app.id).is_none_or(|other| !other.complete || !other.folder.is_dir());
            if better {
                installed.insert(app.id, app);
            }
        }
    }
    for id in STEAMVR {
        installed.remove(&id);
    }
    let ids: BTreeSet<u32> = installed.keys().copied().collect();
    let information = appinfo::read(steam, &ids, problems);
    let apps: Vec<&Installed> = installed.values().collect();
    let found = together::each(&apps, |app| application(steam, app, information.get(&app.id), registered.get(&app.id)));
    let applications = found.into_iter().flatten().collect();
    SteamScan { applications, folders: installed.into_values().map(|app| (app.id, app.folder)).collect() }
}

/// The folders Steam installs games in (`steamapps\common` of each of its
/// libraries), for those that look for things games bring along.
pub fn game_folders() -> Vec<PathBuf> {
    let Some(steam) = find() else { return Vec::new() };
    let mut problems = Vec::new();
    libraries(&steam, &mut problems).into_iter().map(|library| library.join("steamapps").join("common")).filter(|folder| folder.is_dir()).collect()
}

/// The folders that Steam installs apps in.
fn libraries(steam: &Path, problems: &mut Vec<ScanProblem>) -> Vec<PathBuf> {
    let mut libraries = vec![steam.to_owned()];
    let path = steam.join("steamapps").join("libraryfolders.vdf");
    let list = match read_text(&path).map_err(|e| (e.kind(), e.to_string())) {
        Ok(text) => parse_text(&text),
        // With a single library there may be no list.
        Err((ErrorKind::NotFound, _)) => return libraries,
        Err((_, error)) => Err(error),
    };
    let list = match list {
        Ok(list) => list,
        Err(error) => {
            problems.push(ScanProblem::new(&path, format!("Steam's list of its libraries can't be read: {error}")));
            return libraries;
        }
    };
    for entry in list.get("libraryfolders").map_or(&[][..], Node::nodes) {
        if entry.name.parse::<u32>().is_err() {
            continue;
        }
        // Older versions have the path right there instead of in a list.
        let Some(folder) = entry.text("path").or_else(|| entry.as_text()) else { continue };
        let folder = PathBuf::from(folder.as_ref());
        if libraries.iter().any(|known| same_path(known, &folder)) {
            continue;
        }
        if folder.join("steamapps").is_dir() {
            libraries.push(folder);
        } else {
            problems.push(ScanProblem::new(&folder, "A Steam library is missing. Is its drive connected?".into()));
        }
    }
    libraries
}

/// The apps in one library.
fn installed_in(library: &Path, problems: &mut Vec<ScanProblem>) -> Vec<Installed> {
    let folder = library.join("steamapps");
    let mut apps = Vec::new();
    for path in files(&folder) {
        // Leftovers of interrupted writes have names that go on after `.acf`.
        let name = shown(&path).to_ascii_lowercase();
        let Some(id) = name.strip_prefix("appmanifest_").and_then(|rest| rest.strip_suffix(".acf")) else { continue };
        let Ok(id) = id.parse::<u32>() else { continue };
        let app = read_text(&path).map_err(|e| e.to_string()).and_then(|text| parse_text(&text)).and_then(|root| installed(id, &folder, &root));
        match app {
            Ok(app) => apps.push(app),
            Err(error) => problems.push(ScanProblem::new(&path, format!("Steam's note about the installed app {id} can't be read: {error}"))),
        }
    }
    apps
}

fn installed(id: u32, steamapps: &Path, root: &Node) -> Result<Installed, String> {
    let state = root.get("AppState").ok_or("it has no AppState")?;
    let folder = state.text("installdir").ok_or("it doesn't name the app's folder")?;
    let branch = ["MountedConfig", "UserConfig"].iter().find_map(|list| state.get(list)?.text("BetaKey"));
    Ok(Installed {
        id,
        // Steam fills in this name until it knows the real one.
        name: state.text("name").map(|name| name.trim().to_owned()).filter(|name| *name != format!("appid_{id}")),
        folder: below(&steamapps.join("common"), &folder),
        complete: state.number("StateFlags").is_some_and(|flags| flags & FULLY_INSTALLED != 0),
        branch: branch.unwrap_or_default().into_owned(),
    })
}

/// Describe an app, or nothing when it isn't for VR.
fn application(steam: &Path, app: &Installed, info: Option<&Node>, registered: Option<&Registration>) -> Option<Application> {
    let mut found = Application {
        key: steam_key(app.id),
        other_keys: Vec::new(),
        name: String::new(),
        source: ApplicationSource::Steam,
        kind: AppKind::Scene,
        is_game: info.and_then(|info| info.at(&["common", "type"])?.as_text()).is_some_and(|kind| ["game", "demo"].contains(&kind.trim().to_ascii_lowercase().as_str())),
        steam_id: Some(app.id),
        program: None,
        arguments: String::new(),
        working_folder: Some(app.folder.clone()),
        image: pictures::find(steam, app.id, info),
        art: pictures::artwork(steam, app.id),
        apis: Vec::new(),
        guess: false,
        problem: None,
        notes: Vec::new(),
        starts_with_steamvr: false,
    };
    let mut name = None;
    let findings = match info {
        Some(info) => {
            if !launch_option::is_vr(info) {
                return None;
            }
            name = info.at(&["common", "name"]).and_then(Node::as_text).map(|name| name.trim().to_owned());
            found.apis = supported(info);
            match launch_option::choose(info, &app.branch) {
                Ok(option) => {
                    found.kind = option.kind;
                    found.arguments = option.arguments;
                    if let Some(folder) = option.working_folder {
                        found.working_folder = Some(below(&app.folder, &folder));
                    }
                    if option.executable.contains("://") {
                        Findings::problem("Steam starts it through a link, and OpenVRX can only start programs.".into())
                    } else {
                        let program = below(&app.folder, &option.executable);
                        let findings = if program.is_file() || !app.complete {
                            inspect(&program, Some(&app.folder))
                        } else {
                            Findings::problem(format!("Its program {} is missing. Let Steam check the game's files.", shown(&program)))
                        };
                        found.program = Some(program);
                        findings
                    }
                }
                Err(reason) => Findings::problem(reason),
            }
        }
        // Steam's information is missing: its manifest for SteamVR and the
        // app's files have to do.
        None => {
            let program = likely_program(&app.folder);
            let findings = program.as_ref().map(|program| inspect(program, Some(&app.folder)));
            found.program = program;
            found.guess = registered.is_none();
            if let Some(registered) = registered {
                name = registered.name.clone();
                found.kind = if registered.overlay { AppKind::Overlay } else { AppKind::Scene };
                found.apis = vec![if registered.openxr { AppApi::OpenXr } else { AppApi::OpenVr }];
            } else if findings.as_ref().is_none_or(|findings| findings.apis.is_empty()) {
                return None;
            }
            findings.unwrap_or_else(|| Findings::problem("Steam's information about it is missing. Start Steam, then look again.".into()))
        }
    };
    let names = [name, app.name.clone(), Some(shown(&app.folder))];
    found.name = names.into_iter().flatten().find(|name| !name.is_empty()).unwrap_or_else(|| found.key.clone());
    // Files are better evidence than flags: those say what the app supports
    // in all of its modes.
    if !findings.apis.is_empty() {
        found.apis = findings.apis;
    }
    found.notes = findings.notes;
    found.problem = if app.complete { findings.problem } else { Some("Steam hasn't finished installing it.".into()) };
    Some(found)
}

/// The interfaces that an app supports according to Steam.
fn supported(info: &Node) -> Vec<AppApi> {
    let Some(common) = info.get("common") else {
        return Vec::new();
    };
    let mut apis = Vec::new();
    if common.flag("openvrsupport") || common.flag("openvroverlaysupport") {
        apis.push(AppApi::OpenVr);
    }
    if common.flag("openxrsupport") {
        apis.push(AppApi::OpenXr);
    }
    apis
}

/// The program that starts an app, when there is only one it can be.
fn likely_program(folder: &Path) -> Option<PathBuf> {
    // Programs that come with engines and installers.
    const HELPERS: [&str; 7] = ["crash", "unins", "redist", "setup", "install", "start_protected_game", "update"];
    let mut programs: Vec<PathBuf> = files(folder)
        .filter(|path| {
            let name = shown(path).to_ascii_lowercase();
            name.ends_with(".exe") && !HELPERS.iter().any(|helper| name.contains(helper))
        })
        .collect();
    if programs.len() > 1 {
        // Unity's data folder has the name of the game's program.
        programs.retain(|program| program.file_stem().is_some_and(|stem| folder.join(format!("{}_Data", stem.to_string_lossy())).is_dir()));
    }
    match programs.len() {
        1 => programs.pop(),
        _ => None,
    }
}

/// Writes a small Steam installation for tests.
#[cfg(test)]
pub(crate) mod samples {
    use super::appinfo::samples::shard;
    use super::*;
    use crate::testing::TempFolder;

    /// Where the library in `folder` (empty for Steam's own) notes an app.
    pub fn install(steam: &TempFolder, library: &str, id: u32, name: &str, folder: &str, flags: u32) {
        let text = format!(
            "\"AppState\"\n{{\n\
             \t\"appid\"\t\t\"{id}\"\n\t\"name\"\t\t\"{name}\"\n\t\"StateFlags\"\t\t\"{flags}\"\n\t\"installdir\"\t\t\"{folder}\"\n}}\n"
        );
        steam.write(&format!(r"{library}steamapps\appmanifest_{id}.acf"), text);
    }

    /// Write what Steam knows about apps: the inside of `common` and of
    /// `config/launch` as text.
    pub fn information(steam: &TempFolder, apps: &[(u32, &str, &str)]) {
        let apps: Vec<(u32, Node)> = apps
            .iter()
            .map(|(id, common, launch)| {
                let text = format!("appinfo {{ appid {id} common {{ {common} }} config {{ launch {{ {launch} }} }} }}");
                (*id, parse_text(&text).expect("a sample that can be read").nodes()[0].clone())
            })
            .collect();
        steam.write(r"appcache\appinfo\appinfo_00.vdf", shard(0, &apps));
    }
}

#[cfg(test)]
mod tests {
    use super::samples::{information, install};
    use super::*;
    use crate::inspect::samples::{protected, x64, x86};
    use crate::testing::TempFolder;

    fn look(steam: &TempFolder) -> (SteamScan, Vec<ScanProblem>) {
        let mut problems = Vec::new();
        let scan = scan(steam.path(), &BTreeMap::new(), &mut problems);
        (scan, problems)
    }

    #[test]
    fn vr_apps_of_all_libraries_are_found_and_ordinary_ones_are_not() {
        let steam = TempFolder::new("steam");
        let other = steam.path().join("Other Drive");
        let list = format!(
            "\"libraryfolders\"\n{{\n\"0\" {{ \"path\" \"{}\" }}\n\
             \"1\" {{ \"path\" \"{}\" \"apps\" {{ \"2\" \"5\" }} }}\n\"contentstatsid\" \"-1\"\n}}",
            steam.path().display().to_string().replace('\\', "\\\\").to_uppercase(),
            other.display().to_string().replace('\\', "\\\\"),
        );
        steam.write(r"steamapps\libraryfolders.vdf", list);
        install(&steam, "", 1, "appid_1", "Cube", 4);
        install(&steam, "Other Drive\\", 2, "Panel", "Panel Tool", 6);
        install(&steam, "Other Drive\\", 3, "Flat", "Flat", 4);
        install(&steam, "", 250820, "SteamVR", "SteamVR", 4);
        information(
            &steam,
            &[
                (1, "name \"Cube World\" type Game openxrsupport 1", r#"0 { executable "Cube.exe" arguments "-vr \"a b\"" type vr }"#),
                (2, "openvroverlaysupport 1", r#"0 { executable "bin/panel.exe" type openvroverlay workingdir "bin/" }"#),
                (3, "name Flat", "0 { executable flat.exe }"),
                (250820, "name SteamVR openvrsupport 1", "0 { executable vr.exe type vr }"),
            ],
        );
        steam.write(r"steamapps\common\Cube\Cube.exe", x64());
        steam.write(r"Other Drive\steamapps\common\Panel Tool\bin\panel.exe", x64());
        steam.write(r"Other Drive\steamapps\common\Panel Tool\bin\openvr_api.dll", x64());
        // An ordinary game that only ships the library isn't a VR application.
        steam.write(r"Other Drive\steamapps\common\Flat\flat.exe", x64());
        steam.write(r"Other Drive\steamapps\common\Flat\openxr_loader.dll", x64());
        steam.write(r"steamapps\appmanifest_4.acf.123.tmp", b"half of a manif");
        let cube_picture = steam.write(r"appcache\librarycache\1\header.jpg", b"picture");

        let (scan, problems) = look(&steam);
        assert_eq!(problems, []);
        let cube = steam.path().join(r"steamapps\common\Cube");
        assert_eq!(
            scan.applications[0],
            Application {
                key: "steam.app.1".into(),
                other_keys: Vec::new(),
                name: "Cube World".into(),
                source: ApplicationSource::Steam,
                kind: AppKind::Scene,
                is_game: true,
                steam_id: Some(1),
                program: Some(cube.join("Cube.exe")),
                arguments: r#"-vr "a b""#.into(),
                // Steam's rule: the app's folder, not the program's.
                working_folder: Some(cube),
                image: Some(cube_picture),
                art: Default::default(),
                apis: vec![AppApi::OpenXr],
                guess: false,
                problem: None,
                notes: Vec::new(),
                starts_with_steamvr: false,
            }
        );
        let panel = &scan.applications[1];
        assert_eq!((panel.name.as_str(), panel.kind, panel.problem.as_deref()), ("Panel", AppKind::Overlay, None));
        assert_eq!(panel.apis, [AppApi::OpenVr]);
        assert!(same_path(panel.working_folder.as_ref().unwrap(), &other.join(r"steamapps\common\Panel Tool\bin")));
        assert_eq!(scan.applications.len(), 2);
        assert_eq!(scan.folders.iter().map(|(id, _)| *id).collect::<Vec<_>>(), [1, 2, 3]);
    }

    #[test]
    fn what_keeps_an_app_from_starting_is_said() {
        let steam = TempFolder::new("steam-problems");
        let entry = |id: u32| (id, "openvrsupport 1", "0 { executable game.exe type vr }");
        for (id, flags) in [(1, 1026), (2, 4), (3, 4), (4, 4)] {
            install(&steam, "", id, &format!("Game {id}"), &format!("Game {id}"), flags);
        }
        information(&steam, &[entry(1), entry(2), entry(3), (4, "openvrsupport 1", "0 { executable \"com.maker://run/4\" type vr }")]);
        steam.write(r"steamapps\common\Game 3\game.exe", x86());
        let (scan, problems) = look(&steam);
        assert_eq!(problems, []);
        let reasons: Vec<_> = scan.applications.iter().map(|app| app.problem.clone().unwrap()).collect();
        for (reason, says) in reasons.iter().zip(["hasn't finished", "game.exe is missing", "32-bit", "through a link"]) {
            assert!(reason.contains(says), "{reason:?} doesn't say {says:?}");
        }
        steam.write(r"steamapps\common\Game 2\game.exe", protected());
        let (scan, _) = look(&steam);
        assert_eq!((scan.applications[1].problem.as_deref(), scan.applications[1].notes.len()), (None, 1));
    }

    #[test]
    fn broken_files_cost_one_app_and_are_reported() {
        let steam = TempFolder::new("steam-broken");
        steam.write(r"steamapps\libraryfolders.vdf", "\"libraryfolders\" { \"1\" { \"path\" \"X:\\\\gone\" } }");
        install(&steam, "", 1, "One", "One", 4);
        steam.write(r"steamapps\appmanifest_2.acf", "\"AppState\" { \"appid\" ");
        steam.write(r"steamapps\appmanifest_3.acf", "\"AppState\" { \"appid\" \"3\" }");
        steam.write(r"steamapps\common\One\one.exe", x64());
        information(&steam, &[(1, "openvrsupport 1", "0 { executable one.exe }")]);
        let (scan, problems) = look(&steam);
        assert_eq!(scan.applications.len(), 1);
        let messages: Vec<String> = problems.iter().map(ToString::to_string).collect();
        assert_eq!(messages.len(), 3, "{messages:?}");
        assert!(messages[0].contains("drive connected") && messages[0].contains("gone"), "{messages:?}");
        assert!(messages.iter().any(|m| m.contains("appmanifest_2")) && messages.iter().any(|m| m.contains("doesn't name the app's folder")));

        steam.write(r"steamapps\libraryfolders.vdf", "}");
        let (scan, problems) = look(&steam);
        assert_eq!((scan.applications.len(), problems.len()), (1, 3));
    }

    #[test]
    fn without_steams_information_the_files_decide_and_it_is_called_a_guess() {
        let steam = TempFolder::new("steam-guess");
        for id in 1..=4 {
            install(&steam, "", id, &format!("Game {id}"), &format!("Game {id}"), 4);
        }
        steam.write(r"steamapps\common\Game 1\Game.exe", x64());
        steam.write(r"steamapps\common\Game 1\UnityCrashHandler64.exe", x64());
        steam.write(r"steamapps\common\Game 1\Game_Data\Plugins\x86_64\openxr_loader.dll", x64());
        steam.write(r"steamapps\common\Game 2\game.exe", x64());
        steam.write(r"steamapps\common\Game 3\one.exe", x64());
        steam.write(r"steamapps\common\Game 3\two.exe", x64());
        let registered = BTreeMap::from([(3, Registration { name: Some("Third".into()), overlay: true, openxr: false })]);
        let mut problems = Vec::new();
        let found = scan(steam.path(), &registered, &mut problems).applications;
        assert_eq!(problems, []);
        assert_eq!(found.iter().map(|app| (app.name.as_str(), app.guess)).collect::<Vec<_>>(), [("Game 1", true), ("Third", false)]);
        assert!(found[0].program.as_ref().unwrap().ends_with("Game.exe"));
        assert_eq!((found[0].apis.as_slice(), found[0].problem.as_deref()), (&[AppApi::OpenXr][..], None));
        assert_eq!((found[1].kind, found[1].apis.as_slice()), (AppKind::Overlay, &[AppApi::OpenVr][..]));
        assert!(found[1].problem.as_ref().unwrap().contains("Start Steam"));
    }

    #[test]
    fn of_two_notes_about_an_app_the_complete_one_counts() {
        let steam = TempFolder::new("steam-twice");
        let other = steam.path().join("Second").display().to_string().replace('\\', "\\\\");
        // The way older versions wrote the list.
        steam.write(r"steamapps\libraryfolders.vdf", format!("\"LibraryFolders\" {{ \"TimeNextStatsReport\" \"1\" \"1\" \"{other}\" }}"));
        install(&steam, "", 1, "Moved", "Moved", 4);
        install(&steam, "Second\\", 1, "Moved", "Moved", 4);
        steam.write(r"Second\steamapps\common\Moved\game.exe", x64());
        information(&steam, &[(1, "openvrsupport 1", "0 { executable game.exe }")]);
        let (scan, problems) = look(&steam);
        assert_eq!(problems, []);
        assert_eq!(scan.applications[0].problem, None);
        assert!(scan.applications[0].program.as_ref().unwrap().to_string_lossy().contains("Second"));
    }
}
