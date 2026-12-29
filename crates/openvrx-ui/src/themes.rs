//! Themes: whole looks with a name.
//!
//! A theme holds the colors, corners, density and font of every window, the
//! icons of buttons and pages, the status window's skin, what else has its
//! background, and the surroundings in the VR View.  It doesn't hold what
//! suits a person or a room rather than a look: text and interface size, what
//! the status window shows, where notifications appear and when the interface
//! turns dark.
//!
//! Theme files are TOML with `openvrx_theme = 1` in them.  The style files of
//! earlier versions (`openvrx_skin = 1`) are read as themes that change only
//! the status window.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use openvrx_brand::look::{FontChoice, Look};
use openvrx_brand::own_icon::is_local;
use serde::Serialize;
use toml::{Table, Value};

use crate::lenient;
use crate::prefs::{write_atomic, EnvironmentPrefs, Follow, Prefs, Surfaces};
use crate::skin::{self, IconSkin, Skin};

mod built_in;

pub use built_in::built_in;

/// The version of the file format.
const VERSION: i64 = 1;
/// Themes are a few kilobytes of text.  Anything much larger isn't one.
const MAX_FILE: u64 = 256 * 1024;
/// The most themes that are read from the library.
const MAX_THEMES: usize = 500;
/// Longest name in characters.
pub const MAX_NAME: usize = 48;

/// A look with a name.  What it doesn't hold stays as it is when the theme is
/// used.
#[derive(Debug, Clone, PartialEq)]
pub struct Theme {
    pub name: String,
    pub look: Option<Look>,
    pub skin: Option<Skin>,
    pub surfaces: Option<Surfaces>,
    pub environment: Option<EnvironmentPrefs>,
}

/// What is written to a file.  The plain values come first: TOML wants them
/// before the tables.
#[derive(Serialize)]
struct File<'a> {
    openvrx_theme: i64,
    name: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    look: Option<&'a Look>,
    #[serde(skip_serializing_if = "Option::is_none")]
    skin: Option<&'a Skin>,
    #[serde(skip_serializing_if = "Option::is_none")]
    surfaces: Option<&'a Surfaces>,
    #[serde(skip_serializing_if = "Option::is_none")]
    environment: Option<&'a EnvironmentPrefs>,
}

impl Theme {
    /// The look these preferences have now.
    pub fn of(prefs: &Prefs, name: &str) -> Theme {
        Theme {
            name: clean_name(name),
            look: Some(prefs.look.clone()),
            // Single devices are nobody else's, and their serial numbers
            // nobody else's business.
            skin: Some(Skin { icons: IconSkin { devices: Default::default(), ..prefs.skin.icons.clone() }, ..prefs.skin.clone() }),
            surfaces: Some(prefs.surfaces.clone()),
            environment: Some(prefs.environment.clone()),
        }
    }

    /// Give the interface this look.  Returns whether that turned off the
    /// automatic change between light and dark, which would undo it.
    pub fn apply(&self, prefs: &mut Prefs) -> bool {
        let mut turned_off = false;
        if let Some(look) = &self.look {
            if prefs.auto_mode.follow != Follow::Off && look.mode != prefs.look.mode {
                prefs.auto_mode.follow = Follow::Off;
                turned_off = true;
            }
            // Without a skin of its own the stock one follows.
            prefs.set_look(dressed(look, prefs));
        }
        if let Some(skin) = &self.skin {
            prefs.skin = worn(skin, prefs);
        }
        if let Some(surfaces) = &self.surfaces {
            prefs.surfaces = surfaces.clone();
        }
        if let Some(environment) = &self.environment {
            prefs.environment = prefs.environment.with_look_of(environment);
        }
        turned_off
    }

    /// Whether the interface has this look.
    pub fn is_used(&self, prefs: &Prefs) -> bool {
        self.look.as_ref().is_none_or(|look| dressed(look, prefs) == prefs.look)
            && self.skin.as_ref().is_none_or(|skin| worn(skin, prefs) == prefs.skin)
            && self.surfaces.as_ref().is_none_or(|surfaces| *surfaces == prefs.surfaces)
            && self.environment.as_ref().is_none_or(|environment| prefs.environment.with_look_of(environment) == prefs.environment)
    }

