//! In place of a list of the installed fonts, which macOS isn't asked for.  The
//! interface has egui's built-in font there, or one from a file.

use std::path::PathBuf;

/// Why there is no list, for the user.
const WHY: &str = "Installed fonts can't be listed on macOS. Choose a font file instead.";

/// Where one weight of a family is stored.
#[derive(Debug, Clone, PartialEq, Eq)]
#[allow(dead_code, reason = "none is ever found")]
pub(crate) struct FaceFile {
    pub path: PathBuf,
    /// Position in a file that holds several fonts.
    pub index: u32,
}

/// Always an error.
pub(crate) fn families() -> Result<Vec<String>, String> {
    Err(WHY.into())
}

/// Always an error.
pub(crate) fn faces(family: &str, _weights: &[u16]) -> Result<Vec<FaceFile>, String> {
    Err(format!("The font “{family}” can't be looked for. {WHY}"))
}
