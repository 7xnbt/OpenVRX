//! What several parts of the crate need from Linux and macOS: the counterpart
//! of the `win` module, with the same names.

#[cfg(target_os = "macos")]
mod macos;

use std::ffi::OsString;
#[cfg(target_os = "linux")]
use std::io;
#[cfg(target_os = "linux")]
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::path::{Path, PathBuf};

#[cfg(target_os = "macos")]
pub(crate) use macos::{now, processes, Process};

/// What the system is called in messages.
pub(crate) const NAME: &str = if cfg!(target_os = "macos") { "macOS" } else { "Linux" };
/// Why nothing is started on macOS, for the user.
pub(crate) const NO_PROGRAMS: &str = "Starting VR apps isn't available on macOS: there are none that could use OpenVRX.";

/// On Windows this lets the other threads of the process go first.  Here it
/// does nothing: a thread that has stepped back may not come forward again
/// without special rights, and the caller's thread has to be as it was.
pub(crate) struct StandBack;

impl StandBack {
    pub fn now() -> Self {
        Self
    }
}

/// The user's home folder.
pub(crate) fn home() -> Option<PathBuf> {
    std::env::var_os("HOME").map(PathBuf::from).filter(|path| path.is_absolute())
}

/// The user's folder for settings.  A relative path in the variable counts as
/// none, as the standard for these folders says.
pub(crate) fn config_home() -> Option<PathBuf> {
    config_home_from(std::env::var_os("XDG_CONFIG_HOME"), home())
}

fn config_home_from(variable: Option<OsString>, home: Option<PathBuf>) -> Option<PathBuf> {
    variable.map(PathBuf::from).filter(|path| path.is_absolute()).or_else(|| Some(home?.join(".config")))
}

/// Where OpenVR's file of runtimes is, unless a variable names another one.
pub(crate) fn usual_openvr_path_file() -> Option<PathBuf> {
    Some(config_home()?.join("openvr").join("openvrpaths.vrpath"))
}

/// The user's language the way OpenVR's manifests write it: `en_us`, `de_de`.
pub(crate) fn language() -> String {
    // The first one that is set counts, in this order.
    let set = ["LC_ALL", "LC_MESSAGES", "LANG"].iter().find_map(|name| std::env::var(name).ok().filter(|value| !value.is_empty()));
    language_from(set.as_deref().unwrap_or_default())
}

/// The same from the name of a locale, like `de_DE.UTF-8@euro`.
fn language_from(locale: &str) -> String {
    let name = locale.split(['.', '@']).next().unwrap_or_default().to_ascii_lowercase();
    if name.is_empty() || name == "c" || name == "posix" {
        return "en_us".into();
    }
    name
}

/// A path in a form that can be compared.  Upper and lower case are
/// different, and a backslash is a letter like any other.
pub(crate) fn comparable(path: &Path) -> String {
    let text = path.to_string_lossy();
    let mut parts: Vec<&str> = Vec::new();
    for part in text.split('/') {
        match part {
            "" | "." => {}
            ".." if parts.last().is_some_and(|last| *last != "..") => {
                parts.pop();
            }
            // Above the root is the root.
            ".." if text.starts_with('/') && parts.is_empty() => {}
            part => parts.push(part),
        }
    }
    let joined = parts.join("/");
    if text.starts_with('/') { format!("/{joined}") } else { joined }
}

/// `relative` below `folder`, both kinds of slashes allowed.
///
/// Always below, even when `relative` begins with a slash.  Much of what
/// Steam knows was written for Windows, where letter case doesn't matter: a
/// name that isn't there is looked for in other letters.
pub(crate) fn below(folder: &Path, relative: &str) -> PathBuf {
    let mut path = folder.to_owned();
    for part in relative.split(['/', '\\']).filter(|part| !matches!(*part, "" | ".")) {
        let exact = path.join(part);
        path = if part == ".." || exact.symlink_metadata().is_ok() { exact } else { in_other_letters(&path, part).unwrap_or(exact) };
    }
    path
}