    /// The files it needs besides itself, which aren't saved with it.
    pub fn files(&self) -> Vec<&Path> {
        let picture = self.skin.as_ref().filter(|s| s.background.kind == skin::FillKind::Image).and_then(|s| s.background.image.as_deref());
        let panorama = self.environment.as_ref().and_then(|e| e.panorama.as_deref());
        let font = self.look.as_ref().and_then(|look| match &look.font {
            FontChoice::File(path) => Some(path.as_path()),
            _ => None,
        });
        let icons = self.skin.iter().flat_map(|skin| skin.icons.kinds.values()).filter_map(|icon| icon.picture.as_deref());
        let buttons = self.look.iter().flat_map(|look| look.icons.pictures());
        [picture, panorama, font].into_iter().flatten().chain(icons).chain(buttons).collect()
    }

    /// The text of its file.
    fn text(&self) -> Result<String, String> {
        let file = File {
            openvrx_theme: VERSION,
            name: &self.name,
            look: self.look.as_ref(),
            skin: self.skin.as_ref(),
            surfaces: self.surfaces.as_ref(),
            environment: self.environment.as_ref(),
        };
        toml::to_string_pretty(&file).map_err(|e| e.to_string())
    }

    /// Write it to a file.
    pub fn save(&self, path: &Path) -> Result<(), String> {
        write_atomic(path, &self.text()?).map_err(|e| format!("could not write {}: {e}", path.display()))
    }

    /// Read a theme file.  Also returns what in it couldn't be used.
    pub fn load(path: &Path) -> Result<(Theme, Vec<String>), String> {
        let mut bytes = Vec::new();
        std::fs::File::open(path)
            .and_then(|file| file.take(MAX_FILE + 1).read_to_end(&mut bytes))
            .map_err(|e| format!("could not read {}: {e}", path.display()))?;
        if bytes.len() as u64 > MAX_FILE {
            return Err(format!("{} is not an OpenVRX theme: it is too large", path.display()));
        }
        Theme::parse(&String::from_utf8_lossy(&bytes)).map_err(|why| format!("{} {why}", path.display()))
    }

    fn parse(text: &str) -> Result<(Theme, Vec<String>), String> {
        let mut problems = Vec::new();
        let mut file = lenient::table(text, &mut problems);
        match file.get("openvrx_theme").or_else(|| file.get("openvrx_skin")).and_then(Value::as_integer) {
            Some(1..=VERSION) => {}
            Some(_) => return Err("was made with a newer version of OpenVRX".to_owned()),
            None => return Err("is not an OpenVRX theme".to_owned()),
        }
        let old_window = skin::saved_for_larger_window(&file);
        let name = clean_name(file.get("name").and_then(Value::as_str).unwrap_or_default());
        let mut theme = Theme {
            name,
            look: part(&mut file, "look", &mut problems),
            skin: part(&mut file, "skin", &mut problems),
            surfaces: part(&mut file, "surfaces", &mut problems),
            environment: part(&mut file, "environment", &mut problems),
        };
        if let Some(skin) = &mut theme.skin {
            if old_window {
                skin.resize_old_defaults();
            }
            skin.sanitize();
        }
        if let Some(environment) = &mut theme.environment {
            environment.sanitize();
        }
        if let Some(look) = &mut theme.look {
            look.elements.sanitize();
            look.icons.sanitize();
        }
        if (&theme.look, &theme.skin, &theme.surfaces, &theme.environment) == (&None, &None, &None, &None) {
            return Err("has no look in it".to_owned());
        }
        theme.drop_files_elsewhere(&mut problems);
        Ok((theme, problems))
    }

    /// Forget files that aren't on this PC.  Windows signs in to a share to
    /// open a file there, so a theme from a stranger could send the user's
    /// name and password hash to them.
    fn drop_files_elsewhere(&mut self, problems: &mut Vec<String>) {
        let mut check = |what: &str, path: &Path| {
            let local = is_local(path);
            if !local {
                problems.push(format!("{what}: {} isn't used, because it is not a file with its full path on this PC", path.display()));
            }
            local
        };
        if let Some(skin) = &mut self.skin {
            skin.background.image = skin.background.image.take().filter(|path| check("skin.background.image", path));
            skin.icons.devices.clear();
            for icon in skin.icons.kinds.values_mut() {
                icon.picture = icon.picture.take().filter(|path| check("skin.icons.kinds", path));
            }
        }
        if let Some(environment) = &mut self.environment {
            environment.panorama = environment.panorama.take().filter(|path| check("environment.panorama", path));
        }
        if let Some(look) = &mut self.look {
            if matches!(&look.font, FontChoice::File(path) if !check("look.font", path)) {
                look.font = FontChoice::Default;
            }
            look.icons.keep_pictures(|name, path| check(&format!("look.icons.{name}.picture"), path));
        }
    }
}

