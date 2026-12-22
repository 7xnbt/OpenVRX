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

    /// Write a file in it, with the folders it needs.
    pub fn write(&self, name: &str, content: impl AsRef<[u8]>) -> PathBuf {
        let path = self.0.join(name);
        if let Some(folder) = path.parent() {
            std::fs::create_dir_all(folder).expect("a folder for this test");
        }
        std::fs::write(&path, content).expect("a file for this test");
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
