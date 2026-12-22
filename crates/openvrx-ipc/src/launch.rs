//! How a VR application starts the runtime when it isn't running.
//!
//! The library an application loads doesn't know where OpenVRX is installed,
//! so the runtime leaves a note every time it starts.

use std::io;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

/// The command that starts the runtime.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuntimeProgram {
    /// The program.
    pub program: PathBuf,
    /// Its arguments.
    pub arguments: Vec<String>,
}

impl RuntimeProgram {
    /// Where the note is.
    pub fn path() -> PathBuf {
        openvrx_core::logging::runtime_dir().join(format!("runtime-program{}.json", crate::protocol::instance_suffix()))
    }

    /// Leave the note.
    pub fn save(&self) -> io::Result<()> {
        let path = Self::path();
        if let Some(folder) = path.parent() {
            std::fs::create_dir_all(folder)?;
        }
        // A reader must never see half of it.
        let new = path.with_extension("json.new");
        std::fs::write(&new, serde_json::to_vec_pretty(self)?)?;
        std::fs::rename(&new, &path)
    }

    /// Read the note.
    pub fn load() -> io::Result<Self> {
        let text = std::fs::read(Self::path())?;
        Ok(serde_json::from_slice(&text)?)
    }

    /// The file that says that programs must not start the runtime.  It is
    /// a file of its own, not part of the note, because the setting can
    /// change while the runtime doesn't run.
    pub fn refusal_path() -> PathBuf {
        openvrx_core::logging::runtime_dir().join(format!("no-start-by-programs{}", crate::protocol::instance_suffix()))
    }

    /// Whether programs may start the runtime: the user hasn't turned that
    /// off.  Only looks whether a file is there, so it is quick.
    pub fn programs_may_start() -> bool {
        !Self::refusal_path().exists()
    }

    /// Let programs start the runtime, or don't.
    pub fn set_programs_may_start(may: bool) -> io::Result<()> {
        let path = Self::refusal_path();
        if may {
            return match std::fs::remove_file(&path) {
                Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
                _ => Ok(()),
            };
        }
        if let Some(folder) = path.parent() {
            std::fs::create_dir_all(folder)?;
        }
        std::fs::write(&path, b"The OpenVRX setting compat.start_runtime_for_programs is off.\r\n")
    }
}
