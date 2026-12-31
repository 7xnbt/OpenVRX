//! What programs and the libraries beside them look like on Windows.

use std::path::Path;

use openvrx_ipc::session::AppApi;

pub(super) use super::pe::headers;
use super::shown;

/// The library of each interface that programs bring along.
pub(super) const LIBRARIES: [(AppApi, &str); 2] = [(AppApi::OpenVr, "openvr_api.dll"), (AppApi::OpenXr, "openxr_loader.dll")];
/// Where they lie below the program's folder when no known engine is used.
pub(super) const PLAIN_PLACES: [&str; 7] = ["bin", r"bin\win64", r"bin\x64", "x64", "win64", "lib", "plugins"];

/// How a file is called that isn't one.
pub(super) const NO_PROGRAM: &str = "is not a Windows program";

/// Steam's games are started like all others.
pub(super) fn unsuitable_for_steam(program: &Path) -> Option<String> {
    unsuitable(program)
}

/// Why `program` is nothing that OpenVRX can start, judging by its name.
pub(crate) fn unsuitable(program: &Path) -> Option<String> {
    let is_program = program.extension().is_some_and(|extension| extension.eq_ignore_ascii_case("exe"));
    if !is_program {
        // Scripts would run in a command prompt, which makes something else
        // of their arguments, and nobody knows what they start in the end.
        return Some(format!("It is started by {}, and OpenVRX can only start programs (.exe).", shown(program)));
    }
    (!program.is_file()).then(|| format!("Its program {} is missing.", shown(program)))
}
