//! The registry: reading for everybody, changing only for [`crate::defaults`].

use std::ffi::{OsStr, OsString};
use std::io;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::ptr::{null, null_mut};

use windows_sys::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_MORE_DATA, ERROR_SUCCESS};
use windows_sys::Win32::System::Registry::{
    RegCloseKey, RegCreateKeyExW, RegDeleteKeyExW, RegDeleteValueW, RegOpenKeyExW, RegQueryInfoKeyW, RegQueryValueExW, RegSetValueExW, HKEY,
    HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_QUERY_VALUE, KEY_READ, KEY_SET_VALUE, KEY_WOW64_64KEY, REG_DWORD, REG_EXPAND_SZ,
    REG_OPTION_NON_VOLATILE, REG_SZ,
};

use super::{expand_variables, wide};

/// A value of the registry, exactly as it is stored.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RegistryValue {
    /// Its type (`REG_SZ` is 1, `REG_EXPAND_SZ` 2, `REG_DWORD` 4).
    pub kind: u32,
    /// Its bytes.
    pub data: Vec<u8>,
}

impl RegistryValue {
    /// A string.
    pub fn string(text: &OsStr) -> Self {
        Self { kind: REG_SZ, data: text.encode_wide().chain(Some(0)).flat_map(u16::to_le_bytes).collect() }
    }

    /// The text of a string, with variables like `%ProgramFiles%` filled in
    /// when it is of the type that has them.  `None` for other types and for
    /// an empty string.
    pub fn text(&self) -> Option<OsString> {
        if !matches!(self.kind, REG_SZ | REG_EXPAND_SZ) {
            return None;
        }
        // The zero at the end may be missing, and there may be more of them.
        let units: Vec<u16> = self.data.chunks_exact(2).map(|unit| u16::from_le_bytes([unit[0], unit[1]])).take_while(|&unit| unit != 0).collect();
        if units.is_empty() {
            return None;
        }
        let text = OsString::from_wide(&units);
        Some(if self.kind == REG_EXPAND_SZ { expand_variables(&text) } else { text })
    }

    /// The value of a number of four bytes.
    pub fn number(&self) -> Option<u32> {
        match (self.kind, self.data.as_slice()) {
            (REG_DWORD, &[a, b, c, d]) => Some(u32::from_le_bytes([a, b, c, d])),
            _ => None,
        }
    }
}

/// An open key.
#[derive(Debug)]
pub(crate) struct Key(HKEY);

// SAFETY: any thread may use and close the handle of a key.
unsafe impl Send for Key {}
// SAFETY: as above; Windows takes care of calls at the same time.
unsafe impl Sync for Key {}

impl Drop for Key {
    fn drop(&mut self) {
        // SAFETY: this handle was opened by this file and is closed only here.
        unsafe { RegCloseKey(self.0) };
    }
}

/// Where the path of a key starts.
#[derive(Debug)]
pub(crate) enum Root {
    /// `HKEY_CURRENT_USER`.
    CurrentUser,
    /// `HKEY_LOCAL_MACHINE`.
    LocalMachine,
    /// A key that is already open: the tests have a registry file of their own.
    #[cfg(test)]
    Open(Key),
    /// One that refuses every change, as `HKEY_LOCAL_MACHINE` does to
    /// everybody but administrators.
    #[cfg(test)]
    ReadOnly(Key),
}

fn check(status: u32) -> io::Result<()> {
    if status == ERROR_SUCCESS {
        Ok(())
    } else {
        Err(io::Error::from_raw_os_error(status as i32))
    }
}

impl Root {
    fn handle(&self) -> HKEY {
        match self {
            Root::CurrentUser => HKEY_CURRENT_USER,
            Root::LocalMachine => HKEY_LOCAL_MACHINE,
            #[cfg(test)]
            Root::Open(key) | Root::ReadOnly(key) => key.0,
        }
    }

    /// Open a key; `None` when it doesn't exist.
    ///
    /// Always the view of 64-bit programs, so that a path with `WOW6432Node`
    /// means what it says.
    fn open(&self, key: &str, rights: u32) -> io::Result<Option<Key>> {
        let path = wide(OsStr::new(key))?;
        let mut handle: HKEY = null_mut();
        // SAFETY: the path ends with a zero and `handle` outlives the call.
        match unsafe { RegOpenKeyExW(self.handle(), path.as_ptr(), 0, rights | KEY_WOW64_64KEY, &mut handle) } {
            ERROR_FILE_NOT_FOUND => Ok(None),
            status => check(status).map(|()| Some(Key(handle))),
        }
    }

