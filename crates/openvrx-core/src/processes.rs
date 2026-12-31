//! Notices cheaply that programs were started or have ended.
//!
//! Listing the processes with their names takes Windows some 15 ms on a PC
//! with 300 of them.  Whoever waits for a program looks every few seconds,
//! also while a game needs that time.  Their numbers alone take less than a
//! tenth of a millisecond, and tell whether the list is worth another look.

use std::time::{Duration, Instant};

#[cfg(target_os = "macos")]
mod macos;

#[cfg(target_os = "macos")]
pub use macos::{ids, parent_of, program_of, Process};

/// A number can be given out again between two looks, and then nothing seems
/// to have changed.  So the list is worth a look after this long in any case.
/// On Linux and macOS a process can also become another program and keep its
/// number, which is how scripts start what they are for.
const LONGEST: Duration = Duration::from_secs(if cfg!(any(target_os = "linux", target_os = "macos")) { 5 } else { 60 });

/// Remembers which processes there were.
#[derive(Debug, Default)]
pub struct ProcessWatch {
    seen: Vec<u32>,
    told: Option<Instant>,
}

impl ProcessWatch {
    /// Whether processes were started or have ended since the last call.
    /// Also true the first time, after `LONGEST`, and when the system doesn't say.
    pub fn changed(&mut self) -> bool {
        self.changed_from(ids(), Instant::now())
    }

    fn changed_from(&mut self, now_there: Option<Vec<u32>>, now: Instant) -> bool {
        let mut there = now_there.unwrap_or_default();
        there.sort_unstable();
        let same = !there.is_empty() && there == self.seen;
        self.seen = there;
        if same && self.told.is_some_and(|told| now.duration_since(told) < LONGEST) {
            return false;
        }
        self.told = Some(now);
        true
    }
}

/// The numbers of all processes, or `None` when the system doesn't give them.
#[cfg(windows)]
fn ids() -> Option<Vec<u32>> {
    #[link(name = "kernel32")]
    extern "system" {
        fn K32EnumProcesses(ids: *mut u32, bytes: u32, needed: *mut u32) -> i32;
    }

    let mut ids = vec![0u32; 1024];
    loop {
        let bytes = u32::try_from(ids.len() * size_of::<u32>()).ok()?;
        let mut used = 0;
        // SAFETY: the array has `bytes` bytes, and both outlive the call.
        if unsafe { K32EnumProcesses(ids.as_mut_ptr(), bytes, &mut used) } == 0 {
            return None;
        }
        if used < bytes {
            ids.truncate(used as usize / size_of::<u32>());
            return Some(ids);
        }
        // There may be more than had room.
        ids.resize(ids.len() * 2, 0);
    }
}

/// The numbers of all processes: each has a folder with its number.
#[cfg(target_os = "linux")]
fn ids() -> Option<Vec<u32>> {
    let folders = std::fs::read_dir("/proc").ok()?;
    Some(folders.filter_map(|folder| folder.ok()?.file_name().to_str()?.parse().ok()).collect())
}

/// Full path of the program that a process runs.  `None` when it has ended or
/// belongs to another user.
#[cfg(target_os = "linux")]
pub fn program_of(id: u32) -> Option<std::path::PathBuf> {
    std::fs::read_link(format!("/proc/{id}/exe")).ok().map(without_note)
}

/// Linux writes a note behind the path of a file that is gone, which it also
/// is once an update has put a new one in its place.
#[cfg(target_os = "linux")]
fn without_note(file: std::path::PathBuf) -> std::path::PathBuf {
    use std::os::unix::ffi::OsStrExt;
    match file.as_os_str().as_bytes().strip_suffix(b" (deleted)") {
        Some(path) if !file.exists() => std::ffi::OsStr::from_bytes(path).into(),
        _ => file,
    }
}

/// Whether this process was started so that a signal does nothing to it, as
/// `nohup` does with `SIGHUP`.
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub fn is_ignored(signal: libc::c_int) -> bool {
    // SAFETY: only asks, into a structure of plain data that outlives the
    // call.
    unsafe {
        let mut now: libc::sigaction = std::mem::zeroed();
        libc::sigaction(signal, std::ptr::null(), &mut now) == 0 && now.sa_sigaction == libc::SIG_IGN
    }
}

#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
fn ids() -> Option<Vec<u32>> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_change_is_worth_a_look() {
        let mut watch = ProcessWatch::default();
        let start = Instant::now();
        let mut look = |ids: Option<&[u32]>, after: u64| watch.changed_from(ids.map(<[u32]>::to_vec), start + Duration::from_secs(after));
        assert!(look(Some(&[4, 8]), 0), "nobody has looked yet");
        assert!(!look(Some(&[8, 4]), 2));
        assert!(look(Some(&[4, 8, 12]), 4), "one was started");
        assert!(look(Some(&[4, 12]), 6), "one has ended");
        let long = 6 + LONGEST.as_secs();
        assert!(!look(Some(&[4, 12]), long - 1));
        assert!(look(Some(&[4, 12]), long), "a number may have been given out again");
        assert!(look(None, long + 2) && look(None, long + 4), "nobody knows");
        assert!(look(Some(&[4, 12]), long + 6));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_program_keeps_its_name_when_an_update_replaces_it() {
        let folder = std::env::temp_dir().join(format!("openvrx-replaced-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let program = folder.join("server");
        std::fs::copy("/bin/sleep", &program).unwrap();
        let mut child = std::process::Command::new(&program).arg("20").spawn().unwrap();
        assert_eq!(program_of(child.id()).as_ref(), Some(&program));
        std::fs::copy("/bin/sleep", folder.join("new")).unwrap();
        std::fs::rename(folder.join("new"), &program).unwrap();
        assert_eq!(program_of(child.id()).as_ref(), Some(&program));
        // A file may really be called that.
        let odd = folder.join("server (deleted)");
        std::fs::write(&odd, "").unwrap();
        assert_eq!(without_note(odd.clone()), odd);
        child.kill().unwrap();
        child.wait().unwrap();
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[cfg(any(windows, target_os = "linux", target_os = "macos"))]
    #[test]
    fn this_process_is_among_them() {
        assert!(ids().unwrap().contains(&std::process::id()));
    }
}
