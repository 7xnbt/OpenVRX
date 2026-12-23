//! SteamVR's backgrounds: the pictures all around the user that SteamVR
//! shows while no application draws a world, in `resources/backgrounds` of
//! the user's SteamVR.
//!
//! As with icons and models, nothing is copied: the files are read where
//! SteamVR keeps them.  Without SteamVR there are none, and plain colours
//! are all around instead.

use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

/// How long where SteamVR is stays known: pictures are asked for at every
/// frame, and SteamVR may be installed or moved while OpenVRX runs.
const KNOWN_FOR: Duration = Duration::from_secs(10);

/// The background SteamVR shows when its `background` setting is empty,
/// which it is unless the user chose another.
pub const DEFAULT_BACKGROUND: &str = "aurorasky.png";

/// One of SteamVR's backgrounds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Background {
    /// Its file name, such as `aurorasky.png`: what the settings keep.
    pub name: String,
    /// A name to show, such as "Aurora sky".
    pub title: String,
    /// The picture, twice as wide as high.
    pub picture: PathBuf,
    /// SteamVR's small picture of it, if there is one.
    pub thumbnail: Option<PathBuf>,
}

/// The SteamVR folder, as programs find it: through `openvrpaths.vrpath`
/// (whose first runtime may be OpenVRX's own while it acts as SteamVR, which
/// isn't SteamVR), then where Steam puts it.
pub fn steamvr_folder() -> Option<PathBuf> {
    static KNOWN: Mutex<Option<(Instant, Option<PathBuf>)>> = Mutex::new(None);
    let mut known = KNOWN.lock().unwrap_or_else(PoisonError::into_inner);
    match &*known {
        Some((when, folder)) if when.elapsed() < KNOWN_FOR => folder.clone(),
        _ => {
            let folder = crate::steamvr::steamvr_runtime_folder(None);
            *known = Some((Instant::now(), folder.clone()));
            folder
        }
    }
}

/// The folder with SteamVR's backgrounds.
pub fn folder() -> Option<PathBuf> {
    steamvr_folder().map(|steamvr| steamvr.join("resources").join("backgrounds")).filter(|folder| folder.is_dir())
}

/// Every background of this SteamVR, SteamVR's default first, then by name.
pub fn steamvr_backgrounds() -> Vec<Background> {
    folder().map(|folder| backgrounds_in(&folder)).unwrap_or_default()
}

/// The picture of the background `name`, or SteamVR's default one when it
/// has none of that name (any more).  No name is no background.
pub fn steamvr_background(name: &str) -> Option<PathBuf> {
    background_in(&folder()?, name)
}

fn background_in(folder: &Path, name: &str) -> Option<PathBuf> {
    let name = Path::new(name.trim()).file_name()?;
    [folder.join(name), folder.join(DEFAULT_BACKGROUND)].into_iter().find(|picture| picture.is_file())
}

/// Which of `found` is shown for the setting `name`, as
/// [`steamvr_background`] decides it.
pub fn shown(found: &[Background], name: &str) -> Option<usize> {
    let is = |wanted: &str| found.iter().position(|b| b.name.eq_ignore_ascii_case(wanted));
    is(name.trim()).or_else(|| is(DEFAULT_BACKGROUND)).filter(|_| !name.trim().is_empty())
}

/// The backgrounds in a folder laid out like SteamVR's.  Small pictures
/// (`*_thumbnail`) and the gradients of the sky dome (`skybox_*`) aren't
/// backgrounds of their own.
pub fn backgrounds_in(folder: &Path) -> Vec<Background> {
    let Ok(entries) = std::fs::read_dir(folder) else { return Vec::new() };
    let mut found: Vec<Background> = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.is_file())
        .filter_map(|path| {
            let extension = path.extension()?.to_str()?.to_ascii_lowercase();
            if !matches!(extension.as_str(), "png" | "jpg" | "jpeg") {
                return None;
            }
            let stem = path.file_stem()?.to_str()?.to_owned();
            let lower = stem.to_ascii_lowercase();
            if lower.ends_with("_thumbnail") || lower.starts_with("skybox_") {
                return None;
            }
            let thumbnail = folder.join(format!("{stem}_thumbnail.{extension}"));
            Some(Background {
                name: path.file_name()?.to_str()?.to_owned(),
                title: title_of(&stem),
                thumbnail: thumbnail.is_file().then_some(thumbnail),
                picture: path,
            })
        })
        .collect();
    found.sort_by_key(|background| (!background.name.eq_ignore_ascii_case(DEFAULT_BACKGROUND), background.name.to_ascii_lowercase()));
    found
}

/// "night_mountains" → "Night mountains"; SteamVR's own run-together names
/// get their words back.
fn title_of(stem: &str) -> String {
    let known = match stem.to_ascii_lowercase().as_str() {
        "aurorasky" => Some("Aurora sky"),
        "transition_background" => Some("Transition"),
        _ => None,
    };
    if let Some(known) = known {
        return known.to_owned();
    }
    let words = stem.replace(['_', '-'], " ");
    let mut letters = words.trim().chars();
    match letters.next() {
        Some(first) => first.to_uppercase().chain(letters).collect(),
        None => stem.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_backgrounds_are_the_big_pictures_with_the_default_first() {
        let folder = std::env::temp_dir().join(format!("openvrx-backgrounds-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).unwrap();
        for name in [
            "night_mountains.png",
            "night_mountains_thumbnail.png",
            "aurorasky.png",
            "aurorasky_thumbnail.png",
            "skybox_dome.png",
            "readme.txt",
            "beach.JPG",
        ] {
            std::fs::write(folder.join(name), b"").unwrap();
        }
        let found = backgrounds_in(&folder);
        let names: Vec<_> = found.iter().map(|b| (b.name.as_str(), b.title.as_str(), b.thumbnail.is_some())).collect();
        assert_eq!(
            names,
            [("aurorasky.png", "Aurora sky", true), ("beach.JPG", "Beach", false), ("night_mountains.png", "Night mountains", true)]
        );
        // What is shown is what the choice says, also for a name that is
        // gone.
        for (name, shown_name) in [("beach.JPG", Some("beach.JPG")), ("gone.png", Some("aurorasky.png")), ("", None)] {
            assert_eq!(background_in(&folder, name), shown_name.map(|name| folder.join(name)), "{name:?}");
            assert_eq!(shown(&found, name).map(|i| found[i].name.as_str()), shown_name, "{name:?}");
        }
        std::fs::remove_dir_all(&folder).unwrap();
    }
}
