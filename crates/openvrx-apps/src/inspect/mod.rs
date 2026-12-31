//! What the files in an application's folder tell about it: which VR
//! interfaces it has the libraries of, and what may keep it from running on
//! OpenVRX.  Nothing is started or loaded for that, and only the usual places
//! are looked at, so that a large game doesn't cost more than a small one.

#[cfg(any(target_os = "linux", target_os = "macos"))]
mod linux;
mod pe;
#[cfg(windows)]
mod windows;

use std::path::{Path, PathBuf};

use openvrx_ipc::session::AppApi;
pub(crate) use pe::Machine;
use serde::{Deserialize, Serialize};

use crate::files::below;
#[cfg(any(target_os = "linux", target_os = "macos"))]
use linux as system;
use system::headers;
pub(crate) use system::unsuitable;
#[cfg(windows)]
use windows as system;

/// Files and folders that give away a program that checks what is loaded
/// into the game.
const GUARDS: [(&str, &str); 3] =
    [("EasyAntiCheat", "Easy Anti-Cheat"), ("start_protected_game.exe", "Easy Anti-Cheat"), ("BattlEye", "BattlEye")];

/// What was found out about a program.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub(crate) struct Findings {
    /// The interfaces whose libraries are there.  Empty doesn't mean that it
    /// uses none: the OpenXR loader can be part of the program itself.
    pub apis: Vec<AppApi>,
    /// Why OpenVRX can't start it.
    pub problem: Option<String>,
    /// What may go wrong when it is started.
    pub notes: Vec<String>,
}

impl Findings {
    /// Nothing but a reason why it can't be started.
    pub fn problem(reason: String) -> Self {
        Self { problem: Some(reason), ..Self::default() }
    }
}

/// Look at `program` and around it.  `install` is the folder of the whole
/// application when that is known.
pub(crate) fn inspect(program: &Path, install: Option<&Path>) -> Findings {
    unsuitable(program).map_or_else(|| look_into(program, install), Findings::problem)
}

/// The same for a program of a Steam app.
pub(crate) fn inspect_for_steam(program: &Path, install: Option<&Path>) -> Findings {
    system::unsuitable_for_steam(program).map_or_else(|| look_into(program, install), Findings::problem)
}

fn look_into(program: &Path, install: Option<&Path>) -> Findings {
    let headers = match headers(program) {
        Ok(Some(headers)) => headers,
        Ok(None) => return Findings::problem(format!("{} {}.", shown(program), system::NO_PROGRAM)),
        Err(error) => return Findings::problem(format!("{} can't be read: {error}", shown(program))),
    };
    let places = places(program, install);
    let mut findings = Findings::default();
    let mut has_64_bit = false;
    for (api, library) in system::LIBRARIES {
        let machines: Vec<Machine> = places.folders.iter().filter_map(|folder| machine_of(&folder.join(library))).collect();
        if !machines.is_empty() {
            if !findings.apis.contains(&api) {
                findings.apis.push(api);
            }
            has_64_bit |= machines.contains(&Machine::X64);
        }
    }
    findings.problem = match headers.machine {
        // A 32-bit program may only be there to start the 64-bit one.
        Machine::X86 if !has_64_bit => Some("It is a 32-bit program, and OpenVRX only has libraries for 64-bit programs.".into()),
        Machine::X64 | Machine::X86 => None,
        Machine::Other => Some("It is made for another kind of processor.".into()),
    };
    let guard = GUARDS.iter().find(|(file, _)| places.folders.iter().any(|folder| folder.join(file).exists()));
    if let Some((_, name)) = guard {
        findings.notes.push(format!("{name} watches over this application and may refuse OpenVRX's libraries."));
    }
    // Where Steam starts its games itself that changes nothing.
    let is_wrapped = |path: &PathBuf| matches!(pe::headers(path), Ok(Some(headers)) if headers.steam_protection);
    let wrapped = cfg!(windows) && (headers.steam_protection || places.programs.iter().any(is_wrapped));
    if wrapped {
        findings.notes.push("Steam's copy protection may start it a second time through Steam, and then it runs without OpenVRX.".into());
    }
    findings
}

/// The file's name, for a message.
pub(crate) fn shown(path: &Path) -> String {
    path.file_name().map_or_else(|| path.display().to_string(), |name| name.to_string_lossy().into_owned())
}

/// What kind of processor a library is for; `None` when there is none.
fn machine_of(library: &Path) -> Option<Machine> {
    if !library.is_file() {
        return None;
    }
    match headers(library) {
        Ok(headers) => headers.map(|headers| headers.machine),
        Err(error) => {
            tracing::debug!(path = %library.display(), %error, "a library can't be read");
            None
        }
    }
}