    /// Read a value; `None` when it or its key doesn't exist.
    pub fn read(&self, key: &str, name: &str) -> io::Result<Option<RegistryValue>> {
        let Some(key) = self.open(key, KEY_QUERY_VALUE)? else {
            return Ok(None);
        };
        let name = wide(OsStr::new(name))?;
        let mut data = vec![0u8; 512];
        loop {
            let (mut kind, mut length) = (0, data.len() as u32);
            // SAFETY: `data` has room for `length` bytes; everything else
            // points to locals that outlive the call.
            let status = unsafe { RegQueryValueExW(key.0, name.as_ptr(), null(), &mut kind, data.as_mut_ptr(), &mut length) };
            match status {
                ERROR_FILE_NOT_FOUND => return Ok(None),
                // It is larger, or has become larger since the last try.
                ERROR_MORE_DATA => data.resize((length as usize).max(data.len() * 2), 0),
                status => {
                    check(status)?;
                    data.truncate(length as usize);
                    return Ok(Some(RegistryValue { kind, data }));
                }
            }
        }
    }

    #[cfg(test)]
    fn may_change(&self) -> io::Result<()> {
        check(if matches!(self, Root::ReadOnly(_)) { windows_sys::Win32::Foundation::ERROR_ACCESS_DENIED } else { ERROR_SUCCESS })
    }

    /// Write a value; its key is created when it doesn't exist.
    pub fn write(&self, key: &str, name: &str, value: &RegistryValue) -> io::Result<()> {
        #[cfg(test)]
        self.may_change()?;
        let (path, name) = (wide(OsStr::new(key))?, wide(OsStr::new(name))?);
        let mut handle: HKEY = null_mut();
        // SAFETY: the path ends with a zero and `handle` outlives the call.
        check(unsafe {
            RegCreateKeyExW(
                self.handle(),
                path.as_ptr(),
                0,
                null(),
                REG_OPTION_NON_VOLATILE,
                KEY_SET_VALUE | KEY_WOW64_64KEY,
                null(),
                &mut handle,
                null_mut(),
            )
        })?;
        let key = Key(handle);
        let length = u32::try_from(value.data.len()).map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))?;
        // Windows looks behind a string that doesn't end with a zero, and
        // stores one that happens to be there along with it.  This isn't one.
        let data = [&value.data[..], &[0xFF; 2]].concat();
        // SAFETY: `data` has more than `length` bytes and the name ends with a zero.
        check(unsafe { RegSetValueExW(key.0, name.as_ptr(), 0, value.kind, data.as_ptr(), length) })
    }

    /// Remove a value; fine when there is none.
    pub fn delete(&self, key: &str, name: &str) -> io::Result<()> {
        #[cfg(test)]
        self.may_change()?;
        let Some(key) = self.open(key, KEY_SET_VALUE)? else {
            return Ok(());
        };
        let name = wide(OsStr::new(name))?;
        // SAFETY: the name ends with a zero.
        match unsafe { RegDeleteValueW(key.0, name.as_ptr()) } {
            ERROR_FILE_NOT_FOUND => Ok(()),
            status => check(status),
        }
    }

    /// Remove a key that has neither values nor keys below it, and leave it
    /// alone when it has.
    pub fn delete_empty_key(&self, path: &str) -> io::Result<()> {
        let Some(key) = self.open(path, KEY_READ)? else {
            return Ok(());
        };
        let (mut keys, mut values) = (0, 0);
        // SAFETY: the counters outlive the call, and everything else may be null.
        check(unsafe {
            RegQueryInfoKeyW(
                key.0,
                null_mut(),
                null_mut(),
                null(),
                &mut keys,
                null_mut(),
                null_mut(),
                &mut values,
                null_mut(),
                null_mut(),
                null_mut(),
                null_mut(),
            )
        })?;
        drop(key);
        if keys != 0 || values != 0 {
            return Ok(());
        }
        let path = wide(OsStr::new(path))?;
        // SAFETY: the path ends with a zero.
        check(unsafe { RegDeleteKeyExW(self.handle(), path.as_ptr(), KEY_WOW64_64KEY, 0) })
    }

    /// Read a string; `None` when it is missing, empty or of another type.
    pub fn read_text(&self, key: &str, name: &str) -> Option<OsString> {
        match self.read(key, name) {
            Ok(value) => value?.text(),
            Err(error) => {
                tracing::debug!(key, name, %error, "a registry value can't be read");
                None
            }
        }
    }
}

