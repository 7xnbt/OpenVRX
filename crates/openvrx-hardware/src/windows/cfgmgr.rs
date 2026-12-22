//! Windows' configuration manager: which devices there are, and what is known
//! about each.

use std::io;
use std::ptr::{null, null_mut};

use windows_sys::Win32::Devices::DeviceAndDriverInstallation::{
    CM_Get_DevNode_PropertyW, CM_Get_DevNode_Status, CM_Get_Device_ID_ListW, CM_Get_Device_ID_List_SizeW, CM_Get_Device_Interface_PropertyW,
    CM_Get_Parent, CM_Locate_DevNodeW, CM_MapCrToWin32Err, CM_Open_DevNode_Key, RegDisposition_OpenExisting, CM_GETIDLIST_FILTER_ENUMERATOR,
    CM_GETIDLIST_FILTER_PRESENT, CM_LOCATE_DEVNODE_NORMAL, CM_REGISTRY_HARDWARE, CONFIGRET, CR_BUFFER_SMALL, CR_SUCCESS, DN_HAS_PROBLEM,
};
use windows_sys::Win32::Devices::Properties::{
    DEVPKEY_Device_InstanceId, DEVPROPKEY, DEVPROPTYPE, DEVPROP_TYPE_GUID, DEVPROP_TYPE_STRING, DEVPROP_TYPE_STRING_LIST,
};
use windows_sys::Win32::Foundation::{ERROR_GEN_FAILURE, ERROR_MORE_DATA, ERROR_SUCCESS};
use windows_sys::Win32::System::Registry::{RegCloseKey, RegQueryValueExW, HKEY, KEY_QUERY_VALUE, REG_BINARY};

/// Text as Windows wants it, with a zero at the end.
pub(super) fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

/// Text from Windows, up to the first zero.
pub(super) fn text(wide: &[u16]) -> String {
    let end = wide.iter().position(|&unit| unit == 0).unwrap_or(wide.len());
    String::from_utf16_lossy(&wide[..end])
}

/// Texts from Windows, each with a zero at the end.
fn texts(wide: &[u16]) -> Vec<String> {
    wide.split(|&unit| unit == 0).filter(|text| !text.is_empty()).map(String::from_utf16_lossy).collect()
}

fn error(result: CONFIGRET) -> io::Error {
    // SAFETY: translates one number into another.
    let code = unsafe { CM_MapCrToWin32Err(result, ERROR_GEN_FAILURE) };
    io::Error::from_raw_os_error(code as i32)
}

/// The instance ids of everything on a bus (`USB`, `HID`) that is there now,
/// with or without a driver.
pub(super) fn present(bus: &str) -> io::Result<Vec<String>> {
    const FILTER: u32 = CM_GETIDLIST_FILTER_ENUMERATOR | CM_GETIDLIST_FILTER_PRESENT;
    let bus = wide(bus);
    // Something can be plugged in between the two calls, so there is a bit more
    // room than asked for, and another try.
    for _ in 0..5 {
        let mut length = 0;
        // SAFETY: `length` is ours and `bus` ends with a zero.
        let result = unsafe { CM_Get_Device_ID_List_SizeW(&mut length, bus.as_ptr(), FILTER) };
        if result != CR_SUCCESS {
            return Err(error(result));
        }
        let mut buffer = vec![0u16; length as usize + 1024];
        // SAFETY: the length given is the buffer's.
        let result = unsafe { CM_Get_Device_ID_ListW(bus.as_ptr(), buffer.as_mut_ptr(), buffer.len() as u32, FILTER) };
        match result {
            CR_SUCCESS => return Ok(texts(&buffer)),
            CR_BUFFER_SMALL => {}
            other => return Err(error(other)),
        }
    }
    Err(error(CR_BUFFER_SMALL))
}

/// The instance id of the device behind an interface, for example a monitor's
/// `\\?\DISPLAY#...`.
pub(super) fn instance_of_interface(path: &str) -> Option<String> {
    let path = wide(path);
    let read = |kind: &mut DEVPROPTYPE, buffer: *mut u8, size: &mut u32| {
        // SAFETY: `path` ends with a zero, and `size` is the size of `buffer`.
        unsafe { CM_Get_Device_Interface_PropertyW(path.as_ptr(), &DEVPKEY_Device_InstanceId, kind, buffer, size, 0) }
    };
    match property(read)? {
        Property::Text(instance) => Some(instance),
        _ => None,
    }
}

/// The value of a property.
enum Property {
    Text(String),
    Texts(Vec<String>),
    Guid(u128),
}

