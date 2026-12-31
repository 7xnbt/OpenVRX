//! Windows glue: known folders, shortcuts, the Apps & features entry and
//! start at sign-in.  Everything is per user (HKEY_CURRENT_USER and the
//! user's own folders), so no administrator rights are needed.

use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::ptr::{null, null_mut};

use windows_sys::core::{GUID, HRESULT, PCWSTR, PWSTR};
use windows_sys::Win32::Foundation::{CloseHandle, ERROR_FILE_NOT_FOUND, ERROR_SUCCESS, FILETIME, WAIT_TIMEOUT};
use windows_sys::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED};
use windows_sys::Win32::System::LibraryLoader::{SetDefaultDllDirectories, LOAD_LIBRARY_SEARCH_SYSTEM32, LOAD_LIBRARY_SEARCH_USER_DIRS};
use windows_sys::Win32::System::Registry::{
    RegCloseKey, RegCreateKeyExW, RegDeleteKeyValueW, RegDeleteTreeW, RegGetValueW, RegSetValueExW, HKEY, HKEY_CURRENT_USER, KEY_ALL_ACCESS, REG_DWORD, REG_OPTION_NON_VOLATILE, REG_SZ,
    RRF_RT_REG_SZ,
};
use windows_sys::Win32::System::Threading::{
    GetProcessTimes, OpenMutexW, OpenProcess, WaitForSingleObject, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE, SYNCHRONIZATION_SYNCHRONIZE,
};
use windows_sys::Win32::UI::Shell::{SHGetKnownFolderPath, FOLDERID_Desktop, FOLDERID_Programs, FOLDERID_UserProgramFiles};
use windows_sys::Win32::UI::WindowsAndMessaging::{AllowSetForegroundWindow, MessageBoxW, MB_ICONERROR, MB_ICONINFORMATION, MB_OK};

use crate::setup::{self, Installed, Place, System};

const UNINSTALL_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\OpenVRX";
const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const RUN_VALUE: &str = "OpenVRX";
/// Held by OpenVRX's window while it is open (see the app's `platform.rs`).
const APP_WINDOW: &str = r"Local\OpenVRX.ControlCenter.Instance";

const CLSID_SHELL_LINK: GUID = GUID::from_u128(0x00021401_0000_0000_c000_000000000046);
const IID_ISHELL_LINK_W: GUID = GUID::from_u128(0x000214f9_0000_0000_c000_000000000046);
const IID_IPERSIST_FILE: GUID = GUID::from_u128(0x0000010b_0000_0000_c000_000000000046);

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

fn wide_path(p: &Path) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    p.as_os_str().encode_wide().chain(Some(0)).collect()
}

/// The real thing.
pub struct Windows;

/// Load libraries only from Windows' own folder from now on, and from those
/// that a graphics driver adds for itself.  The installer lies among other
/// downloads, and one of them may have the name of a library.
///
/// What this program needs to start is looked for in the same way, see
/// `build.rs` of openvrx.
pub fn only_windows_libraries() {
    // SAFETY: nothing but two flags.
    if unsafe { SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_SYSTEM32 | LOAD_LIBRARY_SEARCH_USER_DIRS) } == 0 {
        crate::log(&format!("libraries may be loaded from the installer's folder: {}", std::io::Error::last_os_error()));
    }
}

/// The default install folder: `%LOCALAPPDATA%\Programs\OpenVRX`.
pub fn default_dir() -> Result<PathBuf, String> {
    known_folder(&FOLDERID_UserProgramFiles, "per-user programs").map(|p| p.join("OpenVRX"))
}

