//! The pictures of apps in Steam's library cache.
//!
//! An app's folder there has files like `library_header.jpg`, some of them in
//! a folder named after a checksum, and not always all of them.

use std::path::{Path, PathBuf};
use std::time::SystemTime;

use serde::{Deserialize, Serialize};

use crate::keyvalues::Node;

/// Names of the pictures, best first.  Lists show pictures that are wider
/// than high, so the upright ones only come after those.
const NAMES: [&str; 6] = ["library_header.jpg", "header.jpg", "library_600x900.jpg", "library_capsule.jpg", "library_hero.jpg", "logo.png"];

/// Where Steam's information about an app names the file of some of them.
const NAMED: [(&str, &[&str]); 3] = [
    ("library_header.jpg", &["common", "library_assets_full", "library_header", "image", "english"]),
    ("header.jpg", &["common", "header_image", "english"]),
    ("library_600x900.jpg", &["common", "library_assets_full", "library_capsule", "image", "english"]),
];

/// The large pictures of an app, for a page of its own: the wide one Steam
/// shows at the top of its page, and the logo that is laid over it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Artwork {
    /// `library_hero.jpg`: wide (about 3:1), with room for the logo.
    pub hero: Option<PathBuf>,
    /// `library_600x900.jpg`: upright, like a cover.
    pub poster: Option<PathBuf>,
    /// `logo.png`: the name drawn as a picture, with a clear background.
    pub logo: Option<PathBuf>,
}

/// The large pictures there are of an app.
pub(crate) fn artwork(steam: &Path, id: u32) -> Artwork {
    let folder = steam.join("appcache").join("librarycache").join(id.to_string());
    let mut inner: Vec<(SystemTime, PathBuf)> = std::fs::read_dir(&folder)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
        .map(|entry| (entry.metadata().and_then(|data| data.modified()).unwrap_or(SystemTime::UNIX_EPOCH), entry.path()))
        .collect();
    inner.sort_by(|a, b| b.cmp(a));
    let old = steam.join("appcache").join("librarycache");
    let find = |name: &str| {
        Some(folder.join(name))
            .into_iter()
            .chain(inner.iter().map(|(_, inner)| inner.join(name)))
            .chain(Some(old.join(format!("{id}_{name}"))))
            .find(|path| path.is_file())
    };
    Artwork { hero: find("library_hero.jpg"), poster: find("library_600x900.jpg"), logo: find("logo.png") }
}

/// The best picture there is of an app.
pub(crate) fn find(steam: &Path, id: u32, info: Option<&Node>) -> Option<PathBuf> {
    let cache = steam.join("appcache").join("librarycache");
    let folder = cache.join(id.to_string());
    // The folders with checksums, the newest first: after a change of the
    // picture the old one may still lie around.
    let mut inner: Vec<(SystemTime, PathBuf)> = std::fs::read_dir(&folder)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
        .map(|entry| (entry.metadata().and_then(|data| data.modified()).unwrap_or(SystemTime::UNIX_EPOCH), entry.path()))
        .collect();
    inner.sort_by(|a, b| b.cmp(a));

    NAMES.iter().find_map(|name| {
        let named = NAMED.iter().find(|(named, _)| named == name).and_then(|(_, path)| info?.at(path)?.as_text());
        let named = named.map(|file| folder.join(file.replace('/', std::path::MAIN_SEPARATOR_STR)));
        // Versions of Steam before 2024 had no folders at all.
        let old = cache.join(format!("{id}_{name}"));
        named
            .into_iter()
            .chain(Some(folder.join(name)))
            .chain(inner.iter().map(|(_, folder)| folder.join(name)))
            .chain(Some(old))
            .find(|path| path.is_file())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keyvalues::parse_text;
    use crate::testing::TempFolder;

    #[test]
    fn wide_pictures_are_preferred_wherever_they_are() {
        let steam = TempFolder::new("pictures");
        let cache = r"appcache\librarycache";
        let found = |id| find(steam.path(), id, None).map(|path| path.strip_prefix(steam.at(cache)).unwrap().to_string_lossy().replace('/', "\\"));
        assert_eq!(found(1), None);
        steam.write(&format!(r"{cache}\1\0123abcd.jpg"), b"an icon");
        assert_eq!(found(1), None);
        steam.write(&format!(r"{cache}\1\library_600x900.jpg"), b"upright");
        assert_eq!(found(1).as_deref(), Some(r"1\library_600x900.jpg"));
        steam.write(&format!(r"{cache}\1\aa\library_header.jpg"), b"wide");
        assert_eq!(found(1).as_deref(), Some(r"1\aa\library_header.jpg"));
        steam.write(&format!(r"{cache}\2_header.jpg"), b"of an old version");
        steam.write(&format!(r"{cache}\1\bb\library_hero.jpg"), b"hero");
        steam.write(&format!(r"{cache}\1\logo.png"), b"logo");
        let art = artwork(steam.path(), 1);
        assert!(art.hero.as_deref().is_some_and(|p| p.ends_with("bb/library_hero.jpg")));
        assert!(art.poster.as_deref().is_some_and(|p| p.ends_with("library_600x900.jpg")));
        assert!(art.logo.as_deref().is_some_and(|p| p.ends_with("logo.png")));
        assert_eq!(artwork(steam.path(), 3), Artwork::default());
        assert_eq!(found(2).as_deref(), Some("2_header.jpg"));
    }

    #[test]
    fn the_file_steam_names_comes_before_others_of_that_name() {
        let steam = TempFolder::new("pictures-named");
        let info = parse_text(r#"common { header_image { english "bb/header.jpg" } }"#).unwrap();
        let old = steam.write(r"appcache\librarycache\7\header.jpg", b"old");
        assert_eq!(find(steam.path(), 7, Some(&info)), Some(old));
        let named = steam.write(r"appcache\librarycache\7\bb\header.jpg", b"new");
        assert_eq!(find(steam.path(), 7, Some(&info)), Some(named));
    }
}
