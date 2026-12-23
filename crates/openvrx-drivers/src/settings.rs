//! The settings drivers read and write.
//!
//! Drivers expect SteamVR's settings with all their defaults, and want to
//! keep some of their own.  OpenVRX puts them together from these files, the
//! later ones winning:
//!
//! 1. what SteamVR assumes for any driver (`driver_defaults.vrsettings`),
//!    and the few defaults its server has built in (see `built_in`),
//! 2. SteamVR's defaults,
//! 3. each driver's defaults, and the few that OpenVRX has otherwise (see
//!    `others_than_steamvrs`),
//! 4. what the user set in SteamVR (`steamvr.vrsettings`),
//! 5. OpenVRX's own file.
//!
//! Only the last one is ever written.  It holds nothing but differences.
//! There, `null` stands for a setting that was removed, so that its default
//! counts again instead of what the user set in SteamVR; under an empty name
//! it stands for a whole section.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use openvrx_assets::json;
use serde_json::{Map, Number, Value};

use crate::find::{DriverPlaces, InstalledDriver};
use crate::sync::lock;

/// Longest name of a section or setting; the header's
/// `k_unMaxSettingsKeyLength`.
const LONGEST_NAME: usize = 128;
/// Longest text kept for a setting.
const LONGEST_TEXT: usize = 64 * 1024;
/// A driver that writes settings in a row causes one write to disk.
const SAVE_DELAY: Duration = Duration::from_secs(1);
/// Time between attempts when the file can't be written.
const RETRY_DELAY: Duration = Duration::from_secs(30);

/// The value of a setting.
#[derive(Debug, Clone, PartialEq)]
pub enum SettingValue {
    /// On or off.
    Bool(bool),
    /// A whole number.
    Int32(i32),
    /// A number.
    Float(f32),
    /// Text.
    String(String),
}

impl SettingValue {
    fn to_json(&self) -> Result<Value, SettingsError> {
        Ok(match self {
            Self::Bool(value) => Value::Bool(*value),
            Self::Int32(value) => Value::from(*value),
            // By way of its shortest spelling: 0.063 should read 0.063 in
            // the file, not 0.06300000101327896.
            Self::Float(value) => value
                .to_string()
                .parse::<f64>()
                .ok()
                .and_then(Number::from_f64)
                .map(Value::Number)
                .ok_or_else(|| SettingsError::NotAllowed(format!("{value} can't be stored")))?,
            Self::String(text) if text.len() > LONGEST_TEXT => {
                return Err(SettingsError::NotAllowed(format!("a text of {} bytes is too long", text.len())));
            }
            Self::String(text) => Value::String(text.clone()),
        })
    }

    fn from_json(value: &Value) -> Option<Self> {
        Some(match value {
            Value::Bool(value) => Self::Bool(*value),
            Value::Number(number) => match number.as_i64().and_then(|n| i32::try_from(n).ok()) {
                Some(whole) => Self::Int32(whole),
                None => Self::Float(number.as_f64()? as f32),
            },
            Value::String(text) => Self::String(text.clone()),
            _ => return None,
        })
    }
}

impl From<bool> for SettingValue {
    fn from(value: bool) -> Self {
        Self::Bool(value)
    }
}

impl From<i32> for SettingValue {
    fn from(value: i32) -> Self {
        Self::Int32(value)
    }
}

impl From<f32> for SettingValue {
    fn from(value: f32) -> Self {
        Self::Float(value)
    }
}

impl From<&str> for SettingValue {
    fn from(value: &str) -> Self {
        Self::String(value.to_owned())
    }
}

/// Why a setting wasn't changed or kept.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SettingsError {
    /// The name or the value can't be used.
    #[error("the setting can't be changed: {0}")]
    NotAllowed(String),
    /// The change counts until OpenVRX ends, but the file can't be written.
    #[error("the settings can't be saved to {path}: {problem}")]
    Save {
        /// The file.
        path: PathBuf,
        /// What went wrong.
        problem: String,
    },
}

type Section = Map<String, Value>;
type Sections = BTreeMap<String, Section>;

/// All settings drivers can see.
#[derive(Debug)]
pub(crate) struct Settings {
    for_any_driver: Section,
    defaults: Sections,
    user: Sections,
    own: Mutex<Own>,
    /// Something in `own` isn't on disk yet.
    unsaved: AtomicBool,
    path: PathBuf,
}

