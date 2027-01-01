//! `IVRProperties`: what drivers say about themselves and their devices.
//!
//! The header's helper functions leave every field they don't use as it
//! happens to be in memory, so a field is only read when it means something,
//! and every field for an answer is filled in.

use std::ffi::{c_char, c_void};
use std::fmt::Display;
use std::sync::Arc;
use std::time::Instant;

use openvrx_core::device::DeviceClass;
use openvrx_core::properties::{id as prop, tag, PropertyValue};
use openvrx_core::registry::DeviceEntry;

use super::{serve, Call};
use crate::device::property_changed;
use crate::driver::Driver;
use crate::ipd;
use crate::status::HostEvent;
use crate::openvr::host_side::{PropertiesVtable, This};
use crate::openvr::numbers::{container, property_error, property_error_name, property_write, MAX_STRING_PROPERTY};
use crate::openvr::{PropertyRead, PropertyWrite};
use crate::sync::{read, write};

pub(super) static TABLE: PropertiesVtable =
    PropertiesVtable { read_property_batch, write_property_batch, get_prop_error_name_from_enum, tracked_device_to_property_container };

/// Largest value that isn't a text.  The largest real ones are meshes of a
/// few kilobytes.
const LARGEST: usize = 1024 * 1024;
/// `Prop_ParentContainer`: where to look for what a container doesn't have.
const PARENT_CONTAINER: u32 = 5151;

/// What properties can belong to.
pub(super) enum Container<'a> {
    Device(Arc<DeviceEntry>, u32),
    Driver(&'a Driver),
}

/// The container with this handle.
pub(super) fn find<'a>(call: &'a Call, handle: u64) -> Option<Container<'a>> {
    match container::owner(handle)? {
        container::Owner::Driver(number) => call.shared.drivers.get(number as usize).map(Container::Driver),
        container::Owner::Device(index) => {
            let entry = call.driver.run()?.context.registry().get_by_index(index)?;
            Some(Container::Device(entry, index))
        }
        container::Owner::DisplayRedirect => call.shared.drivers.iter().filter_map(Driver::run).find_map(|run| {
            let device = run.devices().into_iter().find(|device| device.class == DeviceClass::DisplayRedirect)?;
            Some(Container::Device(Arc::clone(&device.entry), device.index))
        }),
    }
}

impl Container<'_> {
    fn get(&self, property: u32) -> Option<PropertyValue> {
        match self {
            Self::Device(entry, _) => entry.property(property),
            Self::Driver(driver) => read(&driver.properties).get(property).cloned(),
        }
    }

    /// The value of a property here or, if it isn't set, in the container
    /// this one is part of.
    fn look_up(&self, call: &Call, property: u32) -> Option<PropertyValue> {
        self.get(property).or_else(|| {
            let parent = self.get(PARENT_CONTAINER)?.as_uint64()?;
            find(call, parent)?.get(property)
        })
    }

    fn change(&self, call: &Call, property: u32, value: Option<PropertyValue>) {
        match self {
            Self::Device(entry, index) if property == prop::USER_IPD_METERS && *index == ipd::HEADSET => {
                // While the user's IPD stands in, the headset's is kept aside.
                let ((), moved) = call.shared.ipd.headset_writes(value, Instant::now(), |value| publish(call, entry, *index, property, value));
                if let Some(metres) = moved {
                    call.shared.report(HostEvent::HeadsetIpd { metres });
                }
            }
            Self::Device(entry, index) if property == prop::CONTROLLER_TYPE => {
                // A tracker with a role is seen as of the role's kind; the
                // driver's own is kept aside.
                call.shared.roles.driver_writes(call.shared, entry, value, |value| publish(call, entry, *index, property, value));
            }
            Self::Device(entry, index) if property == prop::CONTROLLER_ROLE_HINT => {
                // A controller that fits both hands is seen with the hand it
                // was given; the driver's hint is kept aside.
                call.shared.hands.driver_writes(entry, value, |value| publish(call, entry, *index, property, value));
            }
            Self::Device(entry, index) => publish(call, entry, *index, property, value),
            Self::Driver(driver) => {
                let mut properties = write(&driver.properties);
                match value {
                    Some(value) => properties.set(property, value),
                    None => properties.erase(property),
                };
            }
        }
    }
}

/// Put a device's property into the registry, and tell whoever needs to know.
fn publish(call: &Call, entry: &DeviceEntry, index: u32, property: u32, value: Option<PropertyValue>) {
    let same = entry.with_properties(|properties| properties.get(property) == value.as_ref());
    if same {
        return;
    }
    let Some(run) = call.driver.run() else {
        return;
    };
    match value {
        Some(value) => entry.set_property(property, value, run.context.events()),
        None => entry.erase_property(property, run.context.events()),
    }
    property_changed(call.shared, &run, entry, index, property);
}

