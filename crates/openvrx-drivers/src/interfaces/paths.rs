//! `IVRPaths`, in two versions: values filed under a name.
//!
//! The `lighthouse` driver describes its stream of motion samples this way:
//! it files where the sensor sits and how to correct it under the block queue
//! the samples go into, without asking whether this interface exists.  It
//! also keeps some values of its own under its property container.  The
//! driver of Windows Mixed Reality headsets (Oasis) uses version 1.
//!
//! Two values of nobody in particular are SteamVR's server's business, for
//! Steam Link's driver (`vrlink`): it files how a headset can reach it under
//! `/steam/vr_connection_ready`, which the server hands to the Steam client
//! ([`HostEvent::SteamLinkReady`]), and reads whether Steam runs from
//! `/steam/is_running`, which the server keeps up to date.

use std::collections::HashMap;
use std::ffi::c_char;
use std::mem::offset_of;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};

use openvrx_core::device::DeviceId;
use openvrx_core::properties::PropertyValue;

use super::properties::{self, answer, value, Container};
use super::{block_queue, give, give_text, serve, text, Call};
use crate::openvr::host_side::{PathsVtable, This};
use crate::openvr::numbers::{container, property_error};
use crate::openvr::{PathRead, PathWrite, PropertyWrite};
use crate::status::HostEvent;
use crate::sync::lock;

/// Where Steam Link's driver files how a headset can reach it.
const CONNECTION_READY: &str = "/steam/vr_connection_ready";
/// Whether the Steam client runs, as SteamVR's server tells drivers.
const STEAM_RUNS: &str = "/steam/is_running";

pub(super) static TABLE_002: PathsVtable = PathsVtable {
    read_path_batch: read_path_batch::<2>,
    write_path_batch: write_path_batch::<2>,
    string_to_handle: string_to_handle::<2>,
    handle_to_string: handle_to_string::<2>,
};

pub(super) static TABLE_001: PathsVtable = PathsVtable {
    read_path_batch: read_path_batch::<1>,
    write_path_batch: write_path_batch::<1>,
    string_to_handle: string_to_handle::<1>,
    handle_to_string: handle_to_string::<1>,
};

/// A function's name with its version, which keeps the versions apart; see
/// [`serve`].
macro_rules! name {
    ($version:ident, $function:literal) => {
        if $version == 1 {
            concat!("IVRPaths_001::", $function)
        } else {
            concat!("IVRPaths_002::", $function)
        }
    };
}

/// How far apart the entries of a batch to write are.  In version 1 they end
/// where the two flags of version 2 begin.
const fn entry_size(version: u32) -> usize {
    if version == 1 {
        offset_of!(PathWrite, post_events)
    } else {
        size_of::<PathWrite>()
    }
}

const _: () = assert!(entry_size(1) == 48 && entry_size(2) == 56);

/// Most paths of all drivers together.  They are never forgotten.
const MOST_PATHS: usize = 65_536;

/// The paths drivers used so far.  A path's handle is its place here, and the
/// first is 1.
#[derive(Default)]
struct Paths {
    names: Vec<Arc<str>>,
    handles: HashMap<Arc<str>, u64>,
}

fn paths() -> MutexGuard<'static, Paths> {
    static PATHS: OnceLock<Mutex<Paths>> = OnceLock::new();
    lock(PATHS.get_or_init(Mutex::default))
}

impl Paths {
    /// The handle of a path.  As in SteamVR, upper and lower case are the
    /// same.
    fn handle(&mut self, name: &str) -> Result<u64, i32> {
        if name.is_empty() {
            return Err(property_error::INVALID_OPERATION);
        }
        let name = name.to_ascii_lowercase();
        if let Some(handle) = self.handles.get(name.as_str()) {
            return Ok(*handle);
        }
        if self.names.len() >= MOST_PATHS {
            return Err(property_error::OUT_OF_MEMORY);
        }
        let name: Arc<str> = name.into();
        self.names.push(Arc::clone(&name));
        let handle = self.names.len() as u64;
        self.handles.insert(name, handle);
        Ok(handle)
    }

    fn name(&self, handle: u64) -> Option<Arc<str>> {
        let place = usize::try_from(handle).ok()?.checked_sub(1)?;
        self.names.get(place).cloned()
    }
}

/// What values can belong to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum Root {
    /// The block queue with this handle or, if there is a number, one of its
    /// blocks.
    Queue(u64, Option<u32>),
    /// The driver with this number.
    Driver(usize),
    /// A device.  Not its index, which another one may get later.
    Device(DeviceId),
    /// Nobody in particular.
    Common,
}

/// The values that the drivers of one host filed, by what they belong to and
/// by the handle of their path.
#[derive(Debug, Default)]
pub(crate) struct PathValues(Mutex<HashMap<(Root, u64), PropertyValue>>);

impl PathValues {
    fn get(&self, root: Root, path: u64) -> Option<PropertyValue> {
        lock(&self.0).get(&(root, path)).cloned()
    }