fn part<T: Serialize + serde::de::DeserializeOwned + Default>(file: &mut Table, key: &str, problems: &mut Vec<String>) -> Option<T> {
    match file.remove(key)? {
        Value::Table(table) => Some(lenient::fit(table, &format!("{key}."), problems)),
        other => {
            problems.push(format!("{key}: expected a group of settings, found a {}", other.type_str()));
            None
        }
    }
}

/// A theme's `look` as it is for this user: they keep their icons for buttons
/// and pages where the theme has none, as with devices.
fn dressed(look: &Look, prefs: &Prefs) -> Look {
    let icons = if look.icons.is_empty() { &prefs.look.icons } else { &look.icons }.clone();
    Look { icons, ..look.clone() }
}

/// A theme's `skin` as it is for this user: they keep what isn't part of a
/// theme, and the icons of their devices where the theme has none.
fn worn(skin: &Skin, prefs: &Prefs) -> Skin {
    let mine = &prefs.skin;
    let kinds = if skin.icons.kinds.is_empty() { &mine.icons.kinds } else { &skin.icons.kinds }.clone();
    let icons = IconSkin { kinds, devices: mine.icons.devices.clone(), ..skin.icons.clone() };
    Skin { always_on_top: mine.always_on_top, icons, ..skin.clone() }
}

/// A name as it is shown: one line, not too long and not empty.
pub fn clean_name(name: &str) -> String {
    let name: String = name.chars().filter(|c| !c.is_control()).collect();
    let name: String = name.trim().chars().take(MAX_NAME).collect();
    if name.is_empty() {
        "My theme".to_owned()
    } else {
        name.trim_end().to_owned()
    }
}

/// A file name for a theme, without folder: what Windows allows in one, and
/// readable.
pub fn file_name(name: &str) -> String {
    let mut stem = String::new();
    for c in name.to_lowercase().chars() {
        if c.is_alphanumeric() {
            stem.push(c);
        } else if !stem.ends_with('-') && !stem.is_empty() {
            stem.push('-');
        }
    }
    let stem = stem.trim_end_matches('-');
    // Names of devices can't be used for files, whatever their ending.
    let numbered = |prefix: &str| stem.strip_prefix(prefix).is_some_and(|n| n.chars().count() == 1);
    let device = ["con", "prn", "aux", "nul", "conin", "conout"].contains(&stem) || numbered("com") || numbered("lpt");
    match stem {
        "" => "theme.toml".to_owned(),
        stem if device => format!("{stem}-theme.toml"),
        stem => format!("{stem}.toml"),
    }
}

/// A theme in the library.
pub struct Saved {
    pub path: PathBuf,
    pub theme: Theme,
}

/// The user's themes: one file each in a folder of their own.
pub struct Library {
    dir: PathBuf,
    /// Sorted by name.
    pub themes: Vec<Saved>,
    /// Files that can't be used, or not completely.
    pub problems: Vec<String>,
    /// When the folder last changed, as far as it was read.
    seen: Option<SystemTime>,
}

impl Library {
    /// The folder of the user's themes.
    pub fn folder() -> PathBuf {
        openvrx_core::logging::runtime_dir().join("themes")
    }

    /// Read the themes in a folder.  It doesn't have to exist yet.
    pub fn open(dir: PathBuf) -> Library {
        let mut library = Library { dir, themes: Vec::new(), problems: Vec::new(), seen: None };
        library.read();
        library
    }