#[derive(Debug, Default)]
struct Own {
    sections: Sections,
    /// Not before this moment is the file written again.
    save_after: Option<Instant>,
    /// The last attempt to save failed, and was reported.
    failing: bool,
    /// There is a file that couldn't be read.  It's put aside, not
    /// overwritten.
    unreadable: bool,
}

impl Settings {
    /// Read all files.  The ones that can't be read count as empty, which is
    /// logged.
    pub fn load(places: &DriverPlaces, drivers: &[InstalledDriver], own: &Path) -> Self {
        let resources = places.steamvr.as_ref().map(|path| path.join("resources").join("settings"));
        let for_any_driver = resources.as_ref().map(|path| read_json(&path.join("driver_defaults.vrsettings"))).unwrap_or_default();
        let mut defaults = built_in();
        merge(&mut defaults, resources.as_ref().map(|path| read_sections(&path.join("default.vrsettings"))).unwrap_or_default());
        for driver in drivers {
            merge(&mut defaults, read_sections(&driver.resources().join("settings").join("default.vrsettings")));
        }
        merge(&mut defaults, others_than_steamvrs());
        let user = places.steamvr_config.as_ref().map(|path| read_sections(&path.join("steamvr.vrsettings"))).unwrap_or_default();
        let (sections, unreadable) = match json::read(own) {
            Ok(value) => (sections_of(value), false),
            Err(_) if !own.exists() => (Sections::new(), false),
            Err(error) => {
                tracing::error!(%error, "OpenVRX's settings for drivers can't be read; it goes on without them");
                (Sections::new(), true)
            }
        };
        Self {
            for_any_driver,
            defaults,
            user,
            own: Mutex::new(Own { sections, unreadable, ..Own::default() }),
            unsaved: AtomicBool::new(false),
            path: own.to_path_buf(),
        }
    }

    fn json(&self, section: &str, key: &str) -> Option<Value> {
        let from = |sections: &Sections| sections.get(section).and_then(|s| s.get(key)).filter(|v| !v.is_null()).cloned();
        let mut removed = false;
        if let Some(own) = lock(&self.own).sections.get(section) {
            match own.get(key) {
                Some(Value::Null) => removed = true,
                Some(value) => return Some(value.clone()),
                None => removed = own.contains_key(""),
            }
        }
        let user = if removed { None } else { from(&self.user) };
        user.or_else(|| self.default_json(section, key))
    }

    fn default_json(&self, section: &str, key: &str) -> Option<Value> {
        let value = self.defaults.get(section).and_then(|s| s.get(key)).filter(|v| !v.is_null());
        let value = value.or_else(|| section.starts_with("driver_").then(|| self.for_any_driver.get(key))?.filter(|v| !v.is_null()));
        value.cloned()
    }

    /// Whether the user, or a driver, set this to something else than its
    /// default.
    pub fn is_changed(&self, section: &str, key: &str) -> bool {
        self.json(section, key) != self.default_json(section, key)
    }

    /// A setting as it is.
    pub fn get(&self, section: &str, key: &str) -> Option<SettingValue> {
        SettingValue::from_json(&self.json(section, key)?)
    }

    /// A setting as on or off.  Numbers count as on unless they are 0.
    pub fn bool(&self, section: &str, key: &str) -> Option<bool> {
        match self.json(section, key)? {
            Value::Bool(value) => Some(value),
            Value::Number(number) => Some(number.as_f64()? != 0.0),
            _ => None,
        }
    }

    /// A setting as a whole number.
    pub fn int32(&self, section: &str, key: &str) -> Option<i32> {
        match self.json(section, key)? {
            Value::Bool(value) => Some(i32::from(value)),
            // A cast from a float stays within the limits of an i32.
            Value::Number(number) => Some(number.as_f64()?.round() as i32),
            _ => None,
        }
    }

    /// A setting as a number.
    pub fn float(&self, section: &str, key: &str) -> Option<f32> {
        match self.json(section, key)? {
            Value::Bool(value) => Some(f32::from(u8::from(value))),
            Value::Number(number) => Some(number.as_f64()? as f32),
            _ => None,
        }
    }

    /// A setting as text.
    pub fn string(&self, section: &str, key: &str) -> Option<String> {
        match self.json(section, key)? {
            Value::String(text) => Some(text),
            Value::Bool(value) => Some(value.to_string()),
            Value::Number(number) => Some(number.to_string()),
            _ => None,
        }
    }