fn known_folder(id: &GUID, what: &str) -> Result<PathBuf, String> {
    let mut out: PWSTR = null_mut();
    // SAFETY: valid GUID; `out` receives a CoTaskMem string that is freed
    // below (also on failure, as the documentation asks).
    let hr = unsafe { SHGetKnownFolderPath(id, 0, null_mut(), &mut out) };
    let path = if hr >= 0 && !out.is_null() {
        // SAFETY: a NUL-terminated UTF-16 string from the shell.
        let len = (0..).take_while(|&i| unsafe { *out.add(i) } != 0).count();
        let units = unsafe { std::slice::from_raw_parts(out, len) };
        Some(PathBuf::from(String::from_utf16_lossy(units)))
    } else {
        None
    };
    // SAFETY: frees the string allocated by SHGetKnownFolderPath (null is fine).
    unsafe { CoTaskMemFree(out as *const c_void) };
    path.ok_or_else(|| format!("Windows didn't give the {what} folder (error {hr:#010x})"))
}

/// COM for the current thread, released on drop.
struct ComApartment(bool);

impl ComApartment {
    fn enter() -> ComApartment {
        // SAFETY: plain initialization; a thread already in another mode
        // fails with RPC_E_CHANGED_MODE and COM stays usable.
        let hr = unsafe { CoInitializeEx(null(), COINIT_APARTMENTTHREADED as u32) };
        ComApartment(hr >= 0)
    }
}

impl Drop for ComApartment {
    fn drop(&mut self) {
        if self.0 {
            // SAFETY: balances the successful CoInitializeEx above.
            unsafe { CoUninitialize() };
        }
    }
}

// Vtable layouts from ShObjIdl_core.h / ObjIdl.h, in declaration order.
// Slots this file never calls are kept as plain pointers.

#[repr(C)]
struct UnknownVtbl {
    query_interface: unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> HRESULT,
    add_ref: unsafe extern "system" fn(*mut c_void) -> u32,
    release: unsafe extern "system" fn(*mut c_void) -> u32,
}

#[repr(C)]
struct ShellLinkVtbl {
    unknown: UnknownVtbl,
    get_path: usize,
    get_id_list: usize,
    set_id_list: usize,
    get_description: usize,
    set_description: unsafe extern "system" fn(*mut c_void, PCWSTR) -> HRESULT,
    get_working_directory: usize,
    set_working_directory: unsafe extern "system" fn(*mut c_void, PCWSTR) -> HRESULT,
    get_arguments: usize,
    set_arguments: unsafe extern "system" fn(*mut c_void, PCWSTR) -> HRESULT,
    get_hotkey: usize,
    set_hotkey: usize,
    get_show_cmd: usize,
    set_show_cmd: usize,
    get_icon_location: usize,
    set_icon_location: unsafe extern "system" fn(*mut c_void, PCWSTR, i32) -> HRESULT,
    set_relative_path: usize,
    resolve: usize,
    set_path: unsafe extern "system" fn(*mut c_void, PCWSTR) -> HRESULT,
}

#[repr(C)]
struct PersistFileVtbl {
    unknown: UnknownVtbl,
    get_class_id: usize,
    is_dirty: usize,
    load: usize,
    save: unsafe extern "system" fn(*mut c_void, PCWSTR, i32) -> HRESULT,
    save_completed: usize,
    get_cur_file: usize,
}

/// A COM interface pointer, released on drop.
struct Com(*mut c_void);

impl Com {
    /// SAFETY: `T` must be the vtable layout of the interface held.
    unsafe fn vtbl<T>(&self) -> &T {
        &**(self.0 as *mut *const T)
    }
}

impl Drop for Com {
    fn drop(&mut self) {
        // SAFETY: every interface starts with IUnknown; we own one reference.
        unsafe { (self.vtbl::<UnknownVtbl>().release)(self.0) };
    }
}

/// An open registry key, closed on drop.
struct Key(HKEY);

impl Drop for Key {
    fn drop(&mut self) {
        // SAFETY: a key this file opened.
        unsafe { RegCloseKey(self.0) };
    }
}

impl Key {
    fn create(path: &str) -> Result<Key, String> {
        let mut key: HKEY = null_mut();
        let name = wide(path);
        // SAFETY: valid NUL-terminated name and out pointer.
        let r = unsafe { RegCreateKeyExW(HKEY_CURRENT_USER, name.as_ptr(), 0, null(), REG_OPTION_NON_VOLATILE, KEY_ALL_ACCESS, null(), &mut key, null_mut()) };
        if r != ERROR_SUCCESS {
            return Err(format!("couldn't open HKEY_CURRENT_USER\\{path} (error {r})"));
        }
        Ok(Key(key))
    }

