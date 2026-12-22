//! Creating a process with exactly the command line and environment it is to
//! have.

use std::ffi::{OsStr, OsString};
use std::io;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::{FromRawHandle, OwnedHandle};
use std::path::Path;
use std::ptr::null;

use windows_sys::Win32::Foundation::{ERROR_ACCESS_DENIED, FALSE};
use windows_sys::Win32::System::Threading::{
    CreateProcessW, CREATE_BREAKAWAY_FROM_JOB, CREATE_NEW_CONSOLE, CREATE_UNICODE_ENVIRONMENT, PROCESS_INFORMATION, STARTUPINFOW,
};

use crate::win::{wide, Process};

/// Longest command line that Windows takes, with the zero at its end.
const MAX_COMMAND_LINE: usize = 32767;

/// Start `program`.  `arguments` is the rest of the command line as it is:
/// every program takes it apart in its own way, so whoever wrote it has put
/// the quotes in.  No shell ever sees it.
pub(crate) fn create(program: &Path, arguments: &str, folder: &Path, environment: &[u16]) -> io::Result<(Process, u32)> {
    let name = wide(program.as_os_str())?;
    let folder = wide(folder.as_os_str())?;
    let mut line = command_line(program, arguments)?;
    // The daemon may run in a job that ends all of its processes; a game
    // shouldn't end with the daemon.  Not every job lets its processes go.
    match create_with(&name, &mut line, &folder, environment, CREATE_BREAKAWAY_FROM_JOB) {
        Err(error) if error.raw_os_error() == Some(ERROR_ACCESS_DENIED as i32) => create_with(&name, &mut line, &folder, environment, 0),
        result => result,
    }
}

fn create_with(name: &[u16], line: &mut [u16], folder: &[u16], environment: &[u16], flags: u32) -> io::Result<(Process, u32)> {
    // SAFETY: structures of numbers and pointers, for which zero means "none".
    let (mut startup, mut process): (STARTUPINFOW, PROCESS_INFORMATION) = unsafe { (std::mem::zeroed(), std::mem::zeroed()) };
    startup.cb = size_of::<STARTUPINFOW>() as u32;
    // A program for the console gets a window of its own, as from the desktop.
    let flags = flags | CREATE_UNICODE_ENVIRONMENT | CREATE_NEW_CONSOLE;
    // SAFETY: the texts end with a zero and the environment with two; the
    // command line may be changed by the call; no handles are passed on.
    let created = unsafe {
        CreateProcessW(
            name.as_ptr(),
            line.as_mut_ptr(),
            null(),
            null(),
            FALSE,
            flags,
            environment.as_ptr().cast(),
            folder.as_ptr(),
            &startup,
            &mut process,
        )
    };
    if created == 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: two handles that were just made and that nobody else has.
    let (handle, _thread) = unsafe { (OwnedHandle::from_raw_handle(process.hProcess), OwnedHandle::from_raw_handle(process.hThread)) };
    Ok((Process::from_handle(handle), process.dwProcessId))
}

/// The command line, with the zero at its end.
fn command_line(program: &Path, arguments: &str) -> io::Result<Vec<u16>> {
    // A path has no quotes, so this can't come apart.
    let mut line = OsString::from("\"");
    line.push(program.as_os_str());
    line.push("\"");
    if !arguments.is_empty() {
        line.push(" ");
        line.push(arguments);
    }
    let line = wide(&line)?;
    if line.len() > MAX_COMMAND_LINE {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "its arguments are longer than Windows allows"));
    }
    Ok(line)
}

/// The environment of `present` with some changes: a variable that becomes
/// `None` is left out.  The result is what Windows wants: every variable with
/// a zero at its end, sorted by name, and another zero after the last.
pub(crate) fn environment(
    present: impl Iterator<Item = (OsString, OsString)>,
    changes: &[(&str, Option<OsString>)],
) -> io::Result<Vec<u16>> {
    let upper = |name: &OsStr| name.encode_wide().map(|unit| u8::try_from(unit).map_or(unit, |unit| unit.to_ascii_uppercase().into())).collect();
    let mut variables: Vec<(Vec<u16>, OsString, OsString)> = present.map(|(name, value)| (upper(&name), name, value)).collect();
    for (name, value) in changes {
        let key: Vec<u16> = upper(OsStr::new(name));
        variables.retain(|(other, ..)| *other != key);
        if let Some(value) = value {
            variables.push((key, (*name).into(), value.clone()));
        }
    }
    variables.sort_by(|(a, ..), (b, ..)| a.cmp(b));
    let mut block = Vec::new();
    for (_, mut variable, value) in variables {
        variable.push("=");
        variable.push(value);
        block.extend(wide(&variable)?);
    }
    if block.is_empty() {
        block.push(0);
    }
    block.push(0);
    Ok(block)
}

/// Take an environment apart again.
#[cfg(test)]
pub(crate) fn variables(block: &[u16]) -> Vec<String> {
    use std::os::windows::ffi::OsStringExt;

    let texts = block.split(|&unit| unit == 0).take_while(|text| !text.is_empty());
    texts.map(|text| OsString::from_wide(text).to_string_lossy().into_owned()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::windows::ffi::OsStringExt;

    #[test]
    fn the_program_is_in_quotes_and_the_rest_is_as_it_was_written() {
        let line = |arguments| OsString::from_wide(&command_line(Path::new(r"C:\a b\c.exe"), arguments).unwrap());
        assert_eq!(line(""), "\"C:\\a b\\c.exe\"\0");
        assert_eq!(line(r#"-x "y z" & %PATH%"#), "\"C:\\a b\\c.exe\" -x \"y z\" & %PATH%\0");
        assert!(command_line(Path::new("a"), "x\0y").is_err());
        assert!(command_line(Path::new("a"), &"x".repeat(MAX_COMMAND_LINE)).unwrap_err().to_string().contains("longer"));
    }

    #[test]
    fn variables_are_replaced_whatever_their_letter_case_and_sorted() {
        let present = [("Path", "x"), ("steamappid", "1"), ("=C:", r"C:\y"), ("b", "2")].map(|(a, b)| (a.into(), b.into()));
        let changes = [("SteamAppId", Some("7".into())), ("A", Some("ü=1".into())), ("B", None), ("missing", None)];
        let block = environment(present.into_iter(), &changes).unwrap();
        assert_eq!(variables(&block), [r"=C:=C:\y", "A=ü=1", "Path=x", "SteamAppId=7"]);
        assert!(block.ends_with(&[0, 0]));
        assert_eq!(environment(std::iter::empty(), &[]).unwrap(), [0, 0]);
    }
}
