//! Which program this is, on Linux.

use std::path::PathBuf;

/// The program's file.  A Windows program runs inside Wine or Proton, whose
/// file says nothing about it.
pub(super) fn executable() -> PathBuf {
    let file = std::env::current_exe().unwrap_or_default();
    let is_wine = file.file_name().is_some_and(|name| name.to_string_lossy().starts_with("wine"));
    is_wine.then(|| windows_program(&std::fs::read("/proc/self/cmdline").ok()?)).flatten().unwrap_or(file)
}

/// The Windows program in the command line of a process of Wine, which is a
/// path as Windows writes it.  Wine shows the whole PC as the drive `Z:`.
fn windows_program(command_line: &[u8]) -> Option<PathBuf> {
    let arguments = command_line.split(|byte| *byte == 0).map(String::from_utf8_lossy);
    let program = arguments.into_iter().find(|argument| argument.to_lowercase().ends_with(".exe"))?.replace('\\', "/");
    Some(program.strip_prefix("Z:").or(program.strip_prefix("z:")).unwrap_or(&program).into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_windows_program_is_found_behind_wine() {
        let find = |line: &str| windows_program(line.as_bytes()).map(|path| path.to_string_lossy().into_owned());
        assert_eq!(find("Z:\\home\\me\\Games\\Cube World\\Cube.exe\0-vr\0").as_deref(), Some("/home/me/Games/Cube World/Cube.exe"));
        assert_eq!(find("/opt/wine64-preloader\0C:\\Games\\CUBE.EXE\0").as_deref(), Some("C:/Games/CUBE.EXE"));
        assert_eq!(find("wine64\0explorer\0"), None);
        assert_eq!(executable(), std::env::current_exe().unwrap());
    }
}
