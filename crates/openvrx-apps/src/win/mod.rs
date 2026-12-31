//! The calls into Windows that several parts of the crate need.

pub(crate) mod registry;

use std::ffi::{OsStr, OsString};
use std::io;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::{Path, PathBuf};
use std::ptr::null_mut;

use windows_sys::core::PWSTR;
use windows_sys::Win32::Foundation::{FILETIME, MAX_PATH, STILL_ACTIVE};
use windows_sys::Win32::Globalization::{GetUserDefaultUILanguage, LCIDToLocaleName};
use windows_sys::Win32::Security::{GetTokenInformation, TokenElevation, TOKEN_ELEVATION, TOKEN_QUERY};
use windows_sys::Win32::Storage::FileSystem::GetShortPathNameW;
use windows_sys::Win32::System::Com::CoTaskMemFree;
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};
use windows_sys::Win32::System::Environment::ExpandEnvironmentStringsW;
use windows_sys::Win32::System::Threading::{
    GetCurrentProcess, GetCurrentThread, GetExitCodeProcess, GetProcessTimes, GetThreadPriority, OpenProcess, OpenProcessToken,
    QueryFullProcessImageNameW, SetThreadPriority, TerminateProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
    THREAD_PRIORITY_LOWEST,
};
use windows_sys::Win32::UI::Shell::{FOLDERID_LocalAppData, SHGetKnownFolderPath};

/// What the system is called in messages.
pub(crate) const NAME: &str = "Windows";

/// While this exists, the thread that made it lets the others of its process
/// go first.
///
/// The runtime runs at high priority for the sake of the drivers, some of
/// which track the headset on ordinary threads in the same process.  Reading
/// hundreds of files must not compete with those.
pub(crate) struct StandBack {
    /// What to go back to, if anything was changed.
    before: Option<i32>,
    /// It has to be dropped on the same thread.
    _here: std::marker::PhantomData<*mut ()>,
}

impl StandBack {
    pub fn now() -> Self {
        // SAFETY: plain calls for the current thread.  A failed question is
        // answered with a very large number, which changes nothing.
        let before = unsafe {
            let before = GetThreadPriority(GetCurrentThread());
            let lower = (THREAD_PRIORITY_LOWEST + 1..=15).contains(&before);
            (lower && SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_LOWEST) != 0).then_some(before)
        };
        Self { before, _here: std::marker::PhantomData }
    }
}

impl Drop for StandBack {
    fn drop(&mut self) {
        if let Some(before) = self.before {
            // SAFETY: as above.
            unsafe { SetThreadPriority(GetCurrentThread(), before) };
        }
    }
}

/// Text for Windows, with the zero at its end.
pub(crate) fn wide(text: &OsStr) -> io::Result<Vec<u16>> {
    let mut units: Vec<u16> = text.encode_wide().collect();
    if units.contains(&0) {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "a name has a zero in it"));
    }
    units.push(0);
    Ok(units)
}

/// Call something that fills a buffer and says how long it has to be.
fn fill(mut call: impl FnMut(*mut u16, u32) -> u32) -> io::Result<OsString> {
    let mut buffer = vec![0u16; MAX_PATH as usize];
    loop {
        let length = call(buffer.as_mut_ptr(), buffer.len() as u32) as usize;
        if length == 0 {
            return Err(io::Error::last_os_error());
        }
        if length <= buffer.len() {
            // Some of these functions count the zero at the end, others don't.
            let end = buffer[..length].iter().position(|&unit| unit == 0).unwrap_or(length);
            return Ok(OsString::from_wide(&buffer[..end]));
        }
        buffer.resize(length + 1, 0);
    }
}

/// Fill in variables like `%ProgramFiles%`.
pub(crate) fn expand_variables(text: &OsStr) -> OsString {
    let Ok(source) = wide(text) else {
        return text.to_owned();
    };
    // SAFETY: `source` ends with a zero, and the buffer has room for `length`.
    let expanded = fill(|buffer, length| unsafe { ExpandEnvironmentStringsW(source.as_ptr(), buffer, length) });
    expanded.unwrap_or_else(|error| {
        tracing::debug!(%error, ?text, "variables can't be filled in");
        text.to_owned()
    })
}

/// The path with the short names of MS-DOS (`C:\PROGRA~1`), which have no
/// characters beyond ASCII.  Not every drive has them; then the path comes
/// back as it is.
pub(crate) fn short_path(path: &Path) -> io::Result<PathBuf> {
    let source = wide(path.as_os_str())?;
    // SAFETY: `source` ends with a zero, and the buffer has room for `length`.
    fill(|buffer, length| unsafe { GetShortPathNameW(source.as_ptr(), buffer, length) }).map(PathBuf::from)
}

