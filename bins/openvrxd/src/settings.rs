//! The settings file, and the settings in use.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use openvrx_config::{ConfigError, RuntimeConfig};
use openvrx_sessions::lock;

/// Keeps the settings, on disk and in memory.
pub struct Settings {
    path: PathBuf,
    current: Mutex<Arc<RuntimeConfig>>,
    /// Held while a change is saved and applied, so that two changes at the
    /// same time are applied in the order they are saved.
    changing: Mutex<()>,
    problem: Option<String>,
}

impl Settings {
    /// Read the file at `path`.  A broken one is put aside, so that VR works
    /// and nothing the user wrote is lost.
    pub fn load(path: &Path) -> Self {
        let (config, problem) = match openvrx_config::load(path) {
            Ok(config) => (config, None),
            Err(error) => {
                let problem = put_aside(path, &error);
                tracing::error!("{problem}");
                (RuntimeConfig::default(), Some(problem))
            }
        };
        tracing::info!(path = %path.display(), version = config.schema_version, "settings loaded");
        Self { path: path.to_owned(), current: Mutex::new(Arc::new(config)), changing: Mutex::new(()), problem }
    }

    /// Where they are stored.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The settings in use.
    pub fn current(&self) -> Arc<RuntimeConfig> {
        Arc::clone(&lock(&self.current))
    }

    /// What was wrong with the file, in words for the user.
    pub fn problem(&self) -> Option<&str> {
        self.problem.as_deref()
    }

    /// Save new settings, then `apply` them: it gets the old and the new
    /// ones.  Settings that can't be saved aren't applied either.
    pub fn replace(&self, new: RuntimeConfig, apply: impl FnOnce(&RuntimeConfig, &RuntimeConfig)) -> Result<(), String> {
        let _changing = lock(&self.changing);
        openvrx_config::save(&new, &self.path).map_err(|e| e.to_string())?;
        let new = Arc::new(new);
        let old = std::mem::replace(&mut *lock(&self.current), Arc::clone(&new));
        apply(&old, &new);
        tracing::info!(path = %self.path.display(), "settings saved");
        Ok(())
    }
}

/// Keep a copy of a file that can't be read, and say what happened.
fn put_aside(path: &Path, error: &ConfigError) -> String {
    let copy = path.with_extension("toml.broken");
    match std::fs::copy(path, &copy) {
        Ok(_) => format!("The settings file has an error, so the default settings are used. The file was kept as {}. ({error})", copy.display()),
        Err(failed) => format!("The settings in {} can't be read, so the default settings are used. ({error}; copying the file: {failed})", path.display()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn changes_are_saved_before_they_are_applied() {
        let folder = std::env::temp_dir().join(format!("openvrxd-settings-{}", std::process::id()));
        let path = folder.join("openvrx.toml");
        let settings = Settings::load(&path);
        assert!(settings.problem().is_none());
        let mut new = RuntimeConfig::clone(&settings.current());
        new.compositor.render_scale = 1.5;
        settings
            .replace(new, |old, new| {
                assert_eq!((old.compositor.render_scale, new.compositor.render_scale), (1.0, 1.5));
                assert_eq!(openvrx_config::load(&path).unwrap().compositor.render_scale, 1.5);
            })
            .unwrap();
        assert_eq!(settings.current().compositor.render_scale, 1.5);

        // Impossible ones change nothing.
        let mut bad = RuntimeConfig::clone(&settings.current());
        bad.compositor.render_scale = -1.0;
        assert!(settings.replace(bad, |_, _| panic!("applied")).is_err());
        assert_eq!(settings.current().compositor.render_scale, 1.5);
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn a_broken_file_is_kept_and_reported() {
        let folder = std::env::temp_dir().join(format!("openvrxd-broken-settings-{}", std::process::id()));
        let path = folder.join("openvrx.toml");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(&path, "render_scale = = 2").unwrap();
        let settings = Settings::load(&path);
        assert_eq!(*settings.current(), RuntimeConfig::default());
        assert!(settings.problem().unwrap().contains("openvrx.toml.broken"));
        settings.replace(RuntimeConfig::default(), |_, _| {}).unwrap();
        assert_eq!(std::fs::read_to_string(folder.join("openvrx.toml.broken")).unwrap(), "render_scale = = 2");
        std::fs::remove_dir_all(folder).unwrap();
    }
}