/// Where to look.
struct Places {
    /// Folders that may hold libraries and guards.
    folders: Vec<PathBuf>,
    /// Programs that the given one may be there to start.
    programs: Vec<PathBuf>,
}

fn places(program: &Path, install: Option<&Path>) -> Places {
    let Some(folder) = program.parent() else {
        return Places { folders: Vec::new(), programs: Vec::new() };
    };
    let mut folders = vec![folder.to_owned()];
    folders.extend(install.filter(|install| *install != folder).map(Path::to_owned));
    folders.extend(system::PLAIN_PLACES.map(|place| below(folder, place)));
    let mut programs = Vec::new();
    for inner in subfolders(folder) {
        let name = shown(&inner);
        // Unity: `Game.exe` with `Game_Data`.
        if let Some(stem) = name.len().checked_sub("_Data".len()).and_then(|at| name.split_at_checked(at)) {
            if stem.1.eq_ignore_ascii_case("_Data") {
                let plugins = inner.join("Plugins");
                folders.extend([plugins.join("x86_64"), plugins.join("x86"), plugins]);
                programs.push(folder.join(format!("{}.exe", stem.0)));
            }
        }
        // Unreal: a small program in front, the game in `Game\Binaries\Win64`.
        let binaries = below(&inner, r"Binaries\Win64");
        if binaries.is_dir() {
            programs.extend(files(&binaries).filter(|path| shown(path).to_ascii_lowercase().ends_with("-shipping.exe")));
            folders.push(binaries);
        }
    }
    // Unreal: the engine's own folder is beside the small program, and three
    // levels above the game.
    for above in folder.ancestors().take(4) {
        let engine = below(above, r"Engine\Binaries\ThirdParty");
        if engine.is_dir() {
            folders.push(below(&engine, r"OpenXR\win64"));
            folders.extend(subfolders(&engine.join("OpenVR")).map(|version| version.join("Win64")));
            if cfg!(target_os = "linux") {
                folders.push(engine.join("OpenXR/linux/x86_64-unknown-linux-gnu"));
                folders.extend(subfolders(&engine.join("OpenVR")).map(|version| version.join("linux64")));
            }
            break;
        }
        if install == Some(above) {
            break;
        }
    }
    Places { folders, programs }
}

fn entries(folder: &Path) -> impl Iterator<Item = std::fs::DirEntry> {
    // A folder that isn't there or can't be read has nothing to find.
    std::fs::read_dir(folder).into_iter().flatten().flatten()
}

fn subfolders(folder: &Path) -> impl Iterator<Item = PathBuf> {
    entries(folder).filter(|entry| entry.file_type().is_ok_and(|kind| !kind.is_file())).map(|entry| entry.path())
}

/// The files of a folder.
pub(crate) fn files(folder: &Path) -> impl Iterator<Item = PathBuf> {
    entries(folder).filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_file())).map(|entry| entry.path())
}

/// Makes programs and libraries for tests; they couldn't run.
#[cfg(test)]
pub(crate) mod samples {
    use super::pe::{sample, Machine};

    /// The front of a program for Linux, for this kind of processor.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    pub fn elf(machine: u16) -> Vec<u8> {
        let mut data = b"\x7FELF\x02\x01\x01".to_vec();
        data.resize(18, 0);
        data.extend(machine.to_le_bytes());
        data.resize(64, 0);
        data
    }

    /// A 64-bit program or library.
    pub fn x64() -> Vec<u8> {
        sample(Machine::X64, None, &[b".text\0\0\0"])
    }

    /// A 32-bit one.
    pub fn x86() -> Vec<u8> {
        sample(Machine::X86, None, &[b".text\0\0\0"])
    }

    /// A .NET program that runs as 64-bit, though its headers look 32-bit.
    pub fn dotnet() -> Vec<u8> {
        sample(Machine::X86, Some(1), &[b".text\0\0\0"])
    }

    /// A 64-bit program with Steam's copy protection.
    pub fn protected() -> Vec<u8> {
        sample(Machine::X64, None, &[b".text\0\0\0", b".bind\0\0\0"])
    }
}

#[cfg(test)]
mod tests {
    #[cfg(windows)]
    use super::samples::protected;
    use super::samples::{dotnet, x64, x86};
    use super::*;
    use crate::testing::TempFolder;
    use openvrx_ipc::session::AppApi::{OpenVr, OpenXr};