#[cfg(test)]
impl Root {
    /// The same one for somebody who may only read it.
    pub fn read_only(&self) -> io::Result<Root> {
        Ok(Root::ReadOnly(self.open("", KEY_READ)?.ok_or(io::ErrorKind::NotFound)?))
    }
}

/// A registry in a file of its own, which nobody but the caller can see.
#[cfg(test)]
pub(crate) fn private_registry(file: &std::path::Path) -> io::Result<Root> {
    use windows_sys::Win32::System::Registry::{RegLoadAppKeyW, KEY_ALL_ACCESS, REG_PROCESS_APPKEY};

    let path = wide(file.as_os_str())?;
    let mut handle: HKEY = null_mut();
    // SAFETY: the path ends with a zero and `handle` outlives the call.
    check(unsafe { RegLoadAppKeyW(path.as_ptr(), &mut handle, KEY_ALL_ACCESS, REG_PROCESS_APPKEY, 0) })?;
    Ok(Root::Open(Key(handle)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::TempFolder;

    #[test]
    fn values_are_written_read_and_removed_exactly() {
        let folder = TempFolder::new("registry");
        let root = private_registry(&folder.path().join("own.dat")).unwrap();
        let key = r"SOFTWARE\Khronos\OpenXR\1";
        assert_eq!(root.read(key, "ActiveRuntime").unwrap(), None);
        root.delete(key, "ActiveRuntime").unwrap();

        let text = RegistryValue::string(OsStr::new(r"C:\Ünï\runtime.json"));
        root.write(key, "ActiveRuntime", &text).unwrap();
        assert_eq!(root.read(key, "ActiveRuntime").unwrap(), Some(text));
        assert_eq!(root.read_text(key, "activeruntime").unwrap(), r"C:\Ünï\runtime.json");

        // Neither a missing zero at the end nor a size beyond the first try matters.
        let odd = RegistryValue { kind: REG_EXPAND_SZ, data: b"a\0b\0".to_vec() };
        let long = RegistryValue { kind: 3, data: vec![7; 5000] };
        root.write(key, "odd", &odd).unwrap();
        root.write(key, "long", &long).unwrap();
        assert_eq!(root.read(key, "odd").unwrap(), Some(odd));
        assert_eq!(root.read(key, "long").unwrap(), Some(long));

        root.delete_empty_key(key).unwrap();
        assert!(root.read(key, "odd").unwrap().is_some(), "a key with values was removed");
        for name in ["ActiveRuntime", "odd", "long"] {
            root.delete(key, name).unwrap();
        }
        root.delete_empty_key(r"SOFTWARE\Khronos\OpenXR").unwrap();
        assert!(root.open(key, KEY_QUERY_VALUE).unwrap().is_some(), "a key with keys below it was removed");
        root.delete_empty_key(key).unwrap();
        assert!(root.open(key, KEY_QUERY_VALUE).unwrap().is_none());
        root.delete_empty_key(key).unwrap();
    }

    #[test]
    fn texts_and_numbers_are_told_apart() {
        let string = RegistryValue::string(OsStr::new("abc"));
        assert_eq!(string.data, b"a\0b\0c\0\0\0");
        assert_eq!(string.text().unwrap(), "abc");
        assert_eq!(string.number(), None);
        let root = std::env::var_os("SystemRoot").unwrap();
        let expand = RegistryValue { kind: REG_EXPAND_SZ, ..RegistryValue::string(OsStr::new(r"%SystemRoot%\x")) };
        assert_eq!(expand.text().unwrap(), std::path::Path::new(&root).join("x").as_os_str());
        // Only one of the two types has variables.
        assert_eq!(RegistryValue::string(OsStr::new(r"%SystemRoot%\x")).text().unwrap(), r"%SystemRoot%\x");
        assert_eq!(RegistryValue::string(OsStr::new("")).text(), None);
        let number = RegistryValue { kind: REG_DWORD, data: vec![1, 1, 0, 0] };
        assert_eq!((number.number(), number.text()), (Some(257), None));
        assert_eq!(RegistryValue { kind: REG_DWORD, data: vec![1] }.number(), None);
    }

    #[test]
    fn windows_own_registry_can_be_read() {
        let key = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion";
        assert!(Root::LocalMachine.read_text(key, "ProductName").is_some());
        assert_eq!(Root::CurrentUser.read_text(r"Software\OpenVRX\No such key", "nothing"), None);
    }
}
