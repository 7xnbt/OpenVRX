//! One VR application, and the key it is known by.

use std::path::{Path, PathBuf};

use openvrx_ipc::session::{AppApi, AppKind};
use openvrx_ipc::status::{ApplicationEntry, ApplicationSource};
use serde::{Deserialize, Serialize};

pub(crate) use crate::system::comparable;

/// A VR application on this PC.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Application {
    /// What its settings are stored under, and what
    /// [`AppLibrary::launch`](crate::AppLibrary::launch) wants.
    ///
    /// `steam.app.620980` for a Steam app, the key in its manifest for what a
    /// manifest describes, and the program's file name in lower case for what
    /// the user added.  OpenVRX tells an application its key when it starts
    /// it, so that it calls itself the same (`openvrx_client::AppIdentity`).
    /// For what it calls itself otherwise see
    /// [`other_keys`](Self::other_keys).
    pub key: String,
    /// Other keys that programs know it by, and what it calls itself when it
    /// wasn't started by OpenVRX.  Only those that no other application has.
    pub other_keys: Vec<String>,
    /// Name to show.
    pub name: String,
    /// Where it is known from.
    pub source: ApplicationSource,
    /// [`AppKind::Scene`] for a world of its own, [`AppKind::Overlay`] for
    /// panels in front of other applications.
    pub kind: AppKind,
    /// Steam says that it is a game, and not a tool.
    pub is_game: bool,
    /// The Steam app it belongs to.
    pub steam_id: Option<u32>,
    /// What is started.
    pub program: Option<PathBuf>,
    /// The rest of the command line, as its maker wrote it.
    pub arguments: String,
    /// Folder it is started in.
    pub working_folder: Option<PathBuf>,
    /// A picture for a list, wider than high when there is one like that.
    pub image: Option<PathBuf>,
    /// Large pictures for a page of its own; Steam apps only.
    pub art: crate::steam::pictures::Artwork,
    /// The VR interfaces it was found to use.  Empty when nothing is known.
    pub apis: Vec<AppApi>,
    /// Nobody says that it is a VR application.  It only has the libraries
    /// of one, and Steam's information about it is missing.
    pub guess: bool,
    /// Why OpenVRX can't start it, in words for the user.
    pub problem: Option<String>,
    /// What may go wrong when it is started, in words for the user.
    pub notes: Vec<String>,
    /// SteamVR starts it along with itself.  OpenVRX doesn't follow that: see
    /// [`AppLibrary::set_auto_launch`](crate::AppLibrary::set_auto_launch).
    pub starts_with_steamvr: bool,
}

impl Application {
    /// True when a program that calls itself `key` is this application.
    pub fn is_called(&self, key: &str) -> bool {
        self.key == key || self.other_keys.iter().any(|other| other == key)
    }

    /// True when a process that calls itself `key` and runs `program` is this
    /// application.  Programs that nobody told a key are called like their
    /// file, and other files may have the same name.
    pub fn runs_as(&self, key: &str, program: Option<&Path>) -> bool {
        let Some(program) = program.filter(|program| program_key(program) == key.to_lowercase()) else { return self.is_called(key) };
        let is_file = self.program.as_deref().is_some_and(|own| same_path(own, program));
        is_file || self.is_called(key) && self.working_folder.as_deref().is_some_and(|folder| is_inside(program, folder))
    }

    /// What the runtime tells other programs about it.  `auto_launch`: it
    /// starts with the runtime, see [`crate::AppLibrary::auto_launched`].
    /// `picture`: what the user chose to see in place of its own pictures;
    /// one whose file is gone doesn't count.
    pub fn entry(&self, running: bool, auto_launch: bool, picture: Option<&Path>) -> ApplicationEntry {
        let text = |path: &PathBuf| path.to_string_lossy().into_owned();
        let chosen = picture.filter(|path| path.is_file()).map(Path::to_path_buf);
        let shown = |own: &Option<PathBuf>| chosen.as_ref().or(own.as_ref()).map(text);
        ApplicationEntry {
            key: self.key.clone(),
            name: self.name.clone(),
            source: self.source,
            executable: self.program.as_ref().map(text),
            image: shown(&self.image),
            hero: shown(&self.art.hero),
            poster: shown(&self.art.poster),
            // It belongs on the game's own wide picture only.
            logo: self.art.logo.as_ref().filter(|_| chosen.is_none()).map(text),
            apis: self.apis.clone(),
            running,
            problem: self.problem.clone(),
            auto_launch,
            notes: self.notes.clone(),
        }
    }
}