    fn read(&mut self) {
        (self.themes, self.problems) = (Vec::new(), Vec::new());
        self.seen = self.changed_at();
        let entries = match std::fs::read_dir(&self.dir) {
            Ok(entries) => entries,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return,
            Err(e) => {
                self.problems.push(format!("could not open {}: {e}", self.dir.display()));
                return;
            }
        };
        let files = entries.filter_map(|entry| match entry {
            Ok(entry) => Some(entry.path()),
            Err(e) => {
                tracing::warn!(dir = %self.dir.display(), error = %e, "couldn't list a theme");
                None
            }
        });
        for path in files.filter(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("toml"))).take(MAX_THEMES) {
            match Theme::load(&path) {
                Ok((theme, problems)) => {
                    self.problems.extend(problems.iter().map(|p| format!("{}: {p}", theme.name)));
                    self.themes.push(Saved { path, theme });
                }
                Err(why) => self.problems.push(why),
            }
        }
        self.themes.sort_by_key(|saved| (saved.theme.name.to_lowercase(), saved.path.clone()));
        for problem in &self.problems {
            tracing::warn!("{problem}");
        }
    }

    fn changed_at(&self) -> Option<SystemTime> {
        std::fs::metadata(&self.dir).and_then(|m| m.modified()).ok()
    }

    /// Read the folder again when files were put in or taken out.
    pub fn refresh(&mut self) {
        if self.changed_at() != self.seen {
            self.read();
        }
    }

    /// The theme of this name.
    pub fn find(&self, name: &str) -> Option<&Saved> {
        let name = clean_name(name).to_lowercase();
        self.themes.iter().find(|saved| saved.theme.name.to_lowercase() == name)
    }

    /// Put a theme into the library.  It replaces the one of the same name.
    pub fn save(&mut self, theme: &Theme) -> Result<(), String> {
        let path = match self.find(&theme.name) {
            Some(saved) => saved.path.clone(),
            None => self.free_path(&theme.name),
        };
        theme.save(&path)?;
        self.read();
        Ok(())
    }

    /// Copy a theme file into the library, under another name if there is one
    /// of its name.  Returns the theme, and what in it couldn't be used.
    pub fn import(&mut self, path: &Path) -> Result<(Theme, Vec<String>), String> {
        let (mut theme, problems) = Theme::load(path)?;
        theme.name = self.free_name(&theme.name);
        self.save(&theme)?;
        Ok((theme, problems))
    }

    /// Give a theme another name.
    pub fn rename(&mut self, path: &Path, name: &str) -> Result<(), String> {
        let name = clean_name(name);
        if self.find(&name).is_some_and(|other| other.path != path) {
            return Err(format!("there already is a theme named \"{name}\""));
        }
        let Some(saved) = self.themes.iter().find(|saved| saved.path == path) else {
            return Err("this theme isn't in the library any more".to_owned());
        };
        let theme = Theme { name, ..saved.theme.clone() };
        let to = if file_name(&theme.name) == file_name(&saved.theme.name) { path.to_owned() } else { self.free_path(&theme.name) };
        theme.save(&to)?;
        if to != path {
            std::fs::remove_file(path).map_err(|e| format!("could not remove {}: {e}", path.display()))?;
        }
        self.read();
        Ok(())
    }

    /// Delete a theme's file.
    pub fn delete(&mut self, path: &Path) -> Result<(), String> {
        std::fs::remove_file(path).map_err(|e| format!("could not delete {}: {e}", path.display()))?;
        self.read();
        Ok(())
    }

    /// `name`, or with a number behind it if it is taken.
    pub fn free_name(&self, name: &str) -> String {
        let name = clean_name(name);
        let numbered = |n: usize| {
            let number = format!(" {n}");
            let kept: String = name.chars().take(MAX_NAME - number.len()).collect();
            format!("{}{number}", kept.trim_end())
        };
        std::iter::once(name.clone()).chain((2..).map(numbered)).find(|name| self.find(name).is_none()).unwrap_or(name)
    }

    /// A file that doesn't exist yet for a theme.
    fn free_path(&self, name: &str) -> PathBuf {
        let file = file_name(name);
        let stem = file.trim_end_matches(".toml");
        let numbered = (2..10_000).map(|n| self.dir.join(format!("{stem}-{n}.toml")));
        std::iter::once(self.dir.join(&file)).chain(numbered).find(|path| !path.exists()).unwrap_or_else(|| self.dir.join(&file))
    }
}

#[cfg(test)]
mod tests;