/// The user's folder for data that stays on this PC.
pub(crate) fn local_app_data() -> Option<PathBuf> {
    let mut text: PWSTR = null_mut();
    // SAFETY: a known id; `text` receives a string that is freed below.
    let status = unsafe { SHGetKnownFolderPath(&FOLDERID_LocalAppData, 0, null_mut(), &mut text) };
    let path = (status >= 0 && !text.is_null()).then(|| {
        // SAFETY: the string ends with a zero, and nobody else has it.
        let units = unsafe {
            let length = (0..).take_while(|&at| *text.add(at) != 0).count();
            std::slice::from_raw_parts(text, length)
        };
        PathBuf::from(OsString::from_wide(units))
    });
    // SAFETY: allocated by the call above, or null, which is allowed.
    unsafe { CoTaskMemFree(text.cast()) };
    path
}

/// `relative` below `folder`, both kinds of slashes allowed.
///
/// Always below, even when `relative` looks like a path from a drive's root:
/// [`Path::join`] would forget `folder` then.
pub(crate) fn below(folder: &Path, relative: &str) -> PathBuf {
    let mut path = folder.as_os_str().to_owned();
    for part in relative.split(['/', '\\']).filter(|part| !matches!(*part, "" | ".")) {
        // Only the root of a drive ends with one.
        if !path.as_encoded_bytes().ends_with(b"\\") {
            path.push("\\");
        }
        path.push(part);
    }
    PathBuf::from(path)
}

/// A path in a form that can be compared.
pub(crate) fn comparable(path: &Path) -> String {
    let text = path.to_string_lossy().replace('/', "\\").to_lowercase();
    // `components` would drop these too, but not in front of `..`.
    let mut parts: Vec<&str> = Vec::new();
    for (index, part) in text.split('\\').enumerate() {
        match part {
            "." => {}
            // Only the two in front of a network path mean something.
            "" if index > 1 || parts.first().is_some_and(|first| !first.is_empty()) => {}
            ".." if parts.last().is_some_and(|last| !last.is_empty() && *last != ".." && !last.ends_with(':')) => {
                parts.pop();
            }
            part => parts.push(part),
        }
    }
    parts.join("\\")
}

/// Where OpenVR's file of runtimes is, unless a variable names another one.
pub(crate) fn usual_openvr_path_file() -> Option<PathBuf> {
    Some(local_app_data()?.join("openvr").join("openvrpaths.vrpath"))
}

/// The language of the user's Windows the way OpenVR's manifests write it:
/// `en_us`, `de_de`.
pub(crate) fn language() -> String {
    // `LOCALE_NAME_MAX_LENGTH` in Windows' headers.
    let mut buffer = [0u16; 85];
    // SAFETY: the buffer has room for as many units as it says.
    let length = unsafe { LCIDToLocaleName(GetUserDefaultUILanguage().into(), buffer.as_mut_ptr(), buffer.len() as i32, 0) };
    // The length counts the zero at the end.
    match usize::try_from(length) {
        Ok(length) if length > 1 => String::from_utf16_lossy(&buffer[..length - 1]).replace('-', "_").to_ascii_lowercase(),
        _ => "en_us".into(),
    }
}

/// True when this process runs with administrator rights.
pub(crate) fn is_elevated() -> bool {
    let mut token = null_mut();
    // SAFETY: the handle of the own process needs no closing, and `token`
    // outlives the call.
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) } == 0 {
        return false;
    }
    // SAFETY: just opened, and nobody else has it.
    let token = unsafe { OwnedHandle::from_raw_handle(token) };
    let mut elevation = TOKEN_ELEVATION { TokenIsElevated: 0 };
    let mut length = 0;
    // SAFETY: the buffer is the structure this question is answered with.
    let read = unsafe {
        GetTokenInformation(
            token.as_raw_handle(),
            TokenElevation,
            (&raw mut elevation).cast(),
            size_of::<TOKEN_ELEVATION>() as u32,
            &mut length,
        )
    };
    read != 0 && elevation.TokenIsElevated != 0
}

/// A process, whether it still runs or not.
#[derive(Debug)]
pub(crate) struct Process(OwnedHandle);