    /// The names of the settings a section has, in any file, without those
    /// that were removed.  In no particular order.
    pub fn keys(&self, section: &str) -> Vec<String> {
        let mut names: Vec<String> = Vec::new();
        let mut add = |from: Option<&Section>| {
            for name in from.into_iter().flat_map(Section::keys) {
                if !name.is_empty() && !names.contains(name) {
                    names.push(name.clone());
                }
            }
        };
        add(self.defaults.get(section));
        add(self.user.get(section));
        add(lock(&self.own).sections.get(section));
        names.retain(|name| self.json(section, name).is_some());
        names
    }

    /// Change a setting.  Returns whether that made a difference.
    pub fn set(&self, section: &str, key: &str, value: &SettingValue) -> Result<bool, SettingsError> {
        check_name(section)?;
        check_name(key)?;
        let value = value.to_json()?;
        if self.json(section, key).as_ref() == Some(&value) {
            return Ok(false);
        }
        self.change(|own| {
            own.entry(section.to_owned()).or_default().insert(key.to_owned(), value);
        });
        Ok(true)
    }

    /// Go back to a setting's default.  Returns whether that made a
    /// difference.
    pub fn remove(&self, section: &str, key: &str) -> Result<bool, SettingsError> {
        check_name(section)?;
        check_name(key)?;
        let before = self.json(section, key);
        self.change(|own| {
            own.entry(section.to_owned()).or_default().insert(key.to_owned(), Value::Null);
        });
        Ok(self.json(section, key) != before)
    }

    /// Go back to the defaults of a whole section.
    pub fn remove_section(&self, section: &str) -> Result<(), SettingsError> {
        check_name(section)?;
        self.change(|own| {
            own.insert(section.to_owned(), Section::from_iter([(String::new(), Value::Null)]));
        });
        Ok(())
    }

    fn change(&self, edit: impl FnOnce(&mut Sections)) {
        let mut own = lock(&self.own);
        edit(&mut own.sections);
        // A series of changes is written once, but not put off forever.
        if !self.unsaved.swap(true, Ordering::SeqCst) {
            own.save_after = Some(Instant::now() + SAVE_DELAY);
        }
    }

    /// Write the file if a change has been waiting long enough.  Cheap when
    /// there is nothing to do.  A failure is logged once and tried again.
    pub fn save_when_due(&self) {
        if !self.unsaved.load(Ordering::SeqCst) || lock(&self.own).save_after.is_some_and(|at| Instant::now() < at) {
            return;
        }
        // It's logged where it happens.
        let _ = self.save();
    }

    /// Write the file now if there is something new.  Only the drivers'
    /// thread does this, so there are never two who write.
    pub fn save(&self) -> Result<(), SettingsError> {
        let (text, put_aside) = {
            let own = lock(&self.own);
            // Whatever changes from here on has to be saved again.
            if !self.unsaved.swap(false, Ordering::SeqCst) {
                return Ok(());
            }
            (serde_json::to_vec_pretty(&own.sections), own.unreadable)
        };
        // Without the lock: drivers that look at a setting don't have to wait
        // for the disk.
        let written = text.map_err(std::io::Error::from).and_then(|text| self.write(&text, put_aside));
        let mut own = lock(&self.own);
        match written {
            Ok(()) => {
                own.unreadable = false;
                if std::mem::take(&mut own.failing) {
                    tracing::info!(file = %self.path.display(), "the settings for drivers can be saved again");
                }
                Ok(())
            }
            Err(error) => {
                let error = SettingsError::Save { path: self.path.clone(), problem: error.to_string() };
                self.unsaved.store(true, Ordering::SeqCst);
                own.save_after = Some(Instant::now() + RETRY_DELAY);
                if !std::mem::replace(&mut own.failing, true) {
                    tracing::error!("{error}");
                }
                Err(error)
            }
        }
    }

    fn write(&self, text: &[u8], put_aside: bool) -> std::io::Result<()> {
        if let Some(folder) = self.path.parent() {
            std::fs::create_dir_all(folder)?;
        }
        if put_aside {
            std::fs::rename(&self.path, self.path.with_extension("unreadable"))?;
        }
        // Whoever is interrupted here leaves the old file or the new one,
        // never half of one.
        let new = self.path.with_extension("new");
        std::fs::write(&new, text)?;
        std::fs::rename(&new, &self.path)
    }
}

fn check_name(name: &str) -> Result<(), SettingsError> {
    if name.is_empty() || name.len() >= LONGEST_NAME {
        return Err(SettingsError::NotAllowed(format!("a name of {} bytes can't be used", name.len())));
    }
    Ok(())
}