fn in_other_letters(folder: &Path, name: &str) -> Option<PathBuf> {
    let is_it = |entry: &std::fs::DirEntry| entry.file_name().to_str().is_some_and(|other| other.eq_ignore_ascii_case(name));
    std::fs::read_dir(folder).ok()?.flatten().find(is_it).map(|entry| entry.path())
}

/// The number at `index` of a process' `stat`, counted from the one after its
/// name, which may have spaces and brackets in it.
#[cfg(target_os = "linux")]
fn stat(id: u32, index: usize) -> Option<u64> {
    let text = std::fs::read(format!("/proc/{id}/stat")).ok()?;
    let text = String::from_utf8_lossy(&text);
    let (_, rest) = text.rsplit_once(')')?;
    rest.split_whitespace().nth(index)?.parse().ok()
}

/// How long the PC has been running, in the units of [`Process::started`].
#[cfg(target_os = "linux")]
pub(crate) fn now() -> u64 {
    let mut time = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    // SAFETY: `time` outlives the call; `sysconf` has no preconditions.
    let (told, ticks) = unsafe { (libc::clock_gettime(libc::CLOCK_BOOTTIME, &mut time) == 0, libc::sysconf(libc::_SC_CLK_TCK)) };
    let ticks = u64::try_from(ticks).unwrap_or(100);
    if told { time.tv_sec as u64 * ticks + time.tv_nsec as u64 * ticks / 1_000_000_000 } else { 0 }
}

/// A process, whether it still runs or not.
#[cfg(target_os = "linux")]
#[derive(Debug)]
pub(crate) struct Process {
    id: u32,
    /// It means this process, also when its number is given out again.
    file: OwnedFd,
}

#[cfg(target_os = "linux")]
impl Process {
    /// Open it.  `None` when it has ended completely.
    pub fn open(id: u32) -> Option<Self> {
        let number = libc::pid_t::try_from(id).ok()?;
        // SAFETY: plain call; the new descriptor gets one owner.
        unsafe {
            let file = libc::syscall(libc::SYS_pidfd_open, number, 0);
            (file >= 0).then(|| Self { id, file: OwnedFd::from_raw_fd(file as RawFd) })
        }
    }

    /// Whether it has ended.
    fn has_ended(&self) -> bool {
        let mut poll = libc::pollfd { fd: self.file.as_raw_fd(), events: libc::POLLIN, revents: 0 };
        // SAFETY: one structure that outlives the call, which doesn't wait.
        unsafe { libc::poll(&mut poll, 1, 0) == 1 }
    }

    /// What `ask` says about its number, as long as that still means it.
    fn ask<T>(&self, ask: impl FnOnce(u32) -> Option<T>) -> Option<T> {
        ask(self.id).filter(|_| !self.has_ended())
    }

    /// Its program.  `None` for a process of another user.
    pub fn program(&self) -> Option<PathBuf> {
        self.ask(openvrx_core::processes::program_of)
    }

    /// Its command line, in pieces.
    pub fn arguments(&self) -> Option<Vec<String>> {
        let text = self.ask(|id| std::fs::read(format!("/proc/{id}/cmdline")).ok())?;
        Some(text.split(|&byte| byte == 0).map(|piece| String::from_utf8_lossy(piece).into_owned()).collect())
    }

    /// When it was started, in ticks since the PC was.
    pub fn started(&self) -> Option<u64> {
        self.ask(|id| stat(id, 19))
    }

    /// End it at once.
    pub fn end(&self) -> io::Result<()> {
        // SAFETY: a valid descriptor; no further information is passed.
        if unsafe { libc::syscall(libc::SYS_pidfd_send_signal, self.file.as_raw_fd(), libc::SIGKILL, std::ptr::null::<libc::siginfo_t>(), 0) } == 0 {
            return Ok(());
        }
        let error = io::Error::last_os_error();
        // It has ended by itself, which is just as well.
        if error.raw_os_error() == Some(libc::ESRCH) { Ok(()) } else { Err(error) }
    }
}