    /// Make the files and look at the first one.
    fn look(files: &[(&str, Vec<u8>)]) -> Findings {
        let folder = TempFolder::new("inspect");
        for (name, content) in files {
            folder.write(name, content);
        }
        inspect_for_steam(&folder.at(files[0].0), Some(folder.path()))
    }

    #[test]
    fn libraries_are_found_beside_the_program_and_where_engines_put_them() {
        assert_eq!(look(&[("tool.exe", x64())]), Findings::default());
        assert_eq!(look(&[("tool.exe", x64()), ("openvr_api.dll", x64())]).apis, [OpenVr]);
        assert_eq!(look(&[("tool.exe", x64()), (r"bin\win64\openxr_loader.dll", x64())]).apis, [OpenXr]);
        let unity = look(&[
            ("Game.exe", x64()),
            (r"Game_Data\Plugins\x86_64\openvr_api.dll", x64()),
            (r"Game_Data\Plugins\x86_64\openxr_loader.dll", x64()),
        ]);
        assert_eq!(unity.apis, [OpenVr, OpenXr]);
        assert_eq!(look(&[("Old.exe", x64()), (r"Old_Data\Plugins\openvr_api.dll", x64())]).apis, [OpenVr]);
        for program in ["Game.exe", r"Game\Binaries\Win64\Game-Win64-Shipping.exe"] {
            let unreal = look(&[
                (program, x64()),
                (r"Engine\Binaries\ThirdParty\OpenVR\OpenVRv1_5_17\Win64\openvr_api.dll", x64()),
                (r"Engine\Binaries\ThirdParty\OpenXR\win64\openxr_loader.dll", x64()),
            ]);
            assert_eq!(unreal.apis, [OpenVr, OpenXr], "{program}");
        }
    }

    #[test]
    fn nothing_above_the_applications_folder_is_looked_at() {
        let folder = TempFolder::new("inspect-above");
        folder.write(r"Engine\Binaries\ThirdParty\OpenXR\win64\openxr_loader.dll", x64());
        let program = folder.write(r"Other\tool.exe", x64());
        assert!(inspect_for_steam(&program, Some(&folder.path().join("Other"))).apis.is_empty());
    }

    #[test]
    fn a_32_bit_program_is_a_problem_unless_it_starts_a_64_bit_one() {
        let narrow = look(&[("game.exe", x86()), ("openvr_api.dll", x86())]);
        assert!(narrow.problem.unwrap().contains("32-bit"));
        assert!(look(&[("game.exe", x86())]).problem.is_some());
        let launcher = look(&[("launch.exe", x86()), (r"Game_Data\Plugins\x86_64\openvr_api.dll", x64())]);
        assert_eq!((launcher.problem, launcher.apis), (None, vec![OpenVr]));
        assert_eq!(look(&[("launch.exe", dotnet())]).problem, None);
        // Both kinds are there, as in old Unity games.
        let both = look(&[
            ("game.exe", x86()),
            (r"game_Data\Plugins\x86\openvr_api.dll", x86()),
            (r"game_Data\Plugins\x86_64\openvr_api.dll", x64()),
        ]);
        assert_eq!(both.problem, None);
    }

    #[cfg(windows)]
    #[test]
    fn what_is_no_program_is_a_problem() {
        assert!(look(&[("start.bat", b"echo".to_vec())]).problem.unwrap().contains("start.bat"));
        assert!(look(&[("game.exe", b"not one".to_vec())]).problem.unwrap().contains("not a Windows program"));
        let missing = inspect(Path::new(r"C:\does not exist\game.exe"), None);
        assert!(missing.problem.unwrap().contains("missing"));
        assert!(inspect(Path::new(""), None).problem.is_some());
    }

    #[cfg(windows)]
    #[test]
    fn copy_protection_and_anti_cheat_are_noted() {
        assert_eq!(look(&[("game.exe", protected())]).notes.len(), 1);
        // It may be on the game and not on the program in front of it.
        assert_eq!(look(&[("Game.exe", x64()), (r"Game\Binaries\Win64\Game-Win64-Shipping.exe", protected())]).notes.len(), 1);
        assert_eq!(look(&[("launch.exe", x64()), ("Game.exe", protected()), (r"Game_Data\app.info", Vec::new())]).notes.len(), 1);
        let guarded = look(&[("launch.exe", x64()), ("start_protected_game.exe", x64()), (r"EasyAntiCheat\Settings.json", Vec::new())]);
        assert_eq!(guarded.notes.len(), 1);
        assert!(guarded.notes[0].contains("Easy Anti-Cheat"));
        assert_eq!(guarded.problem, None);
    }
}