/// The key of a Steam app.
pub(crate) fn steam_key(id: u32) -> String {
    format!("steam.app.{id}")
}

/// The key that SteamVR has for a Steam app that is an overlay.
pub(crate) fn steam_overlay_key(id: u32) -> String {
    format!("steam.overlay.{id}")
}

/// The key of a program that doesn't belong to a Steam app.
pub(crate) fn program_key(program: &Path) -> String {
    program.file_name().map_or_else(|| "unknown.exe".into(), |name| name.to_string_lossy().to_lowercase())
}

/// True when both paths mean the same file or folder, as far as their text
/// tells: Windows ignores letter case and takes both kinds of slashes, Linux
/// does neither.
pub(crate) fn same_path(a: &Path, b: &Path) -> bool {
    comparable(a) == comparable(b)
}

/// The one folder that ends with a slash itself.
const ROOT: &str = "/";

/// True when `path` is `folder` or inside of it.
pub(crate) fn is_inside(path: &Path, folder: &Path) -> bool {
    let (path, folder) = (comparable(path), comparable(folder));
    let below = |rest: &str| rest.is_empty() || folder == ROOT || rest.starts_with(std::path::MAIN_SEPARATOR);
    !folder.is_empty() && path.strip_prefix(&folder).is_some_and(below)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    #[test]
    fn paths_are_compared_like_windows_does() {
        let same = |a: &str, b: &str| same_path(Path::new(a), Path::new(b));
        assert!(same(r"C:\Games\Cube", "c:/games/CUBE/"));
        assert!(same(r"C:\Games\.\Cube\\x.exe", r"C:\Games\Other\..\Cube\x.exe"));
        assert!(same(r"\\server\share\x", r"\\SERVER\share\x"));
        assert!(!same(r"\\server\share\x", r"\server\share\x"));
        assert!(!same(r"C:\Games\Cube", r"C:\Games\Cube2"));
        assert!(same(r"C:\..\x", r"C:\..\x"));
        assert!(same("C:\\", "c:"));
    }

    #[cfg(windows)]
    #[test]
    fn a_folder_contains_what_is_below_it_only() {
        let inside = |a: &str, b: &str| is_inside(Path::new(a), Path::new(b));
        assert!(inside(r"C:\Steam\common\Game\game.exe", "c:/steam/common/game"));
        assert!(inside(r"C:\Steam\common\Game", r"C:\Steam\common\Game\"));
        assert!(!inside(r"C:\Steam\common\Game 2\game.exe", r"C:\Steam\common\Game"));
        assert!(!inside(r"C:\Steam\common\Game\..\Other\game.exe", r"C:\Steam\common\Game"));
        assert!(inside(r"D:\game.exe", r"D:\") && !inside(r"D:\game.exe", ""));
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn a_folder_on_linux_contains_what_is_below_it_only() {
        let inside = |a: &str, b: &str| is_inside(Path::new(a), Path::new(b));
        assert!(inside("/steam/common/Game/game", "/steam/common/Game/") && inside("/steam/common/Game", "/steam/common/Game"));
        assert!(!inside("/steam/common/Game 2/game", "/steam/common/Game") && !inside("/steam/common/game/game", "/steam/common/Game"));
        assert!(!inside("/steam/common/Game/../Other/game", "/steam/common/Game") && !inside("/game", ""));
        assert!(inside("/games/x", "/"));
    }

    #[test]
    fn keys_are_what_the_library_in_the_application_calls_itself() {
        assert_eq!(steam_key(620980), "steam.app.620980");
        let program = if cfg!(windows) { r"C:\Games\Cube World\CubeWorld.exe" } else { "/games/Cube World/CubeWorld.exe" };
        assert_eq!(program_key(Path::new(program)), "cubeworld.exe");
        assert_eq!(program_key(Path::new("")), "unknown.exe");
    }

    #[test]
    fn the_entry_has_everything_but_the_details() {
        let app = Application {
            key: "steam.app.1".into(),
            other_keys: vec!["one.exe".into()],
            name: "One".into(),
            source: ApplicationSource::Steam,
            kind: AppKind::Scene,
            is_game: true,
            steam_id: Some(1),
            program: Some(r"C:\one.exe".into()),
            arguments: "-vr".into(),
            working_folder: None,
            image: Some(r"C:\one.jpg".into()),
            art: Default::default(),
            apis: vec![AppApi::OpenXr],
            guess: false,
            problem: Some("broken".into()),
            notes: vec!["note".into()],
            starts_with_steamvr: false,
        };
        assert!(app.is_called("steam.app.1") && app.is_called("one.exe") && !app.is_called("One"));
        let entry = app.entry(true, true, None);
        assert_eq!((entry.key.as_str(), entry.name.as_str(), entry.source), ("steam.app.1", "One", ApplicationSource::Steam));
        assert_eq!((entry.executable.as_deref(), entry.image.as_deref()), (Some(r"C:\one.exe"), Some(r"C:\one.jpg")));
        assert_eq!((entry.apis, entry.running, entry.problem.as_deref()), (vec![AppApi::OpenXr], true, Some("broken")));
        assert!(!app.entry(false, false, None).running);
    }

    #[test]
    fn the_users_picture_takes_the_place_of_all_others_while_it_is_there() {
        let folder = crate::testing::TempFolder::new("own-picture");
        let chosen = folder.write("cat.png", b"only its name counts");
        let own = |name: &str| Some(PathBuf::from(name));
        let art = crate::steam::pictures::Artwork { hero: own("hero.jpg"), poster: own("poster.jpg"), logo: own("logo.png") };
        let app = Application {
            key: "steam.app.1".into(),
            other_keys: Vec::new(),
            name: "One".into(),
            source: ApplicationSource::Steam,
            kind: AppKind::Scene,
            is_game: true,
            steam_id: Some(1),
            program: None,
            arguments: String::new(),
            working_folder: None,
            image: own("wide.jpg"),
            art,
            apis: Vec::new(),
            guess: false,
            problem: None,
            notes: Vec::new(),
            starts_with_steamvr: false,
        };
        let shown = |picture: Option<&Path>| {
            let entry = app.entry(false, false, picture);
            [entry.image, entry.hero, entry.poster, entry.logo]
        };
        let stock = ["wide.jpg", "hero.jpg", "poster.jpg", "logo.png"].map(|name| Some(name.to_owned()));
        assert_eq!(shown(None), stock);
        let cat = Some(chosen.to_string_lossy().into_owned());
        assert_eq!(shown(Some(&chosen)), [cat.clone(), cat.clone(), cat, None]);
        std::fs::remove_file(&chosen).unwrap();
        assert_eq!(shown(Some(&chosen)), stock, "its file is gone");
    }

    #[cfg(windows)]
    #[test]
    fn a_program_with_the_same_file_name_elsewhere_is_another_one() {
        let app = Application {
            key: "cube.exe".into(),
            other_keys: Vec::new(),
            name: "Cube".into(),
            source: ApplicationSource::User,
            kind: AppKind::Scene,
            is_game: false,
            steam_id: None,
            program: Some(r"C:\Cube\cube.exe".into()),
            arguments: String::new(),
            working_folder: Some(r"C:\Cube".into()),
            image: None,
            art: Default::default(),
            apis: Vec::new(),
            guess: false,
            problem: None,
            notes: Vec::new(),
            starts_with_steamvr: false,
        };
        assert!(app.runs_as("cube.exe", Some(Path::new(r"c:\cube\CUBE.exe"))));
        assert!(app.runs_as("cube.exe", Some(Path::new(r"C:\Cube\bin\Cube.exe"))));
        assert!(!app.runs_as("cube.exe", Some(Path::new(r"D:\Old\Cube.exe"))));
        assert!(app.runs_as("cube.exe", None), "nobody knows better");
        let app = Application { key: "steam.app.1".into(), ..app };
        assert!(app.runs_as("steam.app.1", Some(Path::new(r"D:\Launcher.exe"))), "it was told the key");
        assert!(app.runs_as("cube.exe", Some(Path::new(r"C:\Cube\cube.exe"))), "started by hand");
        assert!(!app.runs_as("other.exe", Some(Path::new(r"C:\Cube\other.exe"))));
    }
}