/// The ids of all processes, each with that of the process that started it.
#[cfg(target_os = "linux")]
pub(crate) fn processes() -> io::Result<Vec<(u32, u32)>> {
    let folders = std::fs::read_dir("/proc")?;
    let ids = folders.flatten().filter_map(|folder| folder.file_name().to_str()?.parse().ok());
    // One may end before it is asked.
    Ok(ids.filter_map(|id| Some((id, u32::try_from(stat(id, 1)?).ok()?))).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::TempFolder;

    #[test]
    fn this_process_is_found_and_described() {
        let id = std::process::id();
        let all = processes().unwrap();
        assert!(all.contains(&(id, std::os::unix::process::parent_id())));
        let process = Process::open(id).unwrap();
        assert_eq!(process.program().unwrap(), std::env::current_exe().unwrap());
        assert_eq!(process.arguments().unwrap()[0], std::env::args().next().unwrap());
        let started = process.started().unwrap();
        assert!(started > 0 && started <= now(), "{started}");
        assert!(!process.has_ended());
        assert!(Process::open(0).is_none());
    }

    #[test]
    fn an_ended_process_is_not_mistaken_for_another_one() {
        let mut child = std::process::Command::new("sleep").arg("20").spawn().unwrap();
        let process = Process::open(child.id()).unwrap();
        assert!(!process.has_ended());
        process.end().unwrap();
        child.wait().unwrap();
        assert!(process.has_ended());
        assert_eq!((process.program(), process.started()), (None, None));
        process.end().expect("nothing to do for one that has ended");
        assert!(Process::open(child.id()).is_none());
    }

    #[test]
    fn the_language_is_written_like_in_manifests() {
        let known = [("de_DE.UTF-8", "de_de"), ("sr_RS@latin", "sr_rs"), ("fr", "fr"), ("C.UTF-8", "en_us"), ("POSIX", "en_us"), ("", "en_us")];
        for (locale, language) in known {
            assert_eq!(language_from(locale), language);
        }
    }

    #[test]
    fn settings_are_where_the_standard_says() {
        let home = || Some(PathBuf::from("/home/me"));
        assert_eq!(config_home_from(None, home()), Some("/home/me/.config".into()));
        assert_eq!(config_home_from(Some("/etc/mine".into()), home()), Some("/etc/mine".into()));
        for nothing in ["", "relative/folder"] {
            assert_eq!(config_home_from(Some(nothing.into()), home()), Some("/home/me/.config".into()));
        }
        assert_eq!(config_home_from(None, None), None);
    }

    #[test]
    fn paths_are_compared_like_linux_does() {
        let same = |a: &str, b: &str| comparable(Path::new(a)) == comparable(Path::new(b));
        assert!(same("/games//Cube/./x", "/games/Other/../Cube/x"));
        assert!(same("/games/Cube/", "/games/Cube"));
        assert!(same("/../games", "/games"));
        assert!(!same("/games/Cube", "/games/cube"));
        assert!(!same("/games", "games") && !same("/", ""));
        assert!(!same("../x", "x") && same("a/../../x", "../x"));
    }

    #[test]
    fn a_name_in_other_letters_is_found_below_a_folder() {
        let folder = TempFolder::new("below");
        let game = folder.write("Bin/Win64/Game.exe", "");
        assert_eq!(below(folder.path(), r"bin\win64\game.EXE"), game);
        assert_eq!(below(folder.path(), "/Bin/./Win64//Game.exe"), game);
        // The exact name comes first, and what isn't there stays as it is written.
        let exact = folder.write("Bin/Win64/game.exe", "");
        assert_eq!(below(folder.path(), "bin/win64/game.exe"), exact);
        assert_eq!(below(folder.path(), "bin/None/x"), folder.path().join("Bin/None/x"));
        assert_eq!(below(folder.path(), "../x"), folder.path().join("../x"));
    }
}