    fn set_str(&self, name: &str, value: &str) -> Result<(), String> {
        let (n, data) = (wide(name), wide(value));
        // SAFETY: `data` is `len * 2` bytes of NUL-terminated UTF-16.
        let r = unsafe { RegSetValueExW(self.0, n.as_ptr(), 0, REG_SZ, data.as_ptr() as *const u8, (data.len() * 2) as u32) };
        if r != ERROR_SUCCESS {
            return Err(format!("couldn't write the registry value {name} (error {r})"));
        }
        Ok(())
    }

    fn set_dword(&self, name: &str, value: u32) -> Result<(), String> {
        let n = wide(name);
        // SAFETY: four bytes of data.
        let r = unsafe { RegSetValueExW(self.0, n.as_ptr(), 0, REG_DWORD, &value as *const u32 as *const u8, 4) };
        if r != ERROR_SUCCESS {
            return Err(format!("couldn't write the registry value {name} (error {r})"));
        }
        Ok(())
    }
}

fn read_str(key: &str, value: &str) -> Option<String> {
    let (k, v) = (wide(key), wide(value));
    let mut size = 0u32;
    // SAFETY: size query with a null buffer.
    let r = unsafe { RegGetValueW(HKEY_CURRENT_USER, k.as_ptr(), v.as_ptr(), RRF_RT_REG_SZ, null_mut(), null_mut(), &mut size) };
    if r != ERROR_SUCCESS || size == 0 {
        return None;
    }
    let mut buf = vec![0u16; (size as usize).div_ceil(2)];
    // SAFETY: `buf` holds `size` bytes.
    let r = unsafe { RegGetValueW(HKEY_CURRENT_USER, k.as_ptr(), v.as_ptr(), RRF_RT_REG_SZ, null_mut(), buf.as_mut_ptr() as *mut c_void, &mut size) };
    if r != ERROR_SUCCESS {
        return None;
    }
    let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    Some(String::from_utf16_lossy(&buf[..len]))
}

impl System for Windows {
    fn shortcut_dir(&self, place: Place) -> Result<PathBuf, String> {
        match place {
            Place::StartMenu => known_folder(&FOLDERID_Programs, "Start menu"),
            Place::Desktop => known_folder(&FOLDERID_Desktop, "desktop"),
        }
    }

    fn create_shortcut(&self, lnk: &Path, target: &Path, workdir: &Path) -> Result<(), String> {
        let _com = ComApartment::enter();
        let check = |hr: HRESULT, what: &str| {
            if hr < 0 {
                Err(format!("couldn't create the shortcut {} ({what} failed with {hr:#010x})", lnk.display()))
            } else {
                Ok(())
            }
        };
        if let Some(parent) = lnk.parent() {
            std::fs::create_dir_all(parent).map_err(|e| format!("couldn't create {}: {e}", parent.display()))?;
        }
        let (target_w, workdir_w, lnk_w) = (wide_path(target), wide_path(workdir), wide_path(lnk));
        let description = wide("OpenVRX: open-source VR runtime");
        // SAFETY: standard IShellLinkW/IPersistFile use; every string is
        // NUL-terminated and outlives the call; references are released by
        // `Com`'s drop.
        unsafe {
            let mut p = null_mut();
            check(CoCreateInstance(&CLSID_SHELL_LINK, null_mut(), CLSCTX_INPROC_SERVER, &IID_ISHELL_LINK_W, &mut p), "CoCreateInstance")?;
            let link = Com(p);
            let v = link.vtbl::<ShellLinkVtbl>();
            check((v.set_path)(link.0, target_w.as_ptr()), "SetPath")?;
            check((v.set_working_directory)(link.0, workdir_w.as_ptr()), "SetWorkingDirectory")?;
            check((v.set_description)(link.0, description.as_ptr()), "SetDescription")?;
            check((v.set_icon_location)(link.0, target_w.as_ptr(), 0), "SetIconLocation")?;
            let mut q = null_mut();
            check((v.unknown.query_interface)(link.0, &IID_IPERSIST_FILE, &mut q), "QueryInterface(IPersistFile)")?;
            let file = Com(q);
            check((file.vtbl::<PersistFileVtbl>().save)(file.0, lnk_w.as_ptr(), 1), "Save")?;
        }
        Ok(())
    }

