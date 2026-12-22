//! Where the models and icons of devices come from.

use std::path::Path;
use std::sync::Arc;

use openvrx_assets::{ArtPack, SteamVrInstall};

use crate::platform;

/// The device art on this PC.
///
/// A pack in `attached`, a file that has one at its end, comes first: it
/// belongs to the program.  Then the usual places are searched: a pack beside
/// the program or in OpenVRX's folder, and the SteamVR that is installed, found
/// the way OpenVR itself finds it.  None of SteamVR's art is in the source
/// tree; a pack is built from the user's own SteamVR (`openvrx ctl pack`).
pub fn device_art(attached: Option<&Path>) -> SteamVrInstall {
    let install = attached
        .and_then(from_pack_in)
        .unwrap_or_else(|| openvrx_assets::source::installed_art(&openvrx_core::logging::runtime_dir(), platform::steam_dir().as_deref()));
    tracing::info!(runtime = ?install.runtime, drivers = install.drivers.len(), sources = ?install.sources, "device art");
    install
}

/// The pack at the end of `file`.  Without one the log says why.
fn from_pack_in(file: &Path) -> Option<SteamVrInstall> {
    match ArtPack::open_attached(file) {
        Ok(Some(pack)) => Some(SteamVrInstall::from_pack(Arc::new(pack))),
        Ok(None) => {
            tracing::info!(file = %file.display(), "there is no pack of device art in this file");
            None
        }
        Err(error) => {
            tracing::warn!(file = %file.display(), "the pack of device art in this file can't be read: {error}");
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_without_a_pack_leaves_the_search_to_the_usual_places() {
        let folder = std::env::temp_dir().join(format!("openvrx-ui-art-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let file = folder.join("program.exe");
        std::fs::write(&file, b"a program without pictures").unwrap();
        assert!(from_pack_in(&file).is_none());
        assert!(from_pack_in(&folder.join("missing.exe")).is_none());
        std::fs::remove_dir_all(&folder).unwrap();
    }
}
