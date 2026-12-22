//! Where models and icons come from on this PC.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::{ArtPack, SteamVrInstall};

/// File name of a pack of device art.
pub const PACK_NAME: &str = "device-art.ovxpack";

/// The pack in this program or beside it, together with the drivers on this
/// PC that it doesn't have; or else the SteamVR that is installed.  `data` is OpenVRX's folder, `steam` Steam's, when the caller
/// knows it.
pub fn installed_art(data: &Path, steam: Option<&Path>) -> SteamVrInstall {
    art_of_program(std::env::current_exe().ok().as_deref(), data, steam)
}

/// The same for a library in somebody else's process: `program` is OpenVRX's
/// file, when it is known.
pub fn art_of_program(program: Option<&Path>, data: &Path, steam: Option<&Path>) -> SteamVrInstall {
    let live = || SteamVrInstall::discover(steam).with_driver_folders(&own_driver_folders(data));
    if let Some(program) = program {
        match ArtPack::open_attached(program) {
            Ok(Some(pack)) => {
                tracing::info!("device art is part of the program");
                return SteamVrInstall::from_pack(Arc::new(pack)).with_live(live());
            }
            Ok(None) => {}
            Err(error) => tracing::warn!("the device art in the program can't be read: {error}"),
        }
    }
    for path in pack_paths(program, data) {
        match ArtPack::open(&path) {
            Ok(pack) => {
                tracing::info!(pack = %path.display(), "device art comes from a pack");
                return SteamVrInstall::from_pack(Arc::new(pack)).with_live(live());
            }
            // Most of the time there just is no such file.
            Err(error) if path.exists() => tracing::warn!(pack = %path.display(), "the pack of device art can't be read: {error}"),
            Err(_) => {}
        }
    }
    live()
}

/// OpenVRX's own folders of drivers in its folder `data`: `drivers`, and the
/// `drivers` of its runtime folder, where installers put their driver while
/// OpenVRX acts as SteamVR (`openvrx_core::logging::driver_dir` and
/// `client_driver_dir`; this crate doesn't depend on core).
pub fn own_driver_folders(data: &Path) -> [PathBuf; 2] {
    [data.join("drivers"), data.join("client").join("drivers")]
}

/// Where a pack may be, best first: next to the program, then in OpenVRX's
/// folder.
fn pack_paths(program: Option<&Path>, data: &Path) -> Vec<PathBuf> {
    let beside = program.and_then(|path| path.parent().map(Path::to_path_buf));
    beside.into_iter().chain([data.to_owned()]).map(|folder| folder.join(PACK_NAME)).collect()
}