    fn register(&self, dir: &Path, bytes: u64) -> Result<(), String> {
        let key = Key::create(UNINSTALL_KEY)?;
        let exe = dir.join(setup::PROGRAM);
        key.set_str("DisplayName", "OpenVRX")?;
        key.set_str("DisplayVersion", setup::VERSION)?;
        key.set_str("Publisher", "OpenVRX contributors")?;
        key.set_str("DisplayIcon", &format!("{},0", exe.display()))?;
        key.set_str("InstallLocation", &dir.display().to_string())?;
        key.set_str("UninstallString", &format!("\"{}\" setup /uninstall", exe.display()))?;
        key.set_str("QuietUninstallString", &format!("\"{}\" setup /uninstall /S", exe.display()))?;
        key.set_dword("NoModify", 1)?;
        key.set_dword("NoRepair", 1)?;
        key.set_dword("EstimatedSize", (bytes / 1024).min(u32::MAX as u64) as u32)?;
        Ok(())
    }

    fn unregister(&self) -> Result<(), String> {
        let k = wide(UNINSTALL_KEY);
        // SAFETY: valid NUL-terminated key name.
        let r = unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, k.as_ptr()) };
        if r != ERROR_SUCCESS && r != ERROR_FILE_NOT_FOUND {
            return Err(format!("couldn't remove the Apps & features entry (error {r})"));
        }
        Ok(())
    }

    fn installed(&self) -> Option<Installed> {
        let dir = read_str(UNINSTALL_KEY, "InstallLocation")?;
        let version = read_str(UNINSTALL_KEY, "DisplayVersion").unwrap_or_default();
        Some(Installed { dir: PathBuf::from(dir), version })
    }

    fn autostart(&self) -> Option<String> {
        read_str(RUN_KEY, RUN_VALUE)
    }

    fn set_autostart(&self, exe: Option<&Path>) -> Result<(), String> {
        match exe {
            Some(exe) => Key::create(RUN_KEY)?.set_str(RUN_VALUE, &setup::autostart_command(exe)),
            None => {
                let (k, v) = (wide(RUN_KEY), wide(RUN_VALUE));
                // SAFETY: valid NUL-terminated names.
                let r = unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, k.as_ptr(), v.as_ptr()) };
                if r != ERROR_SUCCESS && r != ERROR_FILE_NOT_FOUND {
                    return Err(format!("couldn't remove the start-at-sign-in entry (error {r})"));
                }
                Ok(())
            }
        }
    }

    fn app_running(&self) -> bool {
        exists(APP_WINDOW)
    }

    fn runtime_running(&self) -> bool {
        exists(&openvrx_ipc::protocol::only_runtime_name())
    }

    fn stop_runtime(&self, program: &Path) {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        // A runtime only talks to programs of its own version, so the
        // installed ones ask first: versions of several files had one for
        // this.  It may also run from somewhere else.
        let former = (program.with_file_name("openvrxctl.exe"), ["stop"].as_slice());
        let installed = (program.to_path_buf(), ["ctl", "stop"].as_slice());
        let this = (std::env::current_exe().unwrap_or_default(), ["ctl", "stop"].as_slice());
        let installed = if former.0.is_file() { former } else { installed };
        for (program, arguments) in [installed, this] {
            if !program.is_file() {
                continue;
            }
            match std::process::Command::new(&program).args(arguments).creation_flags(CREATE_NO_WINDOW).output() {
                Ok(out) if out.status.success() => return crate::log("the runtime was asked to end"),
                Ok(out) => crate::log(&format!("{}: {}", program.display(), String::from_utf8_lossy(&out.stderr).trim())),
                Err(e) => crate::log(&format!("couldn't run {}: {e}", program.display())),
            }
        }
    }

    fn still_runs(&self, process: u32) -> bool {
        // Windows gives the number of a process that has ended to a new one.
        started(process).is_some_and(|at| started(std::process::id()).is_none_or(|own| at <= own))
    }
}

