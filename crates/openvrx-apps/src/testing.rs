//! What several tests need.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

/// A folder for one test, removed when the test ends.
pub struct TempFolder(PathBuf);

impl TempFolder {
    /// Make an empty one.  `name` helps to recognise it.
    pub fn new(name: &str) -> Self {
        static COUNT: AtomicU32 = AtomicU32::new(0);
        let number = COUNT.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!("openvrx-apps-{name}-{}-{number}", std::process::id()));
        std::fs::create_dir_all(&path).expect("a folder for this test");
        Self(path)
    }

    /// Where it is.
    pub fn path(&self) -> &Path {
        &self.0
    }

    /// Something in it.  `name` is written as on Windows.
    pub fn at(&self, name: &str) -> PathBuf {
        self.0.join(if cfg!(windows) { name.to_owned() } else { name.replace('\\', "/") })
    }

    /// Write a file in it, with the folders it needs.  On Linux it may be run.
    pub fn write(&self, name: &str, content: impl AsRef<[u8]>) -> PathBuf {
        let path = self.at(name);
        if let Some(folder) = path.parent() {
            std::fs::create_dir_all(folder).expect("a folder for this test");
        }
        std::fs::write(&path, content).expect("a file for this test");
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        std::fs::set_permissions(&path, std::os::unix::fs::PermissionsExt::from_mode(0o755)).expect("a program for this test");
        path
    }
}

impl Drop for TempFolder {
    fn drop(&mut self) {
        // A file that is still open costs a leftover in the temporary folder,
        // and no test should fail for that.
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
