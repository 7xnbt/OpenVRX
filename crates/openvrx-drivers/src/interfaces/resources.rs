//! `IVRResources`: files that belong to SteamVR or to a driver.
//!
//! A name such as `{htc}/icons/headset.png` is a file among the resources of
//! the driver `htc`; one without braces is among those of SteamVR.  A second
//! name is the folder for that kind of file, such as `rendermodels`.

use std::ffi::c_char;
use std::path::PathBuf;

use super::{give_text, serve, text, Call};
use crate::driver::Shared;
use crate::openvr::host_side::{ResourcesVtable, This};

pub(super) static TABLE: ResourcesVtable = ResourcesVtable { load_shared_resource, get_resource_full_path };

/// Largest file that is handed over.
const LARGEST: u64 = 64 * 1024 * 1024;

/// Where a resource is.  `None` if there is no such driver, or no SteamVR.
fn find(call: &Call, name: &str, kind: &str) -> Option<PathBuf> {
    resource_path(call.shared, name, kind)
}

/// Where the resource `name` of the kind `kind` (a folder such as
/// `rendermodels`, or nothing) is.  `None` if there is no such driver, or
/// no SteamVR.
pub(crate) fn resource_path(shared: &Shared, name: &str, kind: &str) -> Option<PathBuf> {
    let named = name.strip_prefix('{').and_then(|rest| rest.split_once('}'));
    let (mut path, rest) = match named {
        Some((driver, rest)) => (shared.driver(driver)?.installed.resources(), rest),
        None => (shared.places.steamvr.as_ref()?.join("resources"), name),
    };
    for part in [kind, rest] {
        path.extend(part.split(['/', '\\']).filter(|part| !part.is_empty()));
    }
    Some(path)
}

unsafe extern "system" fn load_shared_resource(this: This, name: *const c_char, buffer: *mut c_char, size: u32) -> u32 {
    serve(this, "IVRResources::LoadSharedResource", 0, |call| {
        // SAFETY: the driver passes a text or null.
        let name = unsafe { text(name) }.unwrap_or_default();
        let Some(path) = find(call, &name, "") else {
            call.complain(|| format!("there is nobody `{name}` could belong to"));
            return 0;
        };
        let contents = match std::fs::metadata(&path) {
            Ok(file) if file.len() > LARGEST => Err(format!("{} is too large", path.display())),
            _ => std::fs::read(&path).map_err(|error| format!("{} can't be read: {error}", path.display())),
        };
        let contents = match contents {
            Ok(contents) => contents,
            Err(problem) => {
                call.complain(|| problem);
                return 0;
            }
        };
        let needed = contents.len() as u32;
        if !buffer.is_null() && needed <= size {
            // SAFETY: the driver says that this much room is there.
            unsafe { std::ptr::copy_nonoverlapping(contents.as_ptr().cast(), buffer, contents.len()) };
        }
        needed
    })
}

unsafe extern "system" fn get_resource_full_path(
    this: This,
    name: *const c_char,
    kind: *const c_char,
    buffer: *mut c_char,
    size: u32,
) -> u32 {
    serve(this, "IVRResources::GetResourceFullPath", 0, |call| {
        // SAFETY: the driver passes texts or null, and says how large its
        // buffer is.
        let (name, kind) = unsafe { (text(name).unwrap_or_default(), text(kind).unwrap_or_default()) };
        let path = find(call, &name, &kind);
        if path.is_none() {
            call.complain(|| format!("there is nobody `{name}` could belong to"));
        }
        let needed = unsafe { give_text(path.as_ref().map_or("", |path| path.to_str().unwrap_or("")), buffer, size) };
        if path.is_some() {
            needed
        } else {
            0
        }
    })
}
