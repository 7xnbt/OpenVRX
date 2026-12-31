//! A lock on a file says that there is a runtime.  The kernel lets go of it
//! with the process, however that ends.
//!
//! The file is where the shared memory is, whose names every runtime of this
//! user has in common, and not in the runtime's folder: programs with another
//! environment may have another folder.

use std::fs::{DirBuilder, File, OpenOptions};
use std::io::{self, ErrorKind};
use std::os::fd::AsRawFd;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

use openvrx_core::logging;
use openvrx_ipc::protocol::only_runtime_name;
use openvrx_ipc::shared::folder;

/// Held by the process that is the runtime.
pub struct OnlyRuntime {
    file: File,
    path: PathBuf,
}

impl OnlyRuntime {
    /// Become the runtime if nobody else is.  An error means that nobody can.
    pub(super) fn try_claim() -> Result<Option<Self>, String> {
        // The name is written as Windows wants it.
        let name = only_runtime_name();
        // SAFETY: the call has no arguments and can't fail.
        let user = unsafe { libc::geteuid() };
        let claim = Self::try_claim_in(folder(), &format!("{}.{user}", name.trim_start_matches("Local\\")))?;
        if claim.is_some() {
            // Other users have no business in there.
            let folder = logging::runtime_dir();
            let made = DirBuilder::new().recursive(true).mode(0o700).create(&folder);
            made.map_err(|error| format!("the folder {} can't be made: {error}", folder.display()))?;
        }
        Ok(claim)
    }

    fn try_claim_in(folder: &Path, name: &str) -> Result<Option<Self>, String> {
        let path = folder.join(name);
        // Anybody can put anything into the folder.  Opening a pipe would wait
        // for its other end without `O_NONBLOCK`, which means nothing for files.
        let open = || OpenOptions::new().read(true).write(true).create(true).truncate(false).mode(0o600).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(&path);
        let refused = |error: io::Error| format!("whether a runtime runs already can't be told, because {} can't be locked: {error}", path.display());
        loop {
            let file = open().map_err(refused)?;
            // SAFETY: the descriptor is open; this doesn't wait.
            if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
                return match io::Error::last_os_error() {
                    error if error.kind() == ErrorKind::WouldBlock => Ok(None),
                    error => Err(refused(error)),
                };
            }
            // The runtime before this one may just have removed the file: then
            // this lock says nothing.
            let own = file.metadata().map_err(refused)?;
            if std::fs::symlink_metadata(&path).is_ok_and(|there| (there.dev(), there.ino()) == (own.dev(), own.ino())) {
                return Ok(Some(Self { file, path }));
            }
        }
    }
}

impl Drop for OnlyRuntime {
    fn drop(&mut self) {
        // Before the lock goes, so this is the locked one.  If it stays, the
        // next runtime uses it.
        let _ = std::fs::remove_file(&self.path);
        // Programs that the runtime started must not keep it.
        // SAFETY: the descriptor is open.
        unsafe { libc::flock(self.file.as_raw_fd(), libc::LOCK_UN) };
    }
}

#[cfg(test)]
mod tests {
    use std::io::{BufRead, BufReader};
    use std::process::{Command, Stdio};

    use super::*;

    /// The folder in which another process is to be the runtime.
    const FOLDER: &str = "OPENVRX_TEST_ONLY_RUNTIME";

    #[test]
    fn there_is_one_at_a_time_and_a_crash_makes_room() {
        if let Some(folder) = std::env::var_os(FOLDER) {
            let _claim = OnlyRuntime::try_claim_in(Path::new(&folder), "test").unwrap().expect("nobody else has it");
            println!("claimed");
            std::thread::sleep(std::time::Duration::from_secs(60));
            return;
        }
        let folder = std::env::temp_dir().join(format!("openvrxd-only-runtime-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let claim = || OnlyRuntime::try_claim_in(&folder, "test").unwrap();
        let mine = claim().expect("nobody else has it");
        assert!(claim().is_none());
        assert!(OnlyRuntime::try_claim_in(&folder, "test.2").unwrap().is_some(), "another instance");
        drop(mine);
        let test = std::thread::current().name().unwrap().to_owned();
        let mut other = Command::new(std::env::current_exe().unwrap());
        let mut other = other.args(["--exact", &test, "--nocapture"]).env(FOLDER, &folder).stdout(Stdio::piped()).spawn().unwrap();
        let mut said = BufReader::new(other.stdout.take().unwrap()).lines();
        assert!(said.any(|line| line.unwrap().contains("claimed")));
        assert!(claim().is_none());
        other.kill().unwrap();
        other.wait().unwrap();
        drop(claim().expect("its lock went with it"));
        std::fs::remove_dir(&folder).expect("nothing stays in it");
    }

    #[test]
    fn a_folder_that_cannot_be_used_is_an_error() {
        let error = OnlyRuntime::try_claim_in(Path::new("/dev/null/openvrx"), "test").err().unwrap();
        assert!(error.contains("/dev/null/openvrx/test"), "{error}");
    }
}