impl Process {
    /// Open it to ask who it is.  `None` when it has ended or belongs to
    /// somebody this process may not ask about.
    pub fn open(id: u32) -> Option<Self> {
        // SAFETY: plain call; the new handle gets one owner.
        unsafe {
            let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, id);
            (!handle.is_null()).then(|| Self(OwnedHandle::from_raw_handle(handle)))
        }
    }

    /// The process whose handle is `handle`.
    pub fn from_handle(handle: OwnedHandle) -> Self {
        Self(handle)
    }

    /// Its program.
    pub fn program(&self) -> Option<PathBuf> {
        let mut buffer = vec![0u16; 32 * 1024];
        let mut length = buffer.len() as u32;
        // SAFETY: a valid handle, and the buffer has room for `length`.
        let read = unsafe { QueryFullProcessImageNameW(self.0.as_raw_handle(), PROCESS_NAME_WIN32, buffer.as_mut_ptr(), &mut length) };
        (read != 0).then(|| PathBuf::from(OsString::from_wide(&buffer[..length as usize])))
    }

    /// What it ended with; `None` while it runs.
    pub fn exit_code(&self) -> Option<u32> {
        let mut code = 0;
        // SAFETY: a valid handle, and `code` outlives the call.
        let read = unsafe { GetExitCodeProcess(self.0.as_raw_handle(), &mut code) };
        (read != 0 && code != STILL_ACTIVE as u32).then_some(code)
    }

    /// End it at once.  Works for a process that was started here; one that
    /// was only opened may not be ended.
    pub fn end(&self) -> io::Result<()> {
        // SAFETY: a valid handle.
        if unsafe { TerminateProcess(self.0.as_raw_handle(), 1) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    /// When it was started, in Windows' units of 100 ns since 1601.
    pub fn started(&self) -> Option<u64> {
        let zero = FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 };
        let (mut created, mut ended, mut kernel, mut user) = (zero, zero, zero, zero);
        // SAFETY: a valid handle, and four structures that outlive the call.
        let read = unsafe { GetProcessTimes(self.0.as_raw_handle(), &mut created, &mut ended, &mut kernel, &mut user) };
        (read != 0).then(|| u64::from(created.dwHighDateTime) << 32 | u64::from(created.dwLowDateTime))
    }
}

/// The ids of all processes, each with that of the process that started it.
pub(crate) fn processes() -> io::Result<Vec<(u32, u32)>> {
    // SAFETY: plain call; a failure is told by the value checked below.
    let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    if snapshot as isize == -1 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: just created, and nobody else has it.
    let snapshot = unsafe { OwnedHandle::from_raw_handle(snapshot) };
    // SAFETY: a structure of numbers, for which zero is a fine start.
    let mut entry: PROCESSENTRY32W = unsafe { std::mem::zeroed() };
    entry.dwSize = size_of::<PROCESSENTRY32W>() as u32;
    let mut ids = Vec::new();
    // SAFETY: a valid handle and a structure that says how large it is.
    let mut more = unsafe { Process32FirstW(snapshot.as_raw_handle(), &mut entry) };
    while more != 0 {
        ids.push((entry.th32ProcessID, entry.th32ParentProcessID));
        // SAFETY: as above.
        more = unsafe { Process32NextW(snapshot.as_raw_handle(), &mut entry) };
    }
    Ok(ids)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn this_process_is_found_and_described() {
        let id = std::process::id();
        assert!(processes().unwrap().iter().any(|(process, _)| *process == id));
        let process = Process::open(id).unwrap();
        let program = process.program().unwrap();
        assert_eq!(program.file_name(), std::env::current_exe().unwrap().file_name());
        assert!(process.started().unwrap() > 0);
        assert_eq!(process.exit_code(), None);
        assert!(Process::open(0).is_none());
    }

    #[test]
    fn texts_with_a_zero_are_refused() {
        assert_eq!(wide(OsStr::new("ab")).unwrap(), [97, 98, 0]);
        assert!(wide(OsStr::new("a\0b")).is_err());
    }

    #[test]
    fn long_texts_are_expanded_completely() {
        let long = "x".repeat(1000);
        let text = format!("%SystemDrive%{long}");
        let expanded = expand_variables(OsStr::new(&text)).into_string().unwrap();
        assert_eq!(expanded, format!("{}{long}", std::env::var("SystemDrive").unwrap()));
    }

    #[test]
    fn a_folder_with_other_letters_has_a_short_name_or_stays_as_it_is() {
        let folder = crate::testing::TempFolder::new("kurze Wege");
        let path = folder.path().join("Ünïcode folder");
        std::fs::create_dir(&path).unwrap();
        let short = short_path(&path).unwrap();
        assert!(short.is_dir());
        assert!(short.as_os_str().is_ascii() || short == path, "{short:?}");
        assert!(short_path(&folder.path().join("missing")).is_err());
    }

    #[test]
    fn the_language_is_written_like_in_manifests() {
        let language = language();
        assert!(language.len() >= 2 && language.bytes().all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_'), "{language}");
    }

    #[test]
    fn the_users_folder_is_known() {
        assert!(local_app_data().unwrap().is_dir());
    }
}
