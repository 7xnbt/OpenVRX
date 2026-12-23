//! Whether the user wants less motion, which the app on the desktop asks for
//! and keeps in its own settings.

use std::path::PathBuf;
use std::time::{Duration, Instant, SystemTime};

use openvrx_config::boundary::wants_less_motion;

/// How often the file is looked at.
const ROUND: Duration = Duration::from_secs(2);

/// Looks into the app's settings now and then.
pub struct Calm {
    file: PathBuf,
    looked: Option<Instant>,
    written: Option<SystemTime>,
    wanted: bool,
}

impl Calm {
    /// For the app's settings in the runtime's folder.
    pub fn new() -> Self {
        Self::of(openvrx_core::logging::runtime_dir().join("ui.toml"))
    }

    fn of(file: PathBuf) -> Self {
        Self { file, looked: None, written: None, wanted: false }
    }

    /// Whether less motion was wanted when the file was read last.
    pub fn wanted(&self) -> bool {
        self.wanted
    }

    /// Look again if the last time is a while ago.  Returns whether the
    /// answer has changed.
    pub fn look(&mut self) -> bool {
        if self.looked.is_some_and(|at| at.elapsed() < ROUND) {
            return false;
        }
        self.looked = Some(Instant::now());
        self.read()
    }

    fn read(&mut self) -> bool {
        // Without a file nobody has asked for anything.
        let written = std::fs::metadata(&self.file).and_then(|m| m.modified()).ok();
        if written == self.written {
            return false;
        }
        let wanted = match written.map(|_| std::fs::read_to_string(&self.file)) {
            Some(Ok(text)) => wants_less_motion(&text),
            Some(Err(error)) => {
                // Read again the next time; until then the last answer counts.
                tracing::debug!("{} can't be read: {error}", self.file.display());
                return false;
            }
            None => false,
        };
        self.written = written;
        std::mem::replace(&mut self.wanted, wanted) != wanted
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_follows_the_app_s_settings() {
        let folder = std::env::temp_dir().join(format!("openvrx-calm-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let file = folder.join("ui.toml");
        let mut calm = Calm::of(file.clone());
        assert!(!calm.read() && !calm.wanted(), "there is no file");
        std::fs::write(&file, "reduce_motion = true\n").unwrap();
        assert!(calm.read() && calm.wanted());
        assert!(!calm.read(), "nothing new");
        std::fs::remove_file(&file).unwrap();
        assert!(calm.read() && !calm.wanted());
        assert!(calm.looked.is_none() && !calm.look() && !calm.look());
        std::fs::remove_dir_all(&folder).unwrap();
    }
}
