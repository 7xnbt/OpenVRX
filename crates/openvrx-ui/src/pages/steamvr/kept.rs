//! The play areas from before an import, so that there is a way back to them
//! also after a restart: one for each tracking space.

use std::path::{Path, PathBuf};

use openvrx_room_setup::{may_be_same_space, RoomSetup};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Kept {
    /// The tracking space of both.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    space: Option<String>,
    /// The one that was imported.
    imported: RoomSetup,
    /// The one it replaced.
    before: RoomSetup,
}

/// The file.
#[derive(Serialize, Deserialize)]
struct All {
    /// The last import is the last one.
    spaces: Vec<Kept>,
}

fn file(folder: &Path) -> PathBuf {
    folder.join("room-before-import.toml")
}

/// What is kept, if anything is.
pub fn load(folder: &Path) -> Vec<Kept> {
    let file = file(folder);
    let warn = |error: String| tracing::warn!(file = %file.display(), error, "the play area from before the import can't be read");
    let text = match std::fs::read_to_string(&file) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Vec::new(),
        Err(error) => {
            warn(error.to_string());
            return Vec::new();
        }
    };
    // The first files had only one.
    let read = toml::from_str::<All>(&text).map(|all| all.spaces).or_else(|error| toml::from_str(&text).map(|one| vec![one]).map_err(|_| error));
    let mut all = read.unwrap_or_else(|error| {
        warn(error.to_string());
        Vec::new()
    });
    all.retain(|kept| kept.before.check().map_err(warn).is_ok());
    all
}

/// `current` is about to be replaced by `imported`: keep it.  When it was
/// imported itself, the one from before that import stays, also when the user
/// has reset the seated position since.
pub fn keep(folder: &Path, space: Option<&str>, current: &RoomSetup, imported: &RoomSetup) -> Result<(), String> {
    if !current.has_play_area() {
        return Ok(());
    }
    let mut all = load(folder);
    // The space may have been unknown at the import before.
    let earlier = all.iter().position(|kept| may_be_same_space(kept.space.as_deref(), space) && kept.imported.is_same_area(current));
    let before = earlier.map_or_else(|| current.clone(), |at| all.remove(at).before);
    all.retain(|kept| kept.space.as_deref() != space);
    all.push(Kept { space: space.map(str::to_owned), imported: imported.clone(), before });
    let failed = |e: &dyn std::fmt::Display| format!("Nothing was imported, because your old play area can't be kept: {e}");
    let text = toml::to_string_pretty(&All { spaces: all }).map_err(|e| failed(&e))?;
    std::fs::create_dir_all(folder).and_then(|()| std::fs::write(file(folder), text)).map_err(|e| failed(&e))
}

/// The old play area of the tracking space the headset is in, while another
/// one is in use.
pub fn way_back<'a>(all: &'a [Kept], space: Option<&str>, current: &RoomSetup) -> Option<&'a RoomSetup> {
    let same = all.iter().find(|kept| kept.space.as_deref() == space);
    let kept = same.or_else(|| all.iter().rfind(|kept| may_be_same_space(kept.space.as_deref(), space)))?;
    (!kept.before.is_same_area(current)).then_some(&kept.before)
}

#[cfg(test)]
mod tests {
    use openvrx_room_setup::SeatedOrigin;

    use super::*;

    fn floor(height: f32) -> RoomSetup {
        RoomSetup { floor_height: Some(height), ..RoomSetup::default() }
    }

    #[test]
    fn the_play_area_of_the_user_survives_several_imports() {
        let folder = std::env::temp_dir().join(format!("openvrx-kept-{}", std::process::id()));
        let here = Some("lighthouse:7");
        let back = |space, current: &RoomSetup| way_back(&load(&folder), space, current).cloned();
        assert_eq!(load(&folder), []);
        keep(&folder, here, &RoomSetup::default(), &floor(1.0)).unwrap();
        assert_eq!(load(&folder), [], "there was none to keep");

        keep(&folder, here, &floor(0.1), &floor(1.0)).unwrap();
        keep(&folder, here, &floor(1.0), &floor(2.0)).unwrap();
        assert_eq!(back(here, &floor(2.0)), Some(floor(0.1)), "not the first import");
        assert_eq!(back(here, &floor(0.1)), None, "it is back");
        assert_eq!(back(Some("lighthouse:8"), &floor(2.0)), None, "other base stations");

        // One that the user made after it is worth keeping too.
        keep(&folder, here, &floor(0.3), &floor(2.0)).unwrap();
        assert_eq!(back(here, &floor(2.0)), Some(floor(0.3)));
        std::fs::write(file(&folder), "broken").unwrap();
        assert_eq!(load(&folder), []);
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn resetting_the_seated_position_does_not_make_an_imported_play_area_the_users_own() {
        let folder = std::env::temp_dir().join(format!("openvrx-kept-seat-{}", std::process::id()));
        // The space becomes known only after the first import.
        keep(&folder, None, &floor(0.1), &floor(1.0)).unwrap();
        let seated_origin = Some(SeatedOrigin { position: glam::Vec3::Y, yaw: 0.5 });
        let reset = RoomSetup { seated_origin, ..floor(1.0) };
        keep(&folder, Some("lighthouse:7"), &reset, &floor(1.0)).unwrap();
        assert_eq!(way_back(&load(&folder), Some("lighthouse:7"), &reset), Some(&floor(0.1)));
        assert_eq!(load(&folder).len(), 1);
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn each_tracking_space_keeps_its_own_old_play_area() {
        let folder = std::env::temp_dir().join(format!("openvrx-kept-spaces-{}", std::process::id()));
        // The first version of the file had one for all.
        let one = Kept { space: Some("lighthouse:7".into()), imported: floor(1.0), before: floor(0.1) };
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(file(&folder), toml::to_string_pretty(&one).unwrap()).unwrap();
        keep(&folder, Some("lighthouse:8"), &floor(0.2), &floor(2.0)).unwrap();
        keep(&folder, Some("oculus"), &floor(0.3), &floor(3.0)).unwrap();
        for (space, old) in [("lighthouse:7", 0.1), ("lighthouse:8", 0.2), ("oculus", 0.3)] {
            assert_eq!(way_back(&load(&folder), Some(space), &floor(9.0)), Some(&floor(old)), "{space}");
        }
        assert_eq!(way_back(&load(&folder), Some("lighthouse:9"), &floor(9.0)), None);
        std::fs::remove_dir_all(folder).unwrap();
    }
}