    /// The whole number a driver filed under a path, if it did.
    pub(super) fn number(&self, root: Root, name: &str) -> Option<i64> {
        let path = paths().handle(name).ok()?;
        let value = self.get(root, path)?;
        value.as_int32().map(i64::from).or_else(|| value.as_uint64().and_then(|number| i64::try_from(number).ok()))
    }

    /// The number with a fraction a driver filed under a path, if it did.
    pub(super) fn fraction(&self, root: Root, name: &str) -> Option<f32> {
        let path = paths().handle(name).ok()?;
        self.get(root, path)?.as_float()
    }

    /// What a driver would do, for the tests of others.
    #[cfg(test)]
    pub(super) fn file(&self, root: Root, name: &str, value: PropertyValue) {
        let path = paths().handle(name).unwrap();
        self.set(root, path, Some(value));
    }

    /// Change a value, or forget it.  Returns whether it was another one
    /// before.
    fn set(&self, root: Root, path: u64, value: Option<PropertyValue>) -> bool {
        let mut values = lock(&self.0);
        match value {
            Some(value) if values.get(&(root, path)) == Some(&value) => false,
            Some(value) => {
                values.insert((root, path), value);
                true
            }
            None => values.remove(&(root, path)).is_some(),
        }
    }

    /// Forget all values of what is gone.
    pub fn forget(&self, gone: impl Fn(&Root) -> bool) {
        lock(&self.0).retain(|(root, _), _| !gone(root));
    }
}

/// What a driver means by a handle.  Says so if it's nothing.
fn find_root(call: &Call, handle: u64) -> Option<Root> {
    if handle == container::COMMON_PATHS {
        return Some(Root::Common);
    }
    let root = block_queue::find(handle).or_else(|| match properties::find(call, handle)? {
        Container::Device(entry, _) => Some(Root::Device(entry.id())),
        Container::Driver(driver) => Some(Root::Driver(driver.number)),
    });
    if root.is_none() {
        call.complain(|| format!("there is nothing with the handle {handle:#x}"));
    }
    root
}

/// The path an entry is about: the one with this handle or, if that is 0,
/// the one `name` spells out.
///
/// # Safety
/// `name` must hold a text or null if `handle` is 0.
unsafe fn find_path(handle: u64, name: *const *const c_char) -> Result<u64, i32> {
    if handle != 0 {
        return if paths().name(handle).is_some() { Ok(handle) } else { Err(property_error::UNKNOWN_PROPERTY) };
    }
    text(*name).map_or(Err(property_error::INVALID_OPERATION), |name| paths().handle(&name))
}

// SAFETY, for the functions below: the driver says how many entries there
// are, and fills in those fields of them that go with what it wants.  Only
// these are read, as raw memory.

unsafe extern "system" fn read_path_batch<const VERSION: u32>(this: This, root: u64, batch: *mut PathRead, count: u32) -> i32 {
    serve(this, name!(VERSION, "ReadPathBatch"), property_error::INVALID_OPERATION, |call| {
        if count > 0 && batch.is_null() {
            return property_error::INVALID_OPERATION;
        }
        let root = find_root(call, root).ok_or(property_error::INVALID_CONTAINER);
        for place in 0..count as usize {
            let entry = batch.add(place);
            let (tag, size, error) = match root.and_then(|root| Ok((root, find_path((*entry).path, &raw const (*entry).name)?))) {
                Ok((root, path)) => answer(known(call, root, path), (*entry).buffer, (*entry).buffer_size),
                Err(error) => (0, 0, error),
            };
            (*entry).tag = tag;
            (*entry).required_size = size;
            (*entry).error = error;
        }
        root.err().unwrap_or(property_error::SUCCESS)
    })
}

unsafe extern "system" fn write_path_batch<const VERSION: u32>(this: This, root: u64, batch: *mut PathWrite, count: u32) -> i32 {
    serve(this, name!(VERSION, "WritePathBatch"), property_error::INVALID_OPERATION, |call| {
        if count > 0 && batch.is_null() {
            return property_error::INVALID_OPERATION;
        }
        let root = find_root(call, root).ok_or(property_error::INVALID_CONTAINER);
        for place in 0..count as usize {
            let entry = batch.byte_add(place * entry_size(VERSION));
            let changed = root.and_then(|root| change(call, root, entry));
            if VERSION > 1 {
                (*entry).value_changed = u8::from(changed == Ok(true));
            }
            (*entry).error = changed.err().unwrap_or(property_error::SUCCESS);
        }
        root.err().unwrap_or(property_error::SUCCESS)
    })
}

/// Make the change an entry asks for.  Returns whether the value was another
/// one before.  Nobody has to be told about it, as `post_events` may ask:
/// only drivers get at these values.
///
/// # Safety
/// The entry must be filled in as far as the change needs it.
unsafe fn change(call: &Call, root: Root, entry: *const PathWrite) -> Result<bool, i32> {
    let path = find_path((*entry).path, &raw const (*entry).name)?;
    let change = PropertyWrite {
        property: 0,
        write_type: (*entry).write_type,
        set_error: (*entry).set_error,
        buffer: (*entry).buffer,
        buffer_size: (*entry).buffer_size,
        tag: (*entry).tag,
        error: 0,
    };
    let value = value(call, &change, || format!("`{}`", paths().name(path).unwrap_or_default()))?;
    let connection = value.as_ref().and_then(PropertyValue::as_str).map(str::to_owned);
    let changed = call.shared.path_values.set(root, path, value);
    if changed && root == Root::Common && paths().name(path).as_deref() == Some(CONNECTION_READY) {
        if let Some(connection) = connection.filter(|text| !text.is_empty()) {
            // The text holds the key of the connection: only its length is
            // logged.
            tracing::info!(driver = call.driver.name(), length = connection.len(), "Steam Link's driver is ready for a headset; Steam is told");
            call.shared.report(HostEvent::SteamLinkReady { driver: call.driver.name().to_owned(), connection });
        }
    }
    Ok(changed)
}