/// What's in a file; nothing if there is none.
fn read_json(path: &Path) -> Section {
    if !path.is_file() {
        return Section::new();
    }
    match json::read(path) {
        Ok(Value::Object(object)) => object,
        Ok(_) => {
            tracing::warn!(file = %path.display(), "a settings file isn't a JSON object");
            Section::new()
        }
        Err(error) => {
            tracing::warn!(%error, "a settings file can't be read");
            Section::new()
        }
    }
}

fn read_sections(path: &Path) -> Sections {
    sections_of(Value::Object(read_json(path)))
}

/// The sections of a settings file.  What isn't in a section, such as the
/// warning at the top of SteamVR's defaults, is left out.
fn sections_of(value: Value) -> Sections {
    let Value::Object(object) = value else {
        return Sections::new();
    };
    object
        .into_iter()
        .filter_map(|(name, section)| match section {
            Value::Object(section) => Some((name, section)),
            _ => None,
        })
        .collect()
}

/// Defaults that SteamVR's server has built in rather than in a file, for
/// the settings of its cameras.  Without them the `lighthouse` driver reads
/// `trackedCamera` as off and leaves the camera of a Vive or an Index out
/// ("InitTrackedCamera(): Rejecting camera ... due to vr settings").  The
/// values are those `vrserver.exe` of SteamVR 2.19.7 starts from; every file
/// comes after them.
fn built_in() -> Sections {
    let mut sections = Sections::new();
    let mut put = |section: &str, key: &str, value: Value| {
        sections.entry(section.to_owned()).or_default().insert(key.to_owned(), value);
    };
    put("driver_lighthouse", "trackedCamera", Value::Bool(true));
    put("driver_lighthouse", "cameraFrameCaptureOffsetTime", Value::from(-0.04288));
    put("driver_lighthouse", "cameraFrameRate", Value::from(60));
    put("driver_lighthouse", "cameraSensorFrameRate", Value::from(120));
    put("driver_lighthouse", "cameraEdgeEnhancement", Value::Bool(false));
    put("driver_lighthouse", "cameraISPSyncDivisor", Value::from(15));
    put("camera", "developerModes", Value::Bool(false));
    put("camera", "enableCameraSurfaces", Value::Bool(false));
    sections
}

/// Defaults that are other ones in OpenVRX than in SteamVR's files.
///
/// SteamVR leaves the camera of a headset off until the user turns it on in
/// SteamVR, and the `lighthouse` driver then refuses everything about it.
/// OpenVRX has a setting of its own for that, and never starts a camera that
/// it doesn't allow, so its users needn't have been to SteamVR's settings.
fn others_than_steamvrs() -> Sections {
    let camera = Section::from_iter([("enableCamera".to_owned(), Value::Bool(true))]);
    Sections::from([("camera".to_owned(), camera)])
}

