//! The parts of OpenVRX that want to be the PC's OpenVR runtime at the
//! moment.  The file outlives them, so that whoever comes next can tell that
//! one ended without letting go (it crashed) and put things right.

use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::process::Identity;

/// File name in the data folder.
const FILE: &str = "holders.json";
/// More are a sign of a bug, not of OpenVRX.
const MOST: usize = 64;

/// Which part of OpenVRX.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    /// The desktop app.
    App,
    /// The runtime.
    Runtime,
    /// A test.
    Test,
}

/// A part that holds the registration.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Holder {
    /// Its process.
    pub process: Identity,
    /// What it is.
    pub role: Role,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct Holders {
    holders: Vec<Holder>,
}

fn path(folder: &Path) -> PathBuf {
    folder.join(FILE)
}

/// The holders as noted, alive or not.  A broken file counts as empty: the
/// worst that follows is that the registration is put back while another
/// part still wants it, and that part takes it again at its next look.
pub fn read(folder: &Path) -> io::Result<Vec<Holder>> {
    let path = path(folder);
    let text = match std::fs::read(&path) {
        Ok(text) => text,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error),
    };
    match serde_json::from_slice::<Holders>(&text) {
        Ok(holders) => Ok(holders.holders),
        Err(error) => {
            tracing::warn!(path = %path.display(), %error, "the list of OpenVRX's parts that hold the OpenVR registration is broken");
            Ok(Vec::new())
        }
    }
}

/// Note `holders`; no file when there are none.
pub fn write(folder: &Path, holders: &[Holder]) -> io::Result<()> {
    let path = path(folder);
    if holders.is_empty() {
        return match std::fs::remove_file(&path) {
            Err(error) if error.kind() != ErrorKind::NotFound => Err(error),
            _ => Ok(()),
        };
    }
    if holders.len() > MOST {
        return Err(io::Error::other(format!("{} parts of OpenVRX hold the registration, more than can be", holders.len())));
    }
    std::fs::create_dir_all(folder)?;
    let text = serde_json::to_vec_pretty(&Holders { holders: holders.to_vec() })?;
    // A reader must never see half of it.
    let new = path.with_extension("json.new");
    std::fs::write(&new, text)?;
    std::fs::rename(&new, &path)
}

/// The holders whose processes still run.
pub fn alive(holders: Vec<Holder>) -> Vec<Holder> {
    holders.into_iter().filter(|holder| holder.process.is_alive()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn holders_are_kept_and_the_dead_ones_are_told_apart() {
        let folder = std::env::temp_dir().join(format!("openvrx-compat-holders-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        assert_eq!(read(&folder).unwrap(), Vec::new());
        let me = Holder { process: Identity::current(), role: Role::Test };
        let gone = Holder { process: Identity { started: me.process.started.wrapping_add(1), ..me.process }, role: Role::App };
        write(&folder, &[me, gone]).unwrap();
        assert_eq!(read(&folder).unwrap(), vec![me, gone]);
        assert_eq!(alive(read(&folder).unwrap()), vec![me]);
        std::fs::write(path(&folder), "{ half").unwrap();
        assert_eq!(read(&folder).unwrap(), Vec::new());
        write(&folder, &[]).unwrap();
        assert!(!path(&folder).exists());
        std::fs::remove_dir_all(&folder).unwrap();
    }
}
