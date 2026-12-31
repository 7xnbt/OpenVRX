//! OpenXR's default runtime: the value `ActiveRuntime` of a key that the
//! documentation of OpenXR's loader names.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::{io_error, DefaultError, Restored};
use crate::application::same_path;
use crate::win::registry::{RegistryValue, Root};

/// The key for 64-bit programs.
pub(super) const KEY: &str = r"SOFTWARE\Khronos\OpenXR\1";
/// The same for 32-bit programs.
pub(super) const KEY_32: &str = r"SOFTWARE\WOW6432Node\Khronos\OpenXR\1";
/// The value with the path of the runtime's manifest.
pub(super) const VALUE: &str = "ActiveRuntime";

/// What was there before.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(super) struct Saved {
    /// OpenVRX's manifest.
    ours: PathBuf,
    /// The value; `None` when there was none.
    before: Option<Value>,
}

/// A value exactly as it was, which may have been one with variables.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Value {
    kind: u32,
    data: Vec<u8>,
    /// The same for people who look into the file.
    text: String,
}

/// Where the default is: the registry's part for the whole PC.
pub(super) type Place = Root;

/// The one of this PC.
pub(super) fn of_this_pc() -> Option<Place> {
    Some(Root::LocalMachine)
}

/// The default runtime's manifest.
pub(super) fn present(machine: &Root, key: &str) -> Option<PathBuf> {
    machine.read_text(key, VALUE).map(PathBuf::from)
}

fn read(machine: &Root) -> Result<Option<RegistryValue>, DefaultError> {
    machine.read(KEY, VALUE).map_err(io_error("The default OpenXR runtime can't be read"))
}

fn path_of(value: &RegistryValue) -> Option<PathBuf> {
    value.text().map(PathBuf::from)
}

/// What to save, or `None` when there is nothing to do.
pub(super) fn plan(machine: &Root, ours: &Path, earlier: Option<&Saved>) -> Result<Option<Saved>, DefaultError> {
    let present = read(machine)?;
    let path = present.as_ref().and_then(path_of);
    let is = |other: &Path| path.as_deref().is_some_and(|path| same_path(path, other));
    if is(ours) {
        return Ok(None);
    }
    let before = match earlier.filter(|saved| is(&saved.ours)) {
        // OpenVRX was in another folder before an update.
        Some(saved) => saved.before.clone(),
        None => present.map(|value| Value {
            text: path_of(&value).unwrap_or_default().to_string_lossy().into_owned(),
            kind: value.kind,
            data: value.data,
        }),
    };
    Ok(Some(Saved { ours: ours.to_owned(), before }))
}

/// Make our manifest the default.
pub(super) fn write(machine: &Root, saved: &Saved) -> Result<(), DefaultError> {
    machine.write(KEY, VALUE, &RegistryValue::string(saved.ours.as_os_str())).map_err(refused)
}

/// Put back what was there.
pub(super) fn restore(machine: &Root, saved: &Saved) -> Result<Restored, DefaultError> {
    let present = read(machine)?.as_ref().and_then(path_of);
    if present.is_none_or(|path| !same_path(&path, &saved.ours)) {
        return Ok(Restored::ChangedByOthers);
    }
    match &saved.before {
        Some(Value { kind, data, .. }) => machine.write(KEY, VALUE, &RegistryValue { kind: *kind, data: data.clone() }).map_err(refused)?,
        None => {
            machine.delete(KEY, VALUE).map_err(refused)?;
            // Writing the value may have made the key as well.  An empty one
            // says nothing, so it doesn't matter whose it was.
            if let Err(error) = machine.delete_empty_key(KEY) {
                tracing::debug!(%error, "an empty key stays in the registry");
            }
        }
    }
    Ok(Restored::AsItWas)
}

fn refused(error: std::io::Error) -> DefaultError {
    if error.kind() == std::io::ErrorKind::PermissionDenied {
        DefaultError::NeedsAdministrator
    } else {
        io_error("The registry can't be changed")(error)
    }
}