/// Read a property with a call that takes a buffer. `None` when the device
/// doesn't have it.
fn property(read: impl Fn(&mut DEVPROPTYPE, *mut u8, &mut u32) -> CONFIGRET) -> Option<Property> {
    let mut kind = 0;
    let mut buffer = vec![0u8; 512];
    loop {
        let mut size = buffer.len() as u32;
        match read(&mut kind, buffer.as_mut_ptr(), &mut size) {
            CR_SUCCESS => {
                buffer.truncate(size as usize);
                break;
            }
            // Windows says how much it needs. No property is this long for real.
            CR_BUFFER_SMALL if size as usize > buffer.len() && size < 1 << 20 => buffer.resize(size as usize, 0),
            _ => return None,
        }
    }
    let wide = || -> Vec<u16> { buffer.chunks_exact(2).map(|pair| u16::from_le_bytes([pair[0], pair[1]])).collect() };
    match kind {
        DEVPROP_TYPE_STRING => Some(Property::Text(text(&wide()))),
        DEVPROP_TYPE_STRING_LIST => Some(Property::Texts(texts(&wide()))),
        DEVPROP_TYPE_GUID => {
            // The first three fields are numbers, the last eight bytes are not.
            let bytes: [u8; 16] = buffer.as_slice().try_into().ok()?;
            let first = u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
            let (second, third) = (u16::from_le_bytes([bytes[4], bytes[5]]), u16::from_le_bytes([bytes[6], bytes[7]]));
            let rest = u64::from_be_bytes(bytes[8..].try_into().ok()?);
            Some(Property::Guid(u128::from(first) << 96 | u128::from(second) << 80 | u128::from(third) << 64 | u128::from(rest)))
        }
        _ => None,
    }
}

/// A device in Windows' tree of devices. Nothing has to be given back.
#[derive(Clone, Copy)]
pub(super) struct Node(u32);

impl Node {
    /// `None` when it isn't there (any more).
    pub fn find(instance: &str) -> Option<Self> {
        let instance = wide(instance);
        let mut node = 0;
        // SAFETY: `node` is ours and `instance` ends with a zero.
        let result = unsafe { CM_Locate_DevNodeW(&mut node, instance.as_ptr(), CM_LOCATE_DEVNODE_NORMAL) };
        (result == CR_SUCCESS).then_some(Self(node))
    }

    /// What it's plugged into.
    pub fn parent(self) -> Option<Self> {
        let mut node = 0;
        // SAFETY: `node` is ours. A number of a device that is gone gives an error.
        let result = unsafe { CM_Get_Parent(&mut node, self.0, 0) };
        (result == CR_SUCCESS).then_some(Self(node))
    }

    /// Its instance id.
    pub fn instance(self) -> Option<String> {
        self.text(&DEVPKEY_Device_InstanceId)
    }

    /// A property that is a text.
    pub fn text(self, key: &DEVPROPKEY) -> Option<String> {
        match self.property(key)? {
            Property::Text(text) => Some(text),
            _ => None,
        }
    }

    /// A property that is a list of texts.
    pub fn texts(self, key: &DEVPROPKEY) -> Vec<String> {
        match self.property(key) {
            Some(Property::Texts(texts)) => texts,
            _ => Vec::new(),
        }
    }

    /// A property that is a GUID, as the number its digits make.
    pub fn guid(self, key: &DEVPROPKEY) -> Option<u128> {
        match self.property(key)? {
            Property::Guid(digits) => Some(digits),
            _ => None,
        }
    }

    fn property(self, key: &DEVPROPKEY) -> Option<Property> {
        property(|kind, buffer, size| {
            // SAFETY: `size` is the size of `buffer`.
            unsafe { CM_Get_DevNode_PropertyW(self.0, key, kind, buffer, size, 0) }
        })
    }

    /// The code the Device Manager shows for a device that doesn't work.
    pub fn problem(self) -> Option<u32> {
        let (mut status, mut problem) = (0, 0);
        // SAFETY: both numbers are ours.
        let result = unsafe { CM_Get_DevNode_Status(&mut status, &mut problem, self.0, 0) };
        (result == CR_SUCCESS && status & DN_HAS_PROBLEM != 0).then_some(problem)
    }

    /// The identification data that Windows uses for a monitor, with any
    /// replacement already in place.
    pub fn edid(self) -> Option<Vec<u8>> {
        let mut key: HKEY = null_mut();
        // SAFETY: `key` is ours. The key is only opened, never made.
        let result = unsafe {
            CM_Open_DevNode_Key(self.0, KEY_QUERY_VALUE, 0, RegDisposition_OpenExisting, &mut key, CM_REGISTRY_HARDWARE)
        };
        if result != CR_SUCCESS {
            return None;
        }
        let name = wide("EDID");
        let mut data = vec![0u8; 1024];
        let data = loop {
            let (mut kind, mut size) = (0, data.len() as u32);
            // SAFETY: `size` is the size of `data`, and `name` ends with a zero.
            let result = unsafe { RegQueryValueExW(key, name.as_ptr(), null(), &mut kind, data.as_mut_ptr(), &mut size) };
            match result {
                ERROR_SUCCESS if kind == REG_BINARY => {
                    data.truncate(size as usize);
                    break Some(data);
                }
                ERROR_MORE_DATA if size as usize > data.len() && size < 1 << 16 => data.resize(size as usize, 0),
                _ => break None,
            }
        };
        // SAFETY: `key` was opened above and isn't used after this. Closing a
        // key that is open can't fail in a way that matters.
        unsafe { RegCloseKey(key) };
        data
    }
}