/// The value under a path: what a driver filed, or for `/steam/is_running`
/// whether the Steam client runs right now.
fn known(call: &Call, root: Root, path: u64) -> Option<PropertyValue> {
    let filed = call.shared.path_values.get(root, path);
    if filed.is_some() || root != Root::Common || paths().name(path).as_deref() != Some(STEAM_RUNS) {
        return filed;
    }
    let runs = crate::system::program_runs(crate::system::STEAM_CLIENT).unwrap_or_else(|error| {
        call.complain(|| format!("it can't be told whether Steam runs ({error}); it counts as not running"));
        false
    });
    call.driver.first_call("IVRPaths::ReadPathBatch /steam/is_running", || format!("Steam runs: {runs}"));
    Some(PropertyValue::bool(runs))
}

unsafe extern "system" fn string_to_handle<const VERSION: u32>(this: This, handle: *mut u64, name: *const c_char) -> i32 {
    give(handle, 0);
    serve(this, name!(VERSION, "StringToHandle"), property_error::INVALID_OPERATION, |call| {
        let name = text(name).unwrap_or_default();
        let found = paths().handle(&name);
        match found {
            Ok(number) => {
                give(handle, number);
                property_error::SUCCESS
            }
            Err(error) => {
                call.complain(|| format!("there can be no path `{name}` (error {error})"));
                error
            }
        }
    })
}

unsafe extern "system" fn handle_to_string<const VERSION: u32>(
    this: This,
    handle: u64,
    buffer: *mut c_char,
    size: u32,
    used: *mut u32,
) -> i32 {
    give(used, 0);
    serve(this, name!(VERSION, "HandleToString"), property_error::INVALID_OPERATION, |_| {
        let Some(name) = paths().name(handle) else {
            give_text("", buffer, size);
            return property_error::INVALID_OPERATION;
        };
        let needed = give_text(&name, buffer, size);
        give(used, needed);
        if needed <= size {
            property_error::SUCCESS
        } else {
            property_error::BUFFER_TOO_SMALL
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_path_keeps_its_handle() {
        let mut paths = Paths::default();
        let one = paths.handle("/lighthouse/imu_to_head").unwrap();
        let other = paths.handle("/lighthouse/gyro_bias").unwrap();
        assert_ne!(one, other);
        assert_ne!(one, 0, "that stands for no path");
        assert_eq!(paths.handle("/Lighthouse/IMU_to_head"), Ok(one));
        assert_eq!(paths.name(one).as_deref(), Some("/lighthouse/imu_to_head"));
        for wrong in [0, 3, u64::MAX] {
            assert_eq!(paths.name(wrong), None);
        }
        assert_eq!(paths.handle(""), Err(property_error::INVALID_OPERATION));
    }

    #[test]
    fn there_is_an_end_to_new_paths() {
        let mut paths = Paths::default();
        for number in 0..MOST_PATHS {
            paths.handle(&format!("/{number}")).unwrap();
        }
        assert_eq!(paths.handle("/one/more"), Err(property_error::OUT_OF_MEMORY));
        assert_eq!(paths.handle("/0"), Ok(1));
    }

    #[test]
    fn values_go_with_what_they_belong_to() {
        let values = PathValues::default();
        let (queue, block) = (Root::Queue(5, None), Root::Queue(5, Some(0)));
        let others = [Root::Queue(6, None), Root::Driver(5), Root::Device(DeviceId(5)), Root::Common];
        let number = |number| Some(PropertyValue::int32(number));
        assert!(values.set(queue, 7, number(1)));
        assert!(!values.set(queue, 7, number(1)), "nothing new");
        assert!(values.set(queue, 7, number(2)) && values.set(block, 7, number(3)));
        for (count, root) in others.into_iter().enumerate() {
            assert_eq!(values.get(root, 7), None);
            values.set(root, 7, number(count as i32));
        }
        assert_eq!((values.get(queue, 7), values.get(block, 7), values.get(queue, 8)), (number(2), number(3), None));

        assert!(values.set(block, 7, None));
        assert!(!values.set(block, 7, None), "it was gone already");
        values.set(block, 7, number(3));
        values.forget(|root| matches!(root, Root::Queue(5, _)));
        assert_eq!((values.get(queue, 7), values.get(block, 7)), (None, None));
        for (count, root) in others.into_iter().enumerate() {
            assert_eq!(values.get(root, 7), number(count as i32));
        }
    }
}
