//! What programs and the libraries beside them look like on Linux: those made
//! for it, and those that Steam runs through Proton.

use std::fs::File;
use std::io::{self, Read};
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use openvrx_ipc::session::AppApi;

use super::pe::{self, Headers, Machine};
use super::shown;

/// The library of each interface that programs bring along.
pub(super) const LIBRARIES: [(AppApi, &str); 5] = [
    (AppApi::OpenVr, "openvr_api.dll"),
    (AppApi::OpenVr, "libopenvr_api.so"),
    (AppApi::OpenXr, "openxr_loader.dll"),
    (AppApi::OpenXr, "libopenxr_loader.so"),
    (AppApi::OpenXr, "libopenxr_loader.so.1"),
];
/// Where they lie below the program's folder when no known engine is used.
pub(super) const PLAIN_PLACES: [&str; 11] =
    ["bin", "bin/linux64", "linux64", "lib64", "bin/linux", "bin/win64", "bin/x64", "x64", "win64", "lib", "plugins"];

/// How a file is called that isn't one.
pub(super) const NO_PROGRAM: &str = "is no program";

/// The machines in the header of a program for Linux.
const ELF_X86: u16 = 3;
const ELF_X86_64: u16 = 62;

/// Read the headers of a program or library; `None` when it is neither.
pub(super) fn headers(path: &Path) -> io::Result<Option<Headers>> {
    let mut front = Vec::new();
    File::open(path)?.take(20).read_to_end(&mut front)?;
    let machine = match front.as_slice() {
        // Nobody knows what a script starts in the end.
        [b'#', b'!', ..] => Machine::X64,
        // Only little-endian ones run here.
        [0x7F, b'E', b'L', b'F', _, 1, .., low, high] if front.len() == 20 => match u16::from_le_bytes([*low, *high]) {
            ELF_X86_64 => Machine::X64,
            ELF_X86 => Machine::X86,
            _ => Machine::Other,
        },
        [0x7F, b'E', b'L', b'F', ..] => Machine::Other,
        _ => return pe::headers(path),
    };
    Ok(Some(Headers { machine, steam_protection: false }))
}

/// Why Steam can't start `program`.  Never asked on macOS, where Steam has no
/// VR games.
pub(super) fn unsuitable_for_steam(program: &Path) -> Option<String> {
    (!program.is_file()).then(|| format!("Its program {} is missing.", shown(program)))
}

/// Why `program` is nothing that OpenVRX can start itself, judging by its
/// name and whether it may be run.
pub(crate) fn unsuitable(program: &Path) -> Option<String> {
    if cfg!(target_os = "macos") {
        return Some(crate::linux::NO_PROGRAMS.into());
    }
    if let Some(problem) = unsuitable_for_steam(program) {
        return Some(problem);
    }
    if program.extension().is_some_and(|extension| extension.eq_ignore_ascii_case("exe")) {
        return Some(format!("{} is an .exe program. On Linux Steam can start those, but OpenVRX can't.", shown(program)));
    }
    let may_run = program.metadata().is_ok_and(|about| about.permissions().mode() & 0o111 != 0);
    (!may_run).then(|| format!("{} may not be run. Allow that in the properties of the file.", shown(program)))
}

#[cfg(test)]
mod tests {
    use super::super::samples::{elf, x64};
    use super::super::{inspect, inspect_for_steam};
    use super::*;
    use crate::testing::TempFolder;
    use openvrx_ipc::session::AppApi::{OpenVr, OpenXr};

    #[test]
    fn programs_for_linux_are_told_apart() {
        let folder = TempFolder::new("inspect-linux");
        let look = |name: &str, content: &[u8]| inspect(&folder.write(name, content), None);
        assert_eq!(look("game", &elf(ELF_X86_64)).problem, None);
        assert_eq!(look("start.sh", b"#!/bin/sh").problem, None);
        assert!(look("old", &elf(ELF_X86)).problem.unwrap().contains("32-bit"));
        assert!(look("arm", &elf(183)).problem.unwrap().contains("processor"));
        assert!(look("text", b"hello").problem.unwrap().contains("is no program"));
        assert!(look("half", b"\x7FELF\x02\x01").problem.is_some());
        let locked = folder.write("locked", elf(ELF_X86_64));
        std::fs::set_permissions(&locked, PermissionsExt::from_mode(0o644)).unwrap();
        assert!(inspect(&locked, None).problem.unwrap().contains("may not be run"));
        assert_eq!(headers(&std::env::current_exe().unwrap()).unwrap().unwrap().machine, Machine::X64);
    }

    #[test]
    fn an_exe_program_is_only_for_steam() {
        let folder = TempFolder::new("inspect-exe");
        let game = folder.write("game.exe", x64());
        folder.write("openvr_api.dll", x64());
        assert!(inspect(&game, None).problem.unwrap().contains("Steam can start those"));
        let findings = inspect_for_steam(&game, Some(folder.path()));
        assert_eq!((findings.problem, findings.apis), (None, vec![OpenVr]));
    }

    #[test]
    fn libraries_for_linux_are_found_where_engines_put_them() {
        let folder = TempFolder::new("inspect-linux-libraries");
        let unity = folder.write("Unity/Game.x86_64", elf(ELF_X86_64));
        folder.write("Unity/Game_Data/Plugins/libopenvr_api.so", elf(ELF_X86_64));
        folder.write("Unity/Game_Data/Plugins/x86_64/openvr_api.dll", x64());
        assert_eq!(inspect(&unity, None).apis, [OpenVr]);
        let unreal = folder.write("Unreal/Game/Binaries/Linux/Game-Linux-Shipping", elf(ELF_X86_64));
        folder.write("Unreal/Engine/Binaries/ThirdParty/OpenXR/linux/x86_64-unknown-linux-gnu/libopenxr_loader.so", elf(ELF_X86_64));
        folder.write("Unreal/Engine/Binaries/ThirdParty/OpenVR/OpenVRv1_5_17/linux64/libopenvr_api.so", elf(ELF_X86_64));
        assert_eq!(inspect(&unreal, None).apis, [OpenVr, OpenXr]);
        let plain = folder.write("Plain/tool", elf(ELF_X86_64));
        folder.write("Plain/bin/linux64/libopenvr_api.so", elf(ELF_X86_64));
        assert_eq!(inspect(&plain, None).apis, [OpenVr]);
    }
}