/// When a process was started, if it runs and this one may look at it.
fn started(process: u32) -> Option<u64> {
    // SAFETY: the handle is checked before it is used, and closed at the end;
    // the times go into variables that outlive the call.
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE, 0, process);
        if handle.is_null() {
            return None;
        }
        let runs = WaitForSingleObject(handle, 0) == WAIT_TIMEOUT;
        let [mut at, mut ended, mut kernel, mut user] = [FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 }; 4];
        let known = GetProcessTimes(handle, &mut at, &mut ended, &mut kernel, &mut user) != 0;
        CloseHandle(handle);
        (runs && known).then_some(u64::from(at.dwHighDateTime) << 32 | u64::from(at.dwLowDateTime))
    }
}

/// Let the window of a program that this one has started come to the front.
pub fn let_to_the_front(process: u32) {
    // SAFETY: a plain number.  Without the right to it Windows does nothing,
    // and the window opens behind the others.
    unsafe { AllowSetForegroundWindow(process) };
}

/// Whether a process has an object of this name.
fn exists(name: &str) -> bool {
    let name = wide(name);
    // SAFETY: the name ends with a zero; the handle is closed right away.
    unsafe {
        let object = OpenMutexW(SYNCHRONIZATION_SYNCHRONIZE, 0, name.as_ptr());
        !object.is_null() && CloseHandle(object) != 0
    }
}

/// A plain message box, for errors before any window exists.
pub fn message_box(text: &str, error: bool) {
    let (t, c) = (wide(text), wide("OpenVRX Setup"));
    let style = MB_OK | if error { MB_ICONERROR } else { MB_ICONINFORMATION };
    // SAFETY: valid NUL-terminated strings, no owner window.
    unsafe { MessageBoxW(null_mut(), t.as_ptr(), c.as_ptr(), style) };
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::Win32::System::LibraryLoader::LoadLibraryW;

    fn loads(name: &str) -> bool {
        // SAFETY: the name ends with a zero, and the library is one of Windows'.
        !unsafe { LoadLibraryW(wide(name).as_ptr()) }.is_null()
    }

    #[test]
    fn libraries_that_lie_around_arent_loaded() {
        let temp = crate::setup::tests::Temp::new("libraries");
        let one_of_windows = Path::new(&std::env::var_os("SystemRoot").unwrap()).join("System32").join("avicap32.dll");
        for name in ["openvrx-before.dll", "openvrx-after.dll"] {
            std::fs::copy(&one_of_windows, temp.0.join(name)).unwrap();
        }
        // The limit is there for a whole process, so it gets one of its own.
        let run = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "win::tests::in_a_folder_with_libraries", "--ignored"])
            .current_dir(&temp.0)
            .output()
            .unwrap();
        let said = String::from_utf8_lossy(&run.stdout);
        assert!(run.status.success() && said.contains("1 passed"), "{said}");
    }

    #[test]
    #[ignore = "the test before this one runs it"]
    fn in_a_folder_with_libraries() {
        assert!(loads("openvrx-before.dll"), "Windows looks here, too");
        only_windows_libraries();
        assert!(!loads("openvrx-after.dll"));
        assert!(loads("avicap32.dll"), "Windows' own are still found");
    }

    #[test]
    fn only_an_older_process_that_runs_counts() {
        let me = std::process::id();
        assert!(started(me).is_some());
        assert!(Windows.still_runs(me));
        // One that got the number later isn't the one that is meant.
        let mut child = std::process::Command::new("cmd.exe").args(["/c", "ping -n 3 127.0.0.1 >NUL"]).spawn().unwrap();
        assert!(started(child.id()) > started(me));
        assert!(!Windows.still_runs(child.id()));
        child.wait().unwrap();
        assert_eq!(started(child.id()), None, "it has ended, even if somebody still holds on to it");
    }
}