fn merge(into: &mut Sections, from: Sections) {
    for (name, section) in from {
        into.entry(name).or_default().extend(section);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::find::{find_drivers, tests::install};
    use crate::testing::TempFolder;

    fn write(path: &Path, text: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    /// A pretended SteamVR with settings in all of its files.
    fn load(temp: &TempFolder) -> Settings {
        let steamvr = temp.path().join("steamvr");
        write(&steamvr.join("resources/settings/driver_defaults.vrsettings"), r#"{ "enable": true, "loadPriority": 0 }"#);
        write(
            &steamvr.join("resources/settings/default.vrsettings"),
            r#"{ "!!__WARNING__": "don't", "steamvr": { "ipd": 0.063, "requireHmd": true }, "driver_null": { "enable": false },
                "camera": { "enableCamera": false } }"#,
        );
        install(&steamvr.join("drivers/mine"), "{}");
        write(
            &steamvr.join("drivers/mine/resources/settings/default.vrsettings"),
            r#"{ "driver_mine": { "speed": 3, "loadPriority": 5, "name": "x" } }"#,
        );
        write(&temp.path().join("config/steamvr.vrsettings"), r#"{ "steamvr": { "ipd": 0.07 }, "driver_mine": { "speed": 4 } }"#);
        let places = DriverPlaces {
            steamvr: Some(steamvr),
            steamvr_config: Some(temp.path().join("config")),
            ..DriverPlaces::default()
        };
        Settings::load(&places, &find_drivers(&places), &temp.path().join("own/drivers.vrsettings"))
    }

    #[test]
    fn later_files_win() {
        let temp = TempFolder::new("settings-layers");
        let settings = load(&temp);
        assert_eq!(settings.float("steamvr", "ipd"), Some(0.07), "the user's value");
        assert_eq!(settings.bool("steamvr", "requireHmd"), Some(true), "SteamVR's default");
        assert_eq!(settings.int32("driver_mine", "speed"), Some(4), "the user's value for a driver");
        assert_eq!(settings.int32("driver_mine", "loadPriority"), Some(5), "the driver's default");
        assert_eq!(settings.bool("driver_mine", "enable"), Some(true), "what holds for any driver");
        assert_eq!(settings.bool("driver_null", "enable"), Some(false));
        assert_eq!(settings.bool("steamvr", "enable"), None);
        assert_eq!(settings.get("nothing", "here"), None);
        assert_eq!(settings.set("driver_mine", "speed", &9.into()), Ok(true));
        assert_eq!(settings.int32("driver_mine", "speed"), Some(9), "OpenVRX's own value");
    }

    #[test]
    fn the_defaults_steamvrs_server_has_built_in_are_there() {
        let temp = TempFolder::new("settings-built-in");
        let settings = load(&temp);
        assert_eq!(settings.bool("driver_lighthouse", "trackedCamera"), Some(true), "the Vive's camera isn't turned down");
        assert_eq!(settings.int32("driver_lighthouse", "cameraFrameRate"), Some(60));
        assert!(!settings.is_changed("driver_lighthouse", "trackedCamera"));
        assert_eq!(settings.bool("camera", "enableCamera"), Some(true), "SteamVR's file says false");
        settings.set("driver_lighthouse", "trackedCamera", &false.into()).unwrap();
        assert_eq!(settings.bool("driver_lighthouse", "trackedCamera"), Some(false), "they are defaults like any other");
    }

    #[test]
    fn a_choice_is_told_from_a_default() {
        let temp = TempFolder::new("settings-choice");
        let settings = load(&temp);
        assert!(settings.is_changed("steamvr", "ipd") && settings.is_changed("driver_mine", "speed"));
        assert!(!settings.is_changed("driver_null", "enable") && !settings.is_changed("nothing", "here"));
        settings.set("driver_null", "enable", &true.into()).unwrap();
        assert!(settings.is_changed("driver_null", "enable"));
        settings.set("driver_null", "enable", &false.into()).unwrap();
        assert!(!settings.is_changed("driver_null", "enable"));
    }

    #[test]
    fn values_are_converted_where_that_makes_sense() {
        let temp = TempFolder::new("settings-types");
        let settings = load(&temp);
        assert_eq!(settings.bool("driver_mine", "speed"), Some(true));
        assert_eq!(settings.float("driver_mine", "speed"), Some(4.0));
        assert_eq!(settings.string("driver_mine", "speed").as_deref(), Some("4"));
        assert_eq!(settings.int32("steamvr", "requireHmd"), Some(1));
        assert_eq!(settings.int32("steamvr", "ipd"), Some(0));
        assert_eq!(settings.bool("driver_mine", "name"), None);
        assert_eq!(settings.float("driver_mine", "name"), None);
        assert_eq!(settings.get("steamvr", "ipd"), Some(SettingValue::Float(0.07)));
        assert_eq!(settings.get("driver_mine", "speed"), Some(SettingValue::Int32(4)));
    }

    #[test]
    fn only_differences_are_saved_and_come_back() {
        let temp = TempFolder::new("settings-save");
        let file = temp.path().join("own/drivers.vrsettings");
        let settings = load(&temp);
        assert_eq!(settings.set("steamvr", "requireHmd", &true.into()), Ok(false), "that's what it is already");
        settings.save().unwrap();
        assert!(!file.exists(), "nothing changed");
        assert_eq!(settings.set("driver_mine", "ipd", &0.063f32.into()), Ok(true));
        assert_eq!(settings.set("driver_mine", "label", &"Größe".into()), Ok(true));
        settings.save().unwrap();
        let text = std::fs::read_to_string(&file).unwrap();
        assert!(text.contains("\"ipd\": 0.063") && !text.contains("requireHmd"), "{text}");

        let again = load(&temp);
        assert_eq!(again.float("driver_mine", "ipd"), Some(0.063));
        assert_eq!(again.string("driver_mine", "label").as_deref(), Some("Größe"));
    }

    #[test]
    fn a_removed_setting_goes_back_to_its_default() {
        let temp = TempFolder::new("settings-remove");
        let settings = load(&temp);
        assert_eq!(settings.remove("driver_mine", "speed"), Ok(true));
        assert_eq!(settings.int32("driver_mine", "speed"), Some(3), "not the user's 4");
        settings.set("driver_mine", "other", &1.into()).unwrap();
        settings.remove_section("driver_mine").unwrap();
        assert_eq!(settings.get("driver_mine", "other"), None);
        assert_eq!(settings.int32("driver_mine", "loadPriority"), Some(5));
        settings.remove_section("steamvr").unwrap();
        settings.save().unwrap();
        let again = load(&temp);
        assert_eq!(again.float("steamvr", "ipd"), Some(0.063));
        assert_eq!(again.int32("driver_mine", "speed"), Some(3));
        again.set("steamvr", "ipd", &0.06f32.into()).unwrap();
        assert_eq!(again.float("steamvr", "ipd"), Some(0.06));
    }

    #[test]
    fn the_names_in_a_section_come_from_every_file() {
        let temp = TempFolder::new("settings-keys");
        let settings = load(&temp);
        let sorted = |mut names: Vec<String>| {
            names.sort();
            names
        };
        assert_eq!(sorted(settings.keys("steamvr")), ["ipd", "requireHmd"]);
        settings.set("steamvr", "mine", &1.into()).unwrap();
        settings.set("steamvr", "gone", &1.into()).unwrap();
        settings.remove("steamvr", "gone").unwrap();
        assert_eq!(sorted(settings.keys("steamvr")), ["ipd", "mine", "requireHmd"], "a removed one without a default is gone");
        settings.remove_section("driver_mine").unwrap();
        assert_eq!(sorted(settings.keys("driver_mine")), ["loadPriority", "name", "speed"], "the defaults stay");
        assert!(settings.keys("nothing").is_empty());
    }

    #[test]
    fn steamvrs_files_stay_as_they_are() {
        let temp = TempFolder::new("settings-readonly");
        let settings = load(&temp);
        let theirs = temp.path().join("config/steamvr.vrsettings");
        let before = std::fs::read(&theirs).unwrap();
        settings.set("steamvr", "ipd", &0.06f32.into()).unwrap();
        settings.remove_section("driver_mine").unwrap();
        settings.save().unwrap();
        assert_eq!(std::fs::read(&theirs).unwrap(), before);
    }

    #[test]
    fn a_damaged_file_is_put_aside() {
        let temp = TempFolder::new("settings-damaged");
        let file = temp.path().join("own/drivers.vrsettings");
        write(&file, "{ \"driver_mine\": { \"speed\": ");
        let settings = load(&temp);
        assert_eq!(settings.int32("driver_mine", "speed"), Some(4));
        settings.set("driver_mine", "speed", &7.into()).unwrap();
        settings.save().unwrap();
        assert_eq!(load(&temp).int32("driver_mine", "speed"), Some(7));
        assert!(file.with_extension("unreadable").is_file());
    }

    #[test]
    fn changes_wait_a_moment_before_they_are_saved() {
        let temp = TempFolder::new("settings-delay");
        let file = temp.path().join("own/drivers.vrsettings");
        let settings = load(&temp);
        settings.set("driver_mine", "speed", &7.into()).unwrap();
        settings.save_when_due();
        assert!(!file.exists());
        lock(&settings.own).save_after = Some(Instant::now());
        settings.save_when_due();
        assert!(file.exists());
    }

    #[test]
    fn a_file_that_cant_be_written_is_an_error() {
        let temp = TempFolder::new("settings-unwritable");
        // A file where the folder should be.
        write(&temp.path().join("own"), "");
        let settings = load(&temp);
        settings.set("driver_mine", "speed", &7.into()).unwrap();
        assert!(matches!(settings.save(), Err(SettingsError::Save { .. })));
        assert_eq!(settings.int32("driver_mine", "speed"), Some(7), "it still counts for now");
    }

    #[test]
    fn useless_names_and_values_are_refused() {
        let temp = TempFolder::new("settings-refuse");
        let settings = load(&temp);
        assert!(settings.set("", "key", &1.into()).is_err());
        assert!(settings.set("driver_mine", "", &1.into()).is_err());
        assert!(settings.set("driver_mine", &"k".repeat(200), &1.into()).is_err());
        assert!(settings.set("driver_mine", "nan", &f32::NAN.into()).is_err());
        assert!(settings.set("driver_mine", "long", &"x".repeat(LONGEST_TEXT + 1).as_str().into()).is_err());
    }
}