unsafe extern "system" fn read_property_batch(this: This, handle: u64, batch: *mut PropertyRead, count: u32) -> i32 {
    serve(this, "IVRProperties::ReadPropertyBatch", property_error::INVALID_OPERATION, |call| {
        if count > 0 && batch.is_null() {
            return property_error::INVALID_OPERATION;
        }
        let container = find(call, handle);
        for place in 0..count as usize {
            // SAFETY: the driver says that there are this many entries.
            // Only fields that a caller fills in are read, as raw memory.
            unsafe {
                let entry = batch.add(place);
                let (tag, size, error) = match &container {
                    Some(container) => answer(container.look_up(call, (*entry).property as u32), (*entry).buffer, (*entry).buffer_size),
                    None => (0, 0, property_error::INVALID_DEVICE),
                };
                (*entry).tag = tag;
                (*entry).required_size = size;
                (*entry).error = error;
            }
        }
        if container.is_some() {
            property_error::SUCCESS
        } else {
            property_error::INVALID_DEVICE
        }
    })
}

/// Hand a value over.  Returns its type, its size, and an error.
///
/// # Safety
/// The buffer must be null or have room for `size` bytes.
pub(super) unsafe fn answer(value: Option<PropertyValue>, buffer: *mut c_void, size: u32) -> (u32, u32, i32) {
    let Some(value) = value else {
        return (0, 0, property_error::UNKNOWN_PROPERTY);
    };
    if value.tag == tag::ERROR {
        let code = value.data.first_chunk::<4>().map_or(property_error::UNKNOWN_PROPERTY, |bytes| i32::from_le_bytes(*bytes));
        return (0, 0, code);
    }
    let needed = value.data.len() as u32;
    if buffer.is_null() || size < needed {
        return (value.tag, needed, property_error::BUFFER_TOO_SMALL);
    }
    std::ptr::copy_nonoverlapping(value.data.as_ptr(), buffer.cast::<u8>(), value.data.len());
    (value.tag, needed, property_error::SUCCESS)
}

unsafe extern "system" fn write_property_batch(this: This, handle: u64, batch: *mut PropertyWrite, count: u32) -> i32 {
    serve(this, "IVRProperties::WritePropertyBatch", property_error::INVALID_OPERATION, |call| {
        if count > 0 && batch.is_null() {
            return property_error::INVALID_OPERATION;
        }
        let container = find(call, handle);
        for place in 0..count as usize {
            // SAFETY: the driver says that there are this many entries.
            // Only fields that a caller fills in are read, as raw memory.
            unsafe {
                let entry = batch.add(place);
                (*entry).error = match &container {
                    Some(container) => match value(call, entry, || format!("property {}", (*entry).property)) {
                        Ok(value) => {
                            container.change(call, (*entry).property as u32, value);
                            property_error::SUCCESS
                        }
                        Err(error) => error,
                    },
                    None => property_error::INVALID_DEVICE,
                };
            }
        }
        if container.is_some() {
            property_error::SUCCESS
        } else {
            property_error::INVALID_DEVICE
        }
    })
}

/// What a property should become; `None` to forget it.  `what` names the
/// property for messages.
///
/// # Safety
/// The entry's type of change, and the fields that go with it, must be
/// filled in.
pub(super) unsafe fn value<D: Display>(
    call: &Call,
    entry: *const PropertyWrite,
    what: impl FnOnce() -> D,
) -> Result<Option<PropertyValue>, i32> {
    match (*entry).write_type {
        property_write::SET => {}
        property_write::ERASE => return Ok(None),
        property_write::SET_ERROR => return Ok(Some(PropertyValue::raw(tag::ERROR, (*entry).set_error.to_le_bytes()))),
        _ => return Err(property_error::INVALID_OPERATION),
    }
    let (kind, buffer, size) = ((*entry).tag, (*entry).buffer, (*entry).buffer_size as usize);
    let is_text = kind == tag::STRING;
    if size > if is_text { MAX_STRING_PROPERTY } else { LARGEST } {
        call.complain(|| format!("a value of {size} bytes for {} is too large", what()));
        return Err(if is_text { property_error::STRING_EXCEEDS_MAXIMUM_LENGTH } else { property_error::OUT_OF_MEMORY });
    }
    if buffer.is_null() && size > 0 {
        return Err(property_error::INVALID_OPERATION);
    }
    let mut data = if size == 0 { Vec::new() } else { std::slice::from_raw_parts(buffer.cast::<u8>(), size).to_vec() };
    // Readers count on the zero at the end.
    if is_text && data.last() != Some(&0) {
        data.push(0);
    }
    Ok(Some(PropertyValue::raw(kind, data)))
}

unsafe extern "system" fn get_prop_error_name_from_enum(this: This, error: i32) -> *const c_char {
    serve(this, "IVRProperties::GetPropErrorNameFromEnum", std::ptr::null(), |_| property_error_name(error).as_ptr())
}

unsafe extern "system" fn tracked_device_to_property_container(this: This, index: u32) -> u64 {
    // Whether there is such a device shows when the container is used.
    serve(this, "IVRProperties::TrackedDeviceToPropertyContainer", 0, |_| container::of_device(index))
}
